use crate::types::*;
use std::{io, ptr};

#[link(name = "advapi32")]
extern "system" {
    fn RegisterEventSourceW(server: *const u16, source: *const u16) -> Raw;
    fn DeregisterEventSource(handle: Raw) -> i32;
    fn ReportEventW(
        handle: Raw,
        kind: u16,
        category: u16,
        event: u32,
        sid: Raw,
        strings: u16,
        size: u32,
        text: *const *const u16,
        data: Raw,
    ) -> i32;
}

pub const SOURCE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\EventLog\Application\IdleOff";

pub struct Log(Raw);
impl Log {
    pub fn open(source: &str) -> io::Result<Self> {
        let handle = unsafe { RegisterEventSourceW(ptr::null(), wide(source).as_ptr()) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    pub fn info(&self, text: &str) {
        self.write(4, text);
    }
    pub fn warn(&self, text: &str) {
        self.write(2, text);
    }
    pub fn error(&self, text: &str) {
        self.write(1, text);
    }

    fn write(&self, kind: u16, text: &str) {
        let text = wide(text);
        if let Err(error) = check(unsafe {
            ReportEventW(
                self.0,
                kind,
                0,
                0x1000,
                ptr::null_mut(),
                1,
                0,
                &text.as_ptr(),
                ptr::null_mut(),
            )
        }) {
            eprintln!("IdleOff: ReportEventW: {error}");
        }
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        unsafe { DeregisterEventSource(self.0) };
    }
}
