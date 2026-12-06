use crate::types::*;
use std::{
    ffi::OsString,
    io, mem,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
    ptr,
};

#[repr(C)]
struct ExecuteInfo {
    size: u32,
    mask: u32,
    window: Raw,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: Raw,
    id_list: Raw,
    class: *const u16,
    class_key: Raw,
    hot_key: u32,
    icon_or_monitor: Raw,
    process: Raw,
}

#[link(name = "msi")]
extern "system" {
    fn MsiOpenDatabaseW(path: *const u16, persistence: *const u16, result: *mut u32) -> u32;
    fn MsiDatabaseOpenViewW(database: u32, query: *const u16, result: *mut u32) -> u32;
    fn MsiViewExecute(view: u32, record: u32) -> u32;
    fn MsiViewFetch(view: u32, result: *mut u32) -> u32;
    fn MsiRecordGetStringW(record: u32, field: u32, text: *mut u16, len: *mut u32) -> u32;
    fn MsiCloseHandle(handle: u32) -> u32;
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteExW(info: *mut ExecuteInfo) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: Raw, flags: u32) -> i32;
    fn CoUninitialize();
}

struct MsiHandle(u32);
impl MsiHandle {
    fn open(create: impl FnOnce(*mut u32) -> u32) -> io::Result<Self> {
        let mut handle = 0;
        code(create(&mut handle) as i32)?;
        Ok(Self(handle))
    }
}

impl Drop for MsiHandle {
    fn drop(&mut self) {
        unsafe { MsiCloseHandle(self.0) };
    }
}

impl MsiHandle {
    fn property(&self, name: &str) -> io::Result<String> {
        let sql = wide(&format!(
            "SELECT `Value` FROM `Property` WHERE `Property` = '{name}'"
        ));
        let view =
            Self::open(|result| unsafe { MsiDatabaseOpenViewW(self.0, sql.as_ptr(), result) })?;
        code(unsafe { MsiViewExecute(view.0, 0) } as i32)?;
        let record = Self::open(|result| unsafe { MsiViewFetch(view.0, result) })?;
        let mut text = [0; 64];
        let mut len = text.len() as u32;
        code(unsafe { MsiRecordGetStringW(record.0, 1, text.as_mut_ptr(), &mut len) } as i32)?;
        Ok(String::from_utf16_lossy(&text[..len as usize]))
    }
}

pub fn verify_package(
    path: &Path,
    product: &str,
    version: &str,
    upgrade_code: &str,
) -> io::Result<()> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let database =
        MsiHandle::open(|result| unsafe { MsiOpenDatabaseW(path.as_ptr(), ptr::null(), result) })?;
    if database.property("ProductName")? != product
        || database.property("ProductVersion")? != version
        || !database
            .property("UpgradeCode")?
            .eq_ignore_ascii_case(upgrade_code)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MSI package does not match the release",
        ));
    }
    Ok(())
}

pub(crate) fn install(window: Raw, path: &Path) -> io::Result<()> {
    let mut system = [0; 260];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= system.len() {
        return Err(io::Error::other(
            "Windows system directory path is too long",
        ));
    }
    let exe = Path::new(&OsString::from_wide(&system[..len])).join("msiexec.exe");
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut args = OsString::from("/i \"");
    args.push(path.as_os_str());
    args.push("\" /norestart");
    let args: Vec<u16> = args.encode_wide().chain([0]).collect();
    let verb = wide("runas");
    let apartment = unsafe { CoInitializeEx(ptr::null_mut(), 0x6) };
    if apartment < 0 {
        return Err(io::Error::other(format!(
            "COM initialization failed: {apartment:#x}"
        )));
    }
    let mut info: ExecuteInfo = unsafe { mem::zeroed() };
    info.size = mem::size_of::<ExecuteInfo>() as u32;
    info.mask = 0x100 | 0x400;
    info.window = window;
    info.verb = verb.as_ptr();
    info.file = exe.as_ptr();
    info.parameters = args.as_ptr();
    info.show = 1;
    let result = check(unsafe { ShellExecuteExW(&mut info) });
    unsafe { CoUninitialize() };
    result
}
