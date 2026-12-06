use crate::{
    model::{Action, Blocked, Monitor, FRESH_MS},
    store::{Settings, Store},
};
use idleoff_common::protocol::{Failure, Mode, Reply, Request, PIPE, SERVICE};
use idleoff_winapi::{eventlog::Log, pipe, power, process, service, session, timezone::TimeZone};
use std::{
    collections::BTreeMap,
    env, io,
    path::PathBuf,
    sync::{mpsc, Arc, OnceLock},
    thread,
    time::{Duration, Instant},
};

const PIPE_WORKERS: u32 = 4;
const PAUSE: &str = "PauseDeadline";
const PENDING: &str = "PendingShutdownDeadline";
const MAINTENANCE_MS: u64 = 500;
const SESSIONS_MS: u64 = 5_000;
const AGENT_START_MS: u64 = 10_000;
const RETRY_MS: u64 = 5_000;

static EVENTS: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
static SERVICE_MODE: OnceLock<(&str, bool)> = OnceLock::new();

enum Event {
    Control(service::Control),
    Request(Request, pipe::Peer, Instant, mpsc::Sender<Reply>),
    PipeFailure(io::Error),
}

pub fn dispatch(name: &'static str, dry_run: bool) -> io::Result<()> {
    SERVICE_MODE
        .set((name, dry_run))
        .map_err(|_| io::Error::other("IdleOff already initialized"))?;
    service::dispatch(name, run, |control| {
        if let Some(events) = EVENTS.get() {
            let _ = events.send(Event::Control(control));
        }
    })
}

struct Pipes {
    stop: Arc<pipe::StopEvent>,
    workers: Vec<thread::JoinHandle<()>>,
}

impl Pipes {
    fn start(events: &mpsc::Sender<Event>) -> io::Result<Self> {
        let mut group = Self {
            stop: Arc::new(pipe::StopEvent::new()?),
            workers: Vec::new(),
        };
        for index in 0..PIPE_WORKERS {
            let mut listener = pipe::Listener::bind(PIPE, index == 0, PIPE_WORKERS)?;
            let stop = group.stop.clone();
            let events = events.clone();
            group.workers.push(
                thread::Builder::new()
                    .name(format!("IdleOff IPC {index}"))
                    .spawn(move || {
                        let mut last_error = None;
                        while !stop.signaled() {
                            match listener.accept(&stop) {
                                Ok(mut connection) => {
                                    serve(&mut connection, &events);
                                }
                                Err(error) if !stop.signaled() => {
                                    if last_error.is_none_or(|last: Instant| {
                                        last.elapsed() >= Duration::from_secs(30)
                                    }) {
                                        let _ = events.send(Event::PipeFailure(error));
                                        last_error = Some(Instant::now());
                                    }
                                    thread::sleep(Duration::from_millis(200));
                                }
                                Err(_) => break,
                            }
                        }
                    })?,
            );
        }
        Ok(group)
    }
}

impl Drop for Pipes {
    fn drop(&mut self) {
        if let Err(error) = self.stop.signal() {
            eprintln!("IdleOff: signal pipe workers: {error}");
            return;
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn serve(connection: &mut pipe::Connection<'_>, events: &mpsc::Sender<Event>) {
    let Ok(request) = Request::read(&mut connection.stream()) else {
        return;
    };
    let reply = match connection.peer() {
        Ok(peer) if peer.interactive && peer.session != 0 => {
            let (reply, replies) = mpsc::channel();
            let deadline = Instant::now() + Duration::from_millis(500);
            if events
                .send(Event::Request(request, peer, deadline, reply))
                .is_err()
            {
                return;
            }
            replies
                .recv_timeout(Duration::from_millis(500))
                .unwrap_or(Reply::Error(Failure::Unavailable))
        }
        _ => Reply::Error(Failure::AccessDenied),
    };
    if reply
        .write(&mut connection.stream(), request.command())
        .is_ok()
    {
        connection.wait_for_close();
    }
}

struct Agent {
    child: process::Child,
    _job: process::Job,
    started: u64,
    reported: bool,
}

struct Session {
    agent: Option<Agent>,
    retry_at: u64,
    connected: bool,
    tray_checked: bool,
}

struct Runtime {
    log: Log,
    store: Store,
    settings: Settings,
    monitor: Monitor,
    agents: BTreeMap<u32, Session>,
    agent_path: PathBuf,
    tray_path: PathBuf,
    blocked: Option<Blocked>,
    next_inventory: u64,
    next_maintenance: u64,
    clock_check: (u64, u64),
    time_zone: TimeZone,
    abort_retry_at: u64,
}

fn run(status: service::StatusHandle) -> io::Result<()> {
    let log = Log::open("IdleOff")?;
    let (events, receive) = mpsc::channel();
    EVENTS
        .set(events.clone())
        .map_err(|_| io::Error::other("IdleOff controls already initialized"))?;
    let &(name, dry_run) = SERVICE_MODE
        .get()
        .expect("service mode is initialized before dispatch");
    let mut runtime = Runtime::new(log, dry_run, name == SERVICE)?;
    let pipes = Pipes::start(&events).inspect_err(|error| runtime.error("start IPC", error))?;
    status
        .running()
        .inspect_err(|error| runtime.error("report SCM running", error))?;
    runtime.log.info(if dry_run {
        "Service started in dry-run mode"
    } else {
        "Service started"
    });
    runtime.event_loop(&receive);
    let stopping = status
        .stopping()
        .inspect_err(|error| runtime.error("report SCM stopping", error));
    runtime.stop_pending(power::tick_count());
    drop(pipes);
    let Runtime { log, agents, .. } = runtime;
    drop(agents);
    log.info("Service stopped");
    stopping
}

impl Runtime {
    fn new(log: Log, dry_run: bool, msi_install: bool) -> io::Result<Self> {
        let setup = (|| {
            let store = Store::open()?;
            let settings = store.load(msi_install)?;
            let now = power::tick_count();
            let awake = power::awake_millis()?;
            let pause = store.runtime(PAUSE)?;
            let pending = store.runtime(PENDING)?;
            if !dry_run {
                if let Err(error) = power::enable_shutdown() {
                    log.error(&format!("Enabling SeShutdownPrivilege: {error}"));
                }
            }
            if !dry_run && pending > now {
                match power::abort_shutdown() {
                    Ok(()) => log.info("Canceled an outstanding shutdown after service restart"),
                    Err(error) if error.raw_os_error() == Some(1116) => {}
                    Err(error) => return Err(error),
                }
            }
            if pending != 0 {
                store.set_runtime(PENDING, 0)?;
            }
            let directory = env::current_exe()?
                .parent()
                .ok_or_else(|| io::Error::other("missing program directory"))?
                .to_owned();
            Ok::<_, io::Error>((
                store,
                settings,
                now,
                awake,
                pause,
                directory,
                TimeZone::current()?,
            ))
        })();
        let (store, settings, now, awake, pause, directory, time_zone) =
            setup.inspect_err(|error| {
                log.error(&format!("Service initialization failed: {error}"));
            })?;
        Ok(Self {
            log,
            store,
            settings,
            monitor: Monitor::new(settings.config, dry_run, pause, now),
            agents: BTreeMap::new(),
            agent_path: directory.join("idleoff-agent.exe"),
            tray_path: directory.join("idleoff-tray.exe"),
            blocked: None,
            next_inventory: now,
            next_maintenance: now,
            clock_check: (now, awake),
            time_zone,
            abort_retry_at: 0,
        })
    }

    fn error(&self, operation: &str, error: &io::Error) {
        self.log.error(&format!("{operation}: {error}"));
    }

    fn event_loop(&mut self, receive: &mpsc::Receiver<Event>) {
        loop {
            let now = power::tick_count();
            if now >= self.next_maintenance {
                self.maintain(now);
                self.next_maintenance = power::tick_count().saturating_add(MAINTENANCE_MS);
            }
            self.drive(now);
            let wait = self.next_maintenance.saturating_sub(power::tick_count());
            match receive.recv_timeout(Duration::from_millis(wait)) {
                Ok(Event::Control(service::Control::Stop))
                | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Event::Control(control)) => self.control(control, power::tick_count()),
                Ok(Event::Request(request, peer, deadline, reply)) => {
                    if Instant::now() >= deadline {
                        continue;
                    }
                    let now = power::tick_count();
                    self.refresh_window(now);
                    // New activity and cancellation are applied before evaluating any deadline.
                    let result = self.request(request, peer, now);
                    self.drive(now);
                    let result = if matches!(result, Reply::Status(_)) {
                        Reply::Status(self.monitor.status(power::tick_count()))
                    } else {
                        result
                    };
                    let _ = reply.send(result);
                }
                Ok(Event::PipeFailure(error)) => self.error("Named pipe listener", &error),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn control(&mut self, control: service::Control, now: u64) {
        match control {
            service::Control::SessionsChanged => {
                self.monitor.reset(now);
                self.monitor.sessions_known = false;
                self.next_inventory = now;
            }
            service::Control::Suspend => self.monitor.set_sleeping(true, now),
            service::Control::Resume => {
                self.monitor.set_sleeping(false, now);
                self.next_inventory = now;
            }
            service::Control::Stop => return,
        }
        self.refresh_window(now);
        self.drive(now);
        self.next_maintenance = now;
    }

    fn maintain(&mut self, now: u64) {
        self.refresh_window(now);
        match power::awake_millis() {
            Ok(awake) => {
                let (previous, awake_previous) = self.clock_check;
                self.clock_check = (now, awake);
                if now
                    .saturating_sub(previous)
                    .saturating_sub(awake.saturating_sub(awake_previous))
                    >= 500
                {
                    self.monitor.set_sleeping(false, now);
                    self.next_inventory = now;
                    self.drive(now);
                }
            }
            Err(error) => {
                self.error("QueryUnbiasedInterruptTime", &error);
                self.monitor.reset(now);
            }
        }
        if self.monitor.sleeping {
            return;
        }
        if self.monitor.pause != 0 && self.monitor.pause <= now {
            // An expired persisted deadline remains harmless even if registry cleanup fails.
            if let Err(error) = self.store.set_runtime(PAUSE, 0) {
                self.error("Clear expired pause", &error);
            }
            self.monitor.set_pause(0, now);
            self.log.info("Timed pause expired. Monitoring resumed.");
        }
        if now >= self.next_inventory {
            self.inventory(now);
        }
        self.reap_agents(now);
        self.drive(now);
        self.launch_apps(now);
    }

    fn refresh_window(&mut self, now: u64) -> Option<u64> {
        let local = self
            .time_zone
            .local_millis()
            .inspect_err(|error| {
                if self.blocked != Some(Blocked::Clock) {
                    self.error("Read local time in the service startup time zone", error);
                }
            })
            .ok();
        if self.monitor.update_window(local, now) {
            self.next_maintenance = now;
        }
        local
    }

    fn inventory(&mut self, now: u64) {
        self.next_inventory = now.saturating_add(SESSIONS_MS);
        let sessions = match session::users() {
            Ok(sessions) => sessions,
            Err(error) => {
                if self.monitor.sessions_known || self.blocked != Some(Blocked::SessionInventory) {
                    self.error("Enumerate interactive sessions", &error);
                }
                self.monitor.sessions_known = false;
                self.monitor.reset(now);
                return;
            }
        };
        if !self.monitor.sessions_known {
            self.monitor.reset(now);
        }
        self.monitor.sessions_known = true;
        let missing: Vec<_> = self
            .agents
            .keys()
            .copied()
            .filter(|id| !sessions.iter().any(|session| session.id == *id))
            .collect();
        for id in missing {
            self.monitor.remove_session(id, now);
            self.drive(now);
            if let Some(agent) = self.agents.remove(&id).and_then(|entry| entry.agent) {
                self.remove_agent(id, "session ended", agent);
            }
        }
        for session in sessions {
            match self.agents.entry(session.id) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    self.monitor.add_session(session.id, now);
                    entry.insert(Session {
                        agent: None,
                        retry_at: 0,
                        connected: session.connected,
                        tray_checked: false,
                    });
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    let entry = entry.get_mut();
                    if entry.connected != session.connected {
                        self.monitor.reset(now);
                    }
                    entry.connected = session.connected;
                }
            }
        }
    }

    fn reap_agents(&mut self, now: u64) {
        let in_window = self.monitor.in_window(now);
        let mut stopped = Vec::new();
        for (&id, entry) in &mut self.agents {
            let Some(agent) = &entry.agent else {
                continue;
            };
            let reason = if !in_window {
                Some("monitoring window is closed")
            } else {
                match agent.child.exited() {
                    Ok(true) => Some("process exited"),
                    Ok(false)
                        if now.saturating_sub(agent.started) > AGENT_START_MS
                            && self.monitor.agent_stale(id, now) =>
                    {
                        Some("heartbeat timed out")
                    }
                    Ok(false) => None,
                    Err(error) => {
                        self.log.error(&format!("Query agent {id}: {error}"));
                        Some("process status unavailable")
                    }
                }
            };
            if let Some(reason) = reason {
                if let Some(agent) = entry.agent.take() {
                    stopped.push((id, reason, agent));
                }
                entry.retry_at = now.saturating_add(1_000);
                self.monitor.invalidate_agent(id, now);
            }
        }
        self.drive(now);
        for (id, reason, agent) in stopped {
            self.remove_agent(id, reason, agent);
        }
    }

    fn remove_agent(&self, id: u32, reason: &str, agent: Agent) {
        if let Err(error) = agent.child.terminate() {
            self.error("Terminate agent", &error);
        }
        self.log
            .info(&format!("Agent disconnected in session {id}: {reason}"));
    }

    fn launch_apps(&mut self, now: u64) {
        if !self.monitor.sessions_known {
            return;
        }
        for (&id, entry) in &mut self.agents {
            if entry.agent.is_none()
                && now >= entry.retry_at
                && self.monitor.in_window(power::tick_count())
            {
                // Windows binds a job to the session of its first assigned process.
                let agent = process::Job::kill_on_close().and_then(|job| {
                    let child = process::launch(id, &self.agent_path, Some(&job))?;
                    Ok(Agent {
                        child,
                        _job: job,
                        started: power::tick_count(),
                        reported: false,
                    })
                });
                match agent {
                    Ok(agent) => entry.agent = Some(agent),
                    Err(error) => {
                        self.log
                            .error(&format!("Start agent in session {id}: {error}"));
                        entry.retry_at = now.saturating_add(RETRY_MS);
                    }
                }
            }
            if self.settings.autorun && entry.connected && !entry.tray_checked {
                entry.tray_checked = true;
                if let Err(error) = process::launch(id, &self.tray_path, None) {
                    self.log
                        .error(&format!("Start tray in session {id}: {error}"));
                }
            }
        }
    }

    fn request(&mut self, request: Request, peer: pipe::Peer, now: u64) -> Reply {
        let agent = self
            .agents
            .get_mut(&peer.session)
            .and_then(|entry| entry.agent.as_mut())
            .filter(|agent| {
                agent.child.pid() == peer.pid && agent.child.exited().is_ok_and(|exited| !exited)
            });
        if let Some(agent) = agent {
            match request {
                Request::ReportActivity {
                    observed,
                    last_input,
                } => {
                    if now.saturating_sub(observed) > FRESH_MS
                        || !self.monitor.report(peer.session, observed, last_input, now)
                    {
                        return Reply::Error(Failure::InvalidState);
                    }
                    if !agent.reported {
                        agent.reported = true;
                        self.log
                            .info(&format!("Agent connected in session {}", peer.session));
                    }
                    return Reply::Status(self.monitor.status(now));
                }
                Request::CancelShutdown => return self.cancel(now),
                _ => return Reply::Error(Failure::AccessDenied),
            }
        }
        match request {
            Request::ReportActivity { .. } => Reply::Error(Failure::AccessDenied),
            Request::GetStatus => Reply::Status(self.monitor.status(now)),
            Request::GetConfig => Reply::Config(self.settings.config, self.settings.autorun),
            Request::SetConfig(config, autorun) => {
                // The enable switch is updated by SET_ENABLED and is independent of a settings edit.
                let config = idleoff_common::config::Config {
                    enabled: self.settings.config.enabled,
                    ..config
                };
                self.save(Settings { config, autorun }, now)
            }
            Request::SetEnabled(enabled) => {
                let mut settings = self.settings;
                settings.config.enabled = enabled;
                self.save(settings, now)
            }
            Request::CancelShutdown => self.cancel(now),
            Request::Pause(kind) => self.pause(Monitor::pause_deadline(kind, now), now),
            Request::Resume => self.pause(0, now),
        }
    }

    fn save(&mut self, settings: Settings, now: u64) -> Reply {
        if settings == self.settings {
            return Reply::Ok;
        }
        if let Err(error) = self.store.save(settings) {
            self.error("Save configuration", &error);
            return Reply::Error(Failure::Storage);
        }
        let config_changed = settings.config != self.settings.config;
        self.settings = settings;
        self.monitor.config = settings.config;
        if config_changed {
            self.monitor.reset(now);
            self.refresh_window(now);
        }
        self.log.info(&format!(
            "Configuration changed: {:?}, tray autostart={}",
            settings.config, settings.autorun
        ));
        Reply::Ok
    }

    fn pause(&mut self, deadline: u64, now: u64) -> Reply {
        if self.monitor.pause == deadline {
            return Reply::Ok;
        }
        if let Err(error) = self.store.set_runtime(PAUSE, deadline) {
            self.error("Save temporary pause", &error);
            return Reply::Error(Failure::Storage);
        }
        self.monitor.set_pause(deadline, now);
        self.log.info(if deadline == 0 {
            "Monitoring resumed"
        } else {
            "Monitoring paused"
        });
        Reply::Ok
    }

    fn cancel(&mut self, now: u64) -> Reply {
        if let Some(deadline) = self.monitor.pending_deadline() {
            if now >= deadline {
                return Reply::Error(Failure::InvalidState);
            }
            self.monitor.reset(now);
            return if self.abort(now) {
                Reply::Ok
            } else {
                Reply::Error(Failure::Unavailable)
            };
        }
        // A user may move the mouse to click Cancel after activity already dismissed the warning.
        if self.monitor.status(now).mode == Mode::Warning {
            self.monitor.reset(now);
            self.log.info("Shutdown countdown canceled by the user");
        }
        Reply::Ok
    }

    fn drive(&mut self, now: u64) {
        if power::installer_busy() {
            self.monitor.reset(now);
        }
        let blocked = self.monitor.blocked(now);
        if blocked != self.blocked {
            self.blocked = blocked;
            match blocked {
                Some(Blocked::OutsideSchedule) => self.log.info("Outside monitoring window"),
                Some(Blocked::Clock) => {
                    self.log.warn("Shutdown blocked: local time is unavailable")
                }
                Some(Blocked::Sleeping) => self.log.warn("Shutdown blocked: Windows is suspending"),
                Some(Blocked::SessionInventory) => self
                    .log
                    .warn("Shutdown blocked: session inventory is unavailable"),
                Some(Blocked::Agent) => self
                    .log
                    .warn("Shutdown blocked: waiting for fresh activity from a session agent"),
                Some(Blocked::NoLogin) => self.log.warn(
                    "Shutdown blocked: no logged-on user and unattended shutdown is disabled",
                ),
                None => self.log.info("Monitoring conditions restored"),
            }
        }
        match self.monitor.action(now) {
            Some(Action::Start) => self.initiate(),
            Some(Action::Abort) if now >= self.abort_retry_at => {
                self.abort(now);
            }
            Some(Action::Finish) => {
                if !self.monitor.dry_run {
                    self.log
                        .warn("Windows is still running after the shutdown request");
                    self.clear_pending();
                }
                self.monitor.completed(now);
            }
            _ => {}
        }
    }

    fn initiate(&mut self) {
        // Recheck membership immediately before taking an action with system-wide effects.
        self.inventory(power::tick_count());
        let now = power::tick_count();
        self.refresh_window(now);
        if self.monitor.action(now) != Some(Action::Start) {
            return;
        }
        if self.agents.values().any(|entry| {
            entry
                .agent
                .as_ref()
                .is_none_or(|agent| !matches!(agent.child.exited(), Ok(false)))
        }) {
            self.monitor.reset(now);
            return;
        }
        if !self.monitor.dry_run {
            if let Err(error) = power::enable_shutdown() {
                self.error("Enable shutdown privilege", &error);
                self.monitor.failed(power::tick_count());
                return;
            }
        }
        let grace = self.monitor.grace_seconds();
        let now = power::tick_count();
        let Some(local) = self.refresh_window(now) else {
            return;
        };
        if self.monitor.action(now) != Some(Action::Start) {
            return;
        }
        // Check the projected civil time too, in case DST skips the end of the window.
        if grace != 0 {
            let schedule = self.settings.config.schedule;
            let future = self
                .time_zone
                .local_millis_after(grace)
                .inspect_err(|error| self.error("Project local time at shutdown", error))
                .ok();
            if future.and_then(|time| schedule.window_at(time)) != schedule.window_at(local) {
                return;
            }
        }
        if power::installer_busy() {
            self.monitor.reset(now);
            return;
        }
        let result = if self.monitor.dry_run {
            self.log
                .info("Dry-run: would initiate automatic shutdown due to inactivity");
            Ok(())
        } else {
            power::initiate_shutdown(grace, self.settings.config.force)
        };
        if let Err(error) = result {
            self.error("Initiate automatic shutdown", &error);
            self.monitor.failed(power::tick_count());
            return;
        }
        let deadline = power::tick_count().saturating_add(u64::from(grace) * 1000);
        self.monitor.started(deadline);
        if !self.monitor.dry_run {
            if let Err(error) = self.store.set_runtime(PENDING, deadline) {
                self.error("Record pending shutdown", &error);
                self.monitor.reset(now);
                self.abort(now);
            } else {
                self.log.info("Automatic shutdown initiated");
            }
        }
        if grace != 0 {
            let now = power::tick_count();
            self.refresh_window(now);
            if self.monitor.action(now) == Some(Action::Abort) {
                self.abort(now);
            }
        }
    }

    fn abort(&mut self, now: u64) -> bool {
        if !self.monitor.dry_run {
            match power::abort_shutdown() {
                Ok(()) => {}
                Err(error) if error.raw_os_error() == Some(1116) => {}
                Err(error) => {
                    self.error("AbortSystemShutdownW", &error);
                    self.abort_retry_at = now.saturating_add(400);
                    return false;
                }
            }
            self.clear_pending();
        }
        self.log.info(if self.monitor.dry_run {
            "Dry-run shutdown canceled"
        } else {
            "Pending shutdown canceled"
        });
        self.monitor.completed(now);
        self.abort_retry_at = 0;
        true
    }

    fn clear_pending(&self) {
        if let Err(error) = self.store.set_runtime(PENDING, 0) {
            self.error("Clear pending shutdown record", &error);
        }
    }

    fn stop_pending(&mut self, now: u64) {
        if self
            .monitor
            .pending_deadline()
            .is_some_and(|deadline| now < deadline)
        {
            self.abort(now);
        }
    }
}
