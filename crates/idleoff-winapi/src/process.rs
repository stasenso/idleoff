use crate::types::*;
use std::{
    ffi::OsString,
    io, mem,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};

#[repr(C)]
struct StartupInfo {
    size: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    columns: u32,
    rows: u32,
    fill: u32,
    flags: u32,
    show: u16,
    reserved_size: u16,
    reserved2: *mut u8,
    stdin: Raw,
    stdout: Raw,
    stderr: Raw,
}

#[repr(C)]
struct ProcessInformation {
    process: Raw,
    thread: Raw,
    pid: u32,
    thread_id: u32,
}

#[repr(C)]
struct BasicLimits {
    process_time: i64,
    job_time: i64,
    flags: u32,
    min_working_set: usize,
    max_working_set: usize,
    max_processes: u32,
    affinity: usize,
    priority: u32,
    scheduling: u32,
}

#[repr(C)]
struct ExtendedLimits {
    basic: BasicLimits,
    io: [u64; 6],
    process_memory: usize,
    job_memory: usize,
    peak_process: usize,
    peak_job: usize,
}

#[repr(C)]
struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attributes: *const Attributes, name: *const u16) -> Raw;
    fn SetInformationJobObject(job: Raw, class: i32, info: Raw, size: u32) -> i32;
    fn AssignProcessToJobObject(job: Raw, process: Raw) -> i32;
    fn TerminateProcess(process: Raw, exit: u32) -> i32;
    fn ResumeThread(thread: Raw) -> u32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Raw;
    fn Process32FirstW(snapshot: Raw, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: Raw, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Raw;
    fn QueryFullProcessImageNameW(process: Raw, flags: u32, path: *mut u16, len: *mut u32) -> i32;
    fn CompareStringOrdinal(
        a: *const u16,
        alen: i32,
        b: *const u16,
        blen: i32,
        ignore_case: i32,
    ) -> i32;
    fn MoveFileExW(old: *const u16, new: *const u16, flags: u32) -> i32;
    fn CreateDirectoryW(path: *const u16, security: *const Attributes) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn CreateProcessAsUserW(
        token: Raw,
        image: *const u16,
        args: *mut u16,
        process_sa: *const Attributes,
        thread_sa: *const Attributes,
        inherit: i32,
        flags: u32,
        environment: Raw,
        dir: *const u16,
        startup: *const StartupInfo,
        result: *mut ProcessInformation,
    ) -> i32;
}

#[link(name = "userenv")]
extern "system" {
    fn CreateEnvironmentBlock(environment: *mut Raw, token: Raw, inherit: i32) -> i32;
    fn DestroyEnvironmentBlock(environment: Raw) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetKnownFolderPath(
        folder: *const Guid,
        flags: u32,
        token: Raw,
        path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(memory: Raw);
}

fn path_wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

struct Environment(Raw);
impl Drop for Environment {
    fn drop(&mut self) {
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

pub struct Job(Handle);
impl Job {
    pub fn kill_on_close() -> io::Result<Self> {
        let job = Handle::new(unsafe { CreateJobObjectW(ptr::null(), ptr::null()) })?;
        let mut limits: ExtendedLimits = unsafe { mem::zeroed() };
        limits.basic.flags = 0x2000;
        check(unsafe {
            SetInformationJobObject(
                job.raw(),
                9,
                (&mut limits as *mut ExtendedLimits).cast(),
                mem::size_of::<ExtendedLimits>() as u32,
            )
        })?;
        Ok(Self(job))
    }
}

pub struct Child {
    process: Handle,
    pid: u32,
}

impl Child {
    pub fn pid(&self) -> u32 {
        self.pid
    }
    pub fn exited(&self) -> io::Result<bool> {
        self.process.wait(0)
    }
    pub fn terminate(&self) -> io::Result<()> {
        if self.exited()? {
            return Ok(());
        }
        terminate(&self.process)
    }
}

fn terminate(process: &Handle) -> io::Result<()> {
    if let Err(error) = check(unsafe { TerminateProcess(process.raw(), 0) }) {
        if process.wait(0)? {
            return Ok(());
        }
        return Err(error);
    }
    if process.wait(3_000)? {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "waiting for child process exit",
        ))
    }
}

pub fn launch(session: u32, image: &Path, job: Option<&Job>) -> io::Result<Child> {
    let token = crate::session::user_token(session)?;
    let mut raw = ptr::null_mut();
    check(unsafe { CreateEnvironmentBlock(&mut raw, token.raw(), 0) })?;
    let environment = Environment(raw);
    let mut desktop = wide(r"winsta0\default");
    let mut startup: StartupInfo = unsafe { mem::zeroed() };
    startup.size = mem::size_of::<StartupInfo>() as u32;
    startup.desktop = desktop.as_mut_ptr();
    let executable = path_wide(image);
    let mut args = Vec::with_capacity(executable.len() + 2);
    args.push(b'"' as u16);
    args.extend_from_slice(&executable[..executable.len() - 1]);
    args.extend([b'"' as u16, 0]);
    let mut result: ProcessInformation = unsafe { mem::zeroed() };
    check(unsafe {
        CreateProcessAsUserW(
            token.raw(),
            executable.as_ptr(),
            args.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            0x400 | 4,
            environment.0,
            ptr::null(),
            &startup,
            &mut result,
        )
    })?;
    let process = Handle::new(result.process)?;
    let thread = Handle::new(result.thread)?;
    let started = (|| {
        if let Some(job) = job {
            check(unsafe { AssignProcessToJobObject(job.0.raw(), process.raw()) })?;
        }
        if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if let Err(error) = started {
        terminate(&process)?;
        return Err(error);
    }
    Ok(Child {
        process,
        pid: result.pid,
    })
}

pub fn program_files() -> io::Result<PathBuf> {
    let id = Guid {
        a: 0x905e63b6,
        b: 0xc1bf,
        c: 0x494e,
        d: [0xb2, 0x9c, 0x65, 0xb7, 0x32, 0xd3, 0xd2, 0x1a],
    };
    let mut path = ptr::null_mut();
    let result = unsafe { SHGetKnownFolderPath(&id, 0, ptr::null_mut(), &mut path) };
    let dir = if result < 0 {
        Err(io::Error::from_raw_os_error(result))
    } else if path.is_null() {
        Err(io::Error::other("Program Files path is missing"))
    } else {
        let mut len = 0;
        while unsafe { *path.add(len) } != 0 {
            len += 1;
        }
        let os = OsString::from_wide(unsafe { std::slice::from_raw_parts(path, len) });
        Ok(PathBuf::from(os))
    };
    unsafe { CoTaskMemFree(path.cast()) };
    dir
}

pub fn create_install_dir(path: &Path) -> io::Result<()> {
    let sd =
        crate::security::descriptor("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)")?;
    let attributes = Attributes {
        size: mem::size_of::<Attributes>() as u32,
        descriptor: sd.0,
        inherit: 0,
    };
    check(unsafe { CreateDirectoryW(path_wide(path).as_ptr(), &attributes) })
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    same_wide(&path_wide(a), &path_wide(b))
}

fn same_wide(a: &[u16], b: &[u16]) -> bool {
    unsafe { CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) == 2 }
}

pub fn delete_after_reboot(path: &Path) -> io::Result<()> {
    check(unsafe { MoveFileExW(path_wide(path).as_ptr(), ptr::null(), 4) })
}

pub fn terminate_images(images: &[PathBuf]) -> io::Result<()> {
    let targets: Vec<_> = images
        .iter()
        .filter_map(|path| Some((path_wide(path), wide(path.file_name()?.to_str()?))))
        .collect();
    let snapshot = Handle::new(unsafe { CreateToolhelp32Snapshot(2, 0) })?;
    let mut entry: ProcessEntry = unsafe { mem::zeroed() };
    entry.size = mem::size_of::<ProcessEntry>() as u32;
    let mut found = unsafe { Process32FirstW(snapshot.raw(), &mut entry) };
    let mut path = vec![0; 32_768];
    while found != 0 {
        let exe = &entry.exe[..entry
            .exe
            .iter()
            .position(|&value| value == 0)
            .map_or(260, |len| len + 1)];
        if targets.iter().any(|(_, name)| same_wide(name, exe)) {
            match Handle::new(unsafe { OpenProcess(0x1000 | 1 | 0x100000, 0, entry.pid) }) {
                Ok(process) => {
                    let mut len = path.len() as u32;
                    if let Err(error) = check(unsafe {
                        QueryFullProcessImageNameW(process.raw(), 0, path.as_mut_ptr(), &mut len)
                    }) {
                        if !process.wait(0)? {
                            return Err(error);
                        }
                    } else if targets
                        .iter()
                        .any(|(target, _)| same_wide(target, &path[..=len as usize]))
                    {
                        terminate(&process)?;
                    }
                }
                Err(error) if error.raw_os_error() == Some(87) => {}
                Err(error) => return Err(error),
            }
        }
        found = unsafe { Process32NextW(snapshot.raw(), &mut entry) };
    }
    match error_code() {
        18 => Ok(()),
        error => code(error as i32),
    }
}
