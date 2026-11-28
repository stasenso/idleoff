use crate::types::*;
use std::{
    io, mem, ptr,
    sync::OnceLock,
    time::{Duration, Instant},
};

const STOPPED: u32 = 1;
const START_PENDING: u32 = 2;
const STOP_PENDING: u32 = 3;
const RUNNING: u32 = 4;
const QUERY: u32 = 4;
const START: u32 = 0x10;
const STOP: u32 = 0x20;
const DELETE: u32 = 0x10000;

#[repr(C)]
#[derive(Default)]
struct ServiceStatus {
    kind: u32,
    state: u32,
    accepts: u32,
    exit: u32,
    specific_exit: u32,
    checkpoint: u32,
    wait_hint: u32,
}

#[repr(C)]
#[derive(Default)]
struct StatusProcess {
    status: ServiceStatus,
    pid: u32,
    flags: u32,
}

#[repr(C)]
struct ServiceTable {
    name: *mut u16,
    main: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
}

#[repr(C)]
struct Action {
    kind: u32,
    delay: u32,
}

#[repr(C)]
struct FailureActions {
    reset_period: u32,
    reboot_message: *mut u16,
    command: *mut u16,
    count: u32,
    actions: *mut Action,
}

#[repr(C)]
struct Description {
    description: *mut u16,
}

type Handler = unsafe extern "system" fn(u32, u32, Raw, Raw) -> u32;

#[link(name = "advapi32")]
extern "system" {
    fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> Raw;
    fn CreateServiceW(
        scm: Raw,
        name: *const u16,
        display: *const u16,
        access: u32,
        kind: u32,
        start: u32,
        error: u32,
        path: *const u16,
        group: *const u16,
        tag: *mut u32,
        dependencies: *const u16,
        user: *const u16,
        password: *const u16,
    ) -> Raw;
    fn OpenServiceW(scm: Raw, name: *const u16, access: u32) -> Raw;
    fn StartServiceW(service: Raw, count: u32, arguments: *const *const u16) -> i32;
    fn ControlService(service: Raw, control: u32, status: *mut ServiceStatus) -> i32;
    fn DeleteService(service: Raw) -> i32;
    fn ChangeServiceConfig2W(service: Raw, level: u32, info: Raw) -> i32;
    fn QueryServiceStatusEx(
        service: Raw,
        level: u32,
        buffer: Raw,
        size: u32,
        needed: *mut u32,
    ) -> i32;
    fn CloseServiceHandle(handle: Raw) -> i32;
    fn StartServiceCtrlDispatcherW(table: *const ServiceTable) -> i32;
    fn RegisterServiceCtrlHandlerExW(name: *const u16, handler: Handler, context: Raw) -> Raw;
    fn SetServiceStatus(handle: Raw, status: *const ServiceStatus) -> i32;
}

struct Sc(Raw);
impl Sc {
    fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Sc {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> io::Result<Sc> {
    Sc::new(unsafe { OpenSCManagerW(ptr::null(), ptr::null(), access) })
}

fn open(name: &str, access: u32) -> io::Result<Sc> {
    let scm = manager(1)?;
    Sc::new(unsafe { OpenServiceW(scm.0, wide(name).as_ptr(), access) })
}

fn query(service: &Sc) -> io::Result<StatusProcess> {
    let mut result = StatusProcess::default();
    let mut needed = 0;
    check(unsafe {
        QueryServiceStatusEx(
            service.0,
            0,
            (&mut result as *mut StatusProcess).cast(),
            mem::size_of::<StatusProcess>() as u32,
            &mut needed,
        )
    })?;
    Ok(result)
}

pub fn state(name: &str) -> io::Result<&'static str> {
    Ok(match query(&open(name, QUERY)?)?.status.state {
        STOPPED => "stopped",
        START_PENDING => "starting",
        STOP_PENDING => "stopping",
        RUNNING => "running",
        _ => "waiting",
    })
}

pub fn server_pid(name: &str) -> io::Result<u32> {
    let status = query(&open(name, QUERY)?)?;
    if status.status.state == RUNNING && status.pid != 0 {
        Ok(status.pid)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "service is not running",
        ))
    }
}

pub fn installed_name<'a>(name: &'a str, legacy: &'a str) -> io::Result<&'a str> {
    match open(name, QUERY) {
        Ok(_) => Ok(name),
        Err(error) if error.raw_os_error() == Some(1060) => Ok(legacy),
        Err(error) => Err(error),
    }
}

pub fn install(name: &str, image: &str) -> io::Result<()> {
    let scm = manager(3)?;
    let name = wide(name);
    let image = wide(image);
    let service = Sc::new(unsafe {
        CreateServiceW(
            scm.0,
            name.as_ptr(),
            name.as_ptr(),
            2 | DELETE,
            0x10,
            2,
            1,
            image.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
        )
    })?;
    let mut actions = [
        Action {
            kind: 1,
            delay: 1_000,
        },
        Action {
            kind: 1,
            delay: 5_000,
        },
        Action {
            kind: 1,
            delay: 30_000,
        },
    ];
    let mut recovery = FailureActions {
        reset_period: 86_400,
        reboot_message: ptr::null_mut(),
        command: ptr::null_mut(),
        count: actions.len() as u32,
        actions: actions.as_mut_ptr(),
    };
    let mut message = wide("Automatically shuts down the computer after user inactivity.");
    let mut description = Description {
        description: message.as_mut_ptr(),
    };
    let mut also_on_error = 1i32;
    let result = check(unsafe {
        ChangeServiceConfig2W(service.0, 2, (&mut recovery as *mut FailureActions).cast())
    })
    .and_then(|_| {
        check(unsafe {
            ChangeServiceConfig2W(service.0, 4, (&mut also_on_error as *mut i32).cast())
        })
    })
    .and_then(|_| {
        check(unsafe {
            ChangeServiceConfig2W(service.0, 1, (&mut description as *mut Description).cast())
        })
    });
    if result.is_err() {
        check(unsafe { DeleteService(service.0) })?;
    }
    result
}

fn wait_for(service: &Sc, wanted: u32, pending: u32) -> io::Result<()> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let current = query(service)?.status.state;
        if current == wanted {
            return Ok(());
        }
        if current != pending {
            return Err(io::Error::other(format!("unexpected SCM status {current}")));
        }
        if Instant::now() >= end {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "waiting for service",
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn start(name: &str) -> io::Result<()> {
    let service = open(name, START | QUERY)?;
    match query(&service)?.status.state {
        RUNNING => return Ok(()),
        START_PENDING => {}
        _ => check(unsafe { StartServiceW(service.0, 0, ptr::null()) })?,
    }
    wait_for(&service, RUNNING, START_PENDING)
}

fn stop_open(service: &Sc) -> io::Result<()> {
    match query(service)?.status.state {
        STOPPED => return Ok(()),
        STOP_PENDING => {}
        START_PENDING => {
            wait_for(service, RUNNING, START_PENDING)?;
            return stop_open(service);
        }
        _ => {
            let mut status = ServiceStatus::default();
            check(unsafe { ControlService(service.0, 1, &mut status) })?;
        }
    }
    wait_for(service, STOPPED, STOP_PENDING)
}

pub fn stop(name: &str) -> io::Result<()> {
    stop_open(&open(name, STOP | QUERY)?)
}

pub fn uninstall(name: &str) -> io::Result<()> {
    let service = open(name, STOP | QUERY | DELETE)?;
    stop_open(&service)?;
    check(unsafe { DeleteService(service.0) })
}

#[derive(Clone, Copy)]
pub enum Control {
    Stop,
    SessionsChanged,
    Suspend,
    Resume,
}

type Main = fn(StatusHandle) -> io::Result<()>;
type Controls = fn(Control);

struct Dispatch {
    name: Vec<u16>,
    main: Main,
    controls: Controls,
}

static DISPATCH: OnceLock<Dispatch> = OnceLock::new();
static RESULT: OnceLock<io::Result<()>> = OnceLock::new();

#[derive(Clone, Copy)]
pub struct StatusHandle(Raw);
impl StatusHandle {
    fn set(self, state: u32, exit: u32) -> io::Result<()> {
        let pending = matches!(state, START_PENDING | STOP_PENDING);
        let status = ServiceStatus {
            kind: 0x10,
            state,
            accepts: if state == RUNNING {
                1 | 4 | 0x40 | 0x80
            } else {
                0
            },
            exit,
            specific_exit: 0,
            checkpoint: u32::from(pending),
            wait_hint: if pending { 8_000 } else { 0 },
        };
        check(unsafe { SetServiceStatus(self.0, &status) })
    }

    pub fn running(self) -> io::Result<()> {
        self.set(RUNNING, 0)
    }
    pub fn stopping(self) -> io::Result<()> {
        self.set(STOP_PENDING, 0)
    }
}

unsafe extern "system" fn control(code: u32, event: u32, _: Raw, _: Raw) -> u32 {
    let event = match (code, event) {
        (1 | 5, _) => Control::Stop,
        (14, _) => Control::SessionsChanged,
        (13, 4) => Control::Suspend,
        (13, 6 | 7 | 18) => Control::Resume,
        (4 | 13, _) => return 0,
        _ => return 120,
    };
    let Some(dispatch) = DISPATCH.get() else {
        return 1062;
    };
    if std::panic::catch_unwind(|| (dispatch.controls)(event)).is_err() {
        1359
    } else {
        0
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let Some(dispatch) = DISPATCH.get() else {
        return;
    };
    let raw =
        unsafe { RegisterServiceCtrlHandlerExW(dispatch.name.as_ptr(), control, ptr::null_mut()) };
    let result = if raw.is_null() {
        Err(io::Error::last_os_error())
    } else {
        let status = StatusHandle(raw);
        let result = status.set(START_PENDING, 0).and_then(|_| {
            std::panic::catch_unwind(|| (dispatch.main)(status))
                .unwrap_or_else(|_| Err(io::Error::other("service main panicked")))
        });
        let exit = result
            .as_ref()
            .err()
            .map_or(0, |err| err.raw_os_error().unwrap_or(1359) as u32);
        let stopped = status.set(STOPPED, exit);
        result.and(stopped)
    };
    let _ = RESULT.set(result);
}

pub fn dispatch(name: &str, main: Main, controls: Controls) -> io::Result<()> {
    DISPATCH
        .set(Dispatch {
            name: wide(name),
            main,
            controls,
        })
        .map_err(|_| io::Error::other("SCM dispatcher already initialized"))?;
    let mut name = wide(name);
    let table = [
        ServiceTable {
            name: name.as_mut_ptr(),
            main: Some(service_main),
        },
        ServiceTable {
            name: ptr::null_mut(),
            main: None,
        },
    ];
    check(unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) })?;
    match RESULT.get() {
        Some(Err(error)) => Err(error.raw_os_error().map_or_else(
            || io::Error::other(error.to_string()),
            io::Error::from_raw_os_error,
        )),
        _ => Ok(()),
    }
}
