use idleoff_common::{
    config::Config,
    protocol::{Mode, Pause, Status},
};
use std::collections::BTreeMap;

pub const FRESH_MS: u64 = 3_500;
const GRACE_SECONDS: u32 = 5;
const REQUEST_SETTLE_MS: u64 = 60_000;

#[derive(Clone, Copy)]
struct Sample {
    observed: u64,
    last_input: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    OutsideSchedule,
    Clock,
    Sleeping,
    SessionInventory,
    Agent,
    NoLogin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Abort,
    Finish,
}

struct Pending {
    activity: u64,
    deadline: u64,
    invalidated: bool,
}

struct Window {
    local_start: u64,
    deadline: u64,
}

pub struct Monitor {
    pub config: Config,
    pub dry_run: bool,
    pub pause: u64,
    pub sleeping: bool,
    pub sessions_known: bool,
    sessions: BTreeMap<u32, Option<Sample>>,
    floor: u64,
    retry_at: u64,
    pending: Option<Pending>,
    window: Option<Window>,
    clock_known: bool,
}

impl Monitor {
    pub fn new(config: Config, dry_run: bool, pause: u64, now: u64) -> Self {
        Self {
            config,
            dry_run,
            pause,
            sleeping: false,
            sessions_known: false,
            sessions: BTreeMap::new(),
            floor: now,
            retry_at: 0,
            pending: None,
            window: None,
            clock_known: false,
        }
    }

    pub fn update_window(&mut self, local_millis: Option<u64>, now: u64) -> bool {
        let window = local_millis.and_then(|local| {
            let (start, end) = self.config.schedule.window_at(local)?;
            Some(Window {
                local_start: start,
                deadline: now.saturating_add(end - local),
            })
        });
        let changed = self.clock_known != local_millis.is_some()
            || self.window.as_ref().map(|window| window.local_start)
                != window.as_ref().map(|window| window.local_start)
            || (window.is_some() && !self.in_window(now));
        self.clock_known = local_millis.is_some();
        self.window = window;
        if changed {
            self.reset(now);
        }
        changed
    }

    pub fn in_window(&self, now: u64) -> bool {
        self.fits_before_close(now, 0)
    }

    fn fits_before_close(&self, now: u64, wait: u64) -> bool {
        self.window
            .as_ref()
            .is_some_and(|window| now.saturating_add(wait) < window.deadline)
    }

    pub fn grace_seconds(&self) -> u32 {
        if self.config.warning_enabled {
            GRACE_SECONDS
        } else {
            0
        }
    }

    pub fn reset(&mut self, now: u64) {
        self.floor = now;
        self.retry_at = 0;
        if let Some(pending) = &mut self.pending {
            pending.invalidated = true;
        }
    }

    pub fn set_sleeping(&mut self, sleeping: bool, now: u64) {
        self.sleeping = sleeping;
        for sample in self.sessions.values_mut() {
            *sample = None;
        }
        self.reset(now);
    }

    pub fn add_session(&mut self, id: u32, now: u64) {
        self.sessions.insert(id, None);
        self.reset(now);
    }

    pub fn remove_session(&mut self, id: u32, now: u64) {
        self.sessions.remove(&id);
        self.reset(now);
    }

    pub fn invalidate_agent(&mut self, id: u32, now: u64) {
        if let Some(sample) = self.sessions.get_mut(&id) {
            *sample = None;
            self.reset(now);
        }
    }

    pub fn agent_stale(&self, id: u32, now: u64) -> bool {
        self.sessions
            .get(&id)
            .and_then(|entry| *entry)
            .is_none_or(|sample| now.saturating_sub(sample.observed) > FRESH_MS)
    }

    pub fn report(&mut self, id: u32, observed: u64, last_input: u64, now: u64) -> bool {
        if !self.in_window(now)
            || self.sleeping
            || last_input > observed
            || observed > now
            || now - observed > FRESH_MS
        {
            return false;
        }
        let stale = self.agent_stale(id, now);
        let Some(slot) = self.sessions.get_mut(&id) else {
            return false;
        };
        if slot.is_some_and(|previous| {
            observed < previous.observed || last_input < previous.last_input
        }) {
            return false;
        }
        *slot = Some(Sample {
            observed,
            last_input,
        });
        if stale {
            self.reset(now);
        }
        true
    }

    pub fn pause_deadline(kind: Pause, now: u64) -> u64 {
        match kind {
            Pause::Minutes30 => now.saturating_add(30 * 60_000),
            Pause::Hour => now.saturating_add(60 * 60_000),
            Pause::UntilReboot => u64::MAX,
        }
    }

    pub fn set_pause(&mut self, deadline: u64, now: u64) {
        self.pause = deadline;
        self.reset(now);
    }

    pub fn blocked(&self, now: u64) -> Option<Blocked> {
        if !self.clock_known {
            return Some(Blocked::Clock);
        }
        if !self.in_window(now) {
            return Some(Blocked::OutsideSchedule);
        }
        if self.sleeping {
            return Some(Blocked::Sleeping);
        }
        if !self.sessions_known {
            return Some(Blocked::SessionInventory);
        }
        if self.sessions.is_empty() && !self.config.without_login {
            return Some(Blocked::NoLogin);
        }
        if self.sessions.keys().any(|&id| self.agent_stale(id, now)) {
            return Some(Blocked::Agent);
        }
        None
    }

    fn latest(&self) -> u64 {
        self.sessions
            .values()
            .flatten()
            .fold(self.floor, |last, sample| last.max(sample.last_input))
    }

    fn remaining(&self, now: u64) -> u64 {
        (u64::from(self.config.idle_seconds) * 1000)
            .saturating_sub(now.saturating_sub(self.latest()))
    }

    fn samples_reach_deadline(&self) -> bool {
        let deadline = self
            .latest()
            .saturating_add(u64::from(self.config.idle_seconds) * 1000);
        self.sessions
            .values()
            .flatten()
            .all(|sample| sample.observed >= deadline)
    }

    pub fn status(&self, now: u64) -> Status {
        let mut status = Status {
            mode: Mode::Waiting,
            idle_seconds: None,
            remaining_seconds: None,
            enabled: self.config.enabled,
            dry_run: self.dry_run,
            schedule: self.config.schedule,
        };
        let blocked = self.blocked(now);
        if blocked.is_none() {
            status.idle_seconds =
                Some((now.saturating_sub(self.latest()) / 1000).min(u32::MAX as u64 - 1) as u32);
        }
        status.mode = if !self.config.enabled {
            Mode::Disabled
        } else if self.pause != 0 {
            Mode::Paused
        } else if blocked == Some(Blocked::OutsideSchedule) {
            Mode::OutsideSchedule
        } else if status.idle_seconds.is_none() {
            Mode::Waiting
        } else if let Some(pending) = &self.pending {
            status.remaining_seconds =
                Some(pending.deadline.saturating_sub(now).div_ceil(1000) as u32);
            Mode::ShuttingDown
        } else if self.retry_at > now {
            Mode::Waiting
        } else {
            let remaining = self.remaining(now);
            let can_finish =
                self.fits_before_close(now, remaining + u64::from(self.grace_seconds()) * 1000);
            status.remaining_seconds = can_finish.then_some(remaining.div_ceil(1000) as u32);
            if can_finish
                && self.config.warning_enabled
                && remaining <= u64::from(self.config.warning_seconds) * 1000
            {
                Mode::Warning
            } else {
                Mode::Active
            }
        };
        status
    }

    pub fn action(&self, now: u64) -> Option<Action> {
        let allowed = self.config.enabled && self.pause == 0 && self.blocked(now).is_none();
        if let Some(pending) = &self.pending {
            if now < pending.deadline {
                if !allowed
                    || !self.fits_before_close(now, pending.deadline - now)
                    || self.latest() > pending.activity
                    || pending.invalidated
                {
                    return Some(Action::Abort);
                }
            } else if self.dry_run || now >= pending.deadline.saturating_add(REQUEST_SETTLE_MS) {
                return Some(Action::Finish);
            }
        } else if allowed
            && now >= self.retry_at
            && self.remaining(now) == 0
            && self.fits_before_close(now, u64::from(self.grace_seconds()) * 1000)
            && self.samples_reach_deadline()
        {
            return Some(Action::Start);
        }
        None
    }

    pub fn pending_deadline(&self) -> Option<u64> {
        self.pending.as_ref().map(|pending| pending.deadline)
    }

    pub fn started(&mut self, deadline: u64) {
        self.pending = Some(Pending {
            activity: self.latest(),
            deadline,
            invalidated: false,
        });
    }

    pub fn completed(&mut self, now: u64) {
        self.pending = None;
        self.reset(now);
    }

    pub fn failed(&mut self, now: u64) {
        self.completed(now);
        self.retry_at = now.saturating_add(60_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;
    const DAY: u64 = 24 * HOUR;

    fn monitor() -> Monitor {
        let mut monitor = Monitor::new(
            Config {
                idle_seconds: 5,
                warning_seconds: 2,
                ..Config::default()
            },
            true,
            0,
            1_000,
        );
        monitor.sessions_known = true;
        monitor.update_window(Some(DAY + 22 * HOUR), 1_000);
        monitor
    }

    #[test]
    fn discards_idle_time_outside_the_window_and_across_occurrences() {
        let mut model = monitor();
        let closes = 2 * DAY + 7 * HOUR;
        model.update_window(Some(closes), 10_000);
        assert_eq!(model.status(1_000_000).mode, Mode::OutsideSchedule);
        assert_eq!(model.status(1_000_000).idle_seconds, None);
        assert_eq!(model.action(1_000_000), None);
        model.add_session(2, 1_000_001);
        assert!(!model.report(2, 1_000_001, 0, 1_000_001));
        model.remove_session(2, 1_000_002);

        let start = 2 * DAY + 22 * HOUR;
        model.update_window(Some(start), 2_000_000);
        assert_eq!(model.status(2_000_000).remaining_seconds, Some(5));
        assert_eq!(model.action(2_005_000), Some(Action::Start));

        // Even when Windows skips the intervening closed hours, the next
        // calendar occurrence must start its own monotonic timer.
        model.update_window(Some(start + DAY), 2_005_001);
        assert_eq!(model.status(2_005_001).idle_seconds, Some(0));
        assert_eq!(model.action(2_005_001), None);
    }

    #[test]
    fn grace_must_finish_in_the_window_and_pending_shutdown_can_be_aborted() {
        let mut model = monitor();
        let closes = 2 * DAY + 7 * HOUR;
        model.update_window(Some(closes - 5_000), 6_100);
        assert_eq!(model.action(6_100), None);
        assert_eq!(model.status(6_100).remaining_seconds, None);

        model.update_window(Some(closes - 7_000), 6_200);
        assert_eq!(model.action(6_200), Some(Action::Start));
        model.started(11_200);
        model.update_window(Some(closes - 300), 6_400);
        assert_eq!(model.action(6_400), Some(Action::Abort));
        model.update_window(Some(closes), 6_700);
        assert_eq!(model.action(6_700), Some(Action::Abort));
        assert_eq!(model.status(6_700).mode, Mode::OutsideSchedule);

        model.update_window(None, 6_800);
        assert_eq!(model.blocked(6_800), Some(Blocked::Clock));
        assert_eq!(model.action(6_800), Some(Action::Abort));
    }

    #[test]
    fn idle_countdown_and_reset() {
        let mut model = monitor();
        assert_eq!(model.status(2_999).mode, Mode::Active);
        let status = model.status(4_001);
        assert_eq!(
            (status.mode, status.idle_seconds, status.remaining_seconds),
            (Mode::Warning, Some(3), Some(2))
        );
        assert_eq!(model.action(6_000), Some(Action::Start));
        model.reset(6_000);
        assert_eq!(model.status(6_000).remaining_seconds, Some(5));
        assert_eq!(model.action(6_000), None);
    }

    #[test]
    fn most_recent_session_and_missing_or_stale_agent() {
        let mut model = monitor();
        model.add_session(1, 1_000);
        model.add_session(2, 1_000);
        assert!(model.report(1, 1_000, 500, 1_000));
        assert_eq!(model.blocked(1_000), Some(Blocked::Agent));
        assert!(model.report(2, 1_000, 700, 1_000));
        assert!(model.report(1, 4_000, 500, 4_000));
        assert!(model.report(2, 4_000, 3_500, 4_000));
        assert_eq!(model.status(4_000).remaining_seconds, Some(5));
        assert_eq!(model.action(8_500), None);
        assert_eq!(model.status(8_500).mode, Mode::Waiting);
        assert!(model.report(1, 8_500, 500, 8_500));
        assert!(model.report(2, 8_500, 3_500, 8_500));
        assert_eq!(model.status(8_500).remaining_seconds, Some(5));
        model.remove_session(2, 9_000);
        assert_eq!(model.status(9_000).remaining_seconds, Some(5));
    }

    #[test]
    fn pause_resume_and_sleep_reset() {
        let mut model = monitor();
        let deadline = Monitor::pause_deadline(Pause::Minutes30, 4_000);
        assert_eq!(deadline, 1_804_000);
        assert_eq!(Monitor::pause_deadline(Pause::Hour, 4_000), 3_604_000);
        assert_eq!(Monitor::pause_deadline(Pause::UntilReboot, 4_000), u64::MAX);
        model.set_pause(deadline, 4_000);
        assert_eq!(model.status(deadline - 1).mode, Mode::Paused);
        model.set_pause(0, deadline);
        assert_eq!(model.status(deadline).remaining_seconds, Some(5));
        model.set_sleeping(true, deadline + 10);
        assert_eq!(model.action(deadline + 100_000), None);
        model.set_sleeping(false, deadline + 100_001);
        assert_eq!(model.status(deadline + 100_001).remaining_seconds, Some(5));
    }

    #[test]
    fn cancellation_and_lost_agent_abort_pending_shutdown() {
        let mut model = monitor();
        model.add_session(1, 1_000);
        assert!(model.report(1, 1_000, 0, 1_000));
        assert!(model.report(1, 4_000, 0, 4_000));
        assert_eq!(model.action(6_000), None);
        assert!(model.report(1, 6_000, 0, 6_000));
        assert_eq!(model.action(6_000), Some(Action::Start));
        model.started(11_000);
        assert_eq!(model.action(6_001), None);
        assert!(model.report(1, 6_200, 6_190, 6_200));
        assert_eq!(model.action(6_200), Some(Action::Abort));
        model.completed(6_200);
        model.started(16_200);
        assert_eq!(model.action(9_701), Some(Action::Abort));
        model.completed(9_701);
        model.started(16_200);
        model.reset(10_000);
        assert_eq!(model.action(10_000), Some(Action::Abort));
    }

    #[test]
    fn blocks_shutdown_without_login_when_disabled_and_on_inventory_error() {
        let mut model = monitor();
        model.config.without_login = false;
        assert_eq!(model.blocked(9_000), Some(Blocked::NoLogin));
        assert_eq!(model.action(9_000), None);
        model.config.without_login = true;
        model.sessions_known = false;
        assert_eq!(model.action(9_000), None);
        model.sessions_known = true;
        assert_eq!(model.action(9_000), Some(Action::Start));
    }
}
