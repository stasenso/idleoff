use std::{ffi::c_void, io};

pub(crate) type Raw = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn CloseHandle(handle: Raw) -> i32;
    fn LocalFree(memory: Raw) -> Raw;
    fn WaitForSingleObject(handle: Raw, millis: u32) -> u32;
    fn GetLastError() -> u32;
    fn GetTickCount64() -> u64;
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub(crate) fn error_code() -> u32 {
    unsafe { GetLastError() }
}

pub(crate) fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(crate) fn code(result: i32) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result))
    }
}

pub(crate) fn ticks() -> u64 {
    unsafe { GetTickCount64() }
}

pub(crate) struct Local(pub Raw);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

pub(crate) struct Handle(Raw);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    pub fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() || raw as isize == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }

    pub fn raw(&self) -> Raw {
        self.0
    }

    pub fn wait(&self, millis: u32) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.raw(), millis) } {
            0 => Ok(true),
            258 => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.raw()) };
    }
}

#[repr(C)]
pub(crate) struct Attributes {
    pub size: u32,
    pub descriptor: Raw,
    pub inherit: i32,
}
