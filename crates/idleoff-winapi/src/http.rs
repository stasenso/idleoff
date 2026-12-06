use crate::types::*;
use std::{
    io, mem, ptr,
    time::{Duration, Instant},
};

const AUTOMATIC_PROXY: u32 = 4;
const SECURE: u32 = 0x0080_0000;
const STATUS_CODE_NUMBER: u32 = 19 | 0x2000_0000;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access: u32,
        proxy: *const u16,
        bypass: *const u16,
        flags: u32,
    ) -> Raw;
    fn WinHttpSetTimeouts(handle: Raw, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
    fn WinHttpConnect(session: Raw, server: *const u16, port: u16, reserved: u32) -> Raw;
    fn WinHttpOpenRequest(
        connection: Raw,
        verb: *const u16,
        path: *const u16,
        version: *const u16,
        referer: *const u16,
        accept_types: *const *const u16,
        flags: u32,
    ) -> Raw;
    fn WinHttpSendRequest(
        request: Raw,
        headers: *const u16,
        headers_len: u32,
        body: Raw,
        body_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: Raw, reserved: Raw) -> i32;
    fn WinHttpQueryHeaders(
        request: Raw,
        level: u32,
        name: *const u16,
        buffer: Raw,
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpReadData(request: Raw, buffer: Raw, count: u32, read: *mut u32) -> i32;
    fn WinHttpCloseHandle(handle: Raw) -> i32;
}

struct Internet(Raw);
impl Internet {
    fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Fetches a bounded response over HTTPS, using WinHTTP's default TLS and redirect checks.
pub fn get(host: &str, path: &str, agent: &str, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let session = Internet::new(unsafe {
        WinHttpOpen(
            wide(agent).as_ptr(),
            AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        )
    })?;
    check(unsafe { WinHttpSetTimeouts(session.0, 5_000, 8_000, 8_000, 15_000) })?;
    let connection =
        Internet::new(unsafe { WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0) })?;
    let request = Internet::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            ptr::null(),
            wide(path).as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            SECURE,
        )
    })?;
    let started = Instant::now();
    check(unsafe { WinHttpSendRequest(request.0, ptr::null(), 0, ptr::null_mut(), 0, 0, 0) })?;
    check(unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) })?;
    let mut status = 0u32;
    let mut status_size = mem::size_of_val(&status) as u32;
    check(unsafe {
        WinHttpQueryHeaders(
            request.0,
            STATUS_CODE_NUMBER,
            ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut status_size,
            ptr::null_mut(),
        )
    })?;
    match status {
        200 => {}
        404 => return Ok(None),
        _ => return Err(io::Error::other(format!("HTTP {status}"))),
    }

    let mut body = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        if started.elapsed() > Duration::from_secs(120) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTPS download timed out",
            ));
        }
        let mut read = 0;
        check(unsafe {
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        })?;
        if read == 0 {
            return Ok(Some(body));
        }
        if body.len() + read as usize > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTPS response is too large",
            ));
        }
        body.extend_from_slice(&buffer[..read as usize]);
    }
}
