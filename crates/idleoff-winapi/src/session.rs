use crate::types::*;
use std::{io, ptr};

#[repr(C)]
struct SessionInfo {
    id: u32,
    station: *mut u16,
    state: u32,
}

#[link(name = "wtsapi32")]
extern "system" {
    fn WTSEnumerateSessionsW(
        server: Raw,
        reserved: u32,
        version: u32,
        sessions: *mut *mut SessionInfo,
        count: *mut u32,
    ) -> i32;
    fn WTSQuerySessionInformationW(
        server: Raw,
        session: u32,
        class: u32,
        data: *mut Raw,
        bytes: *mut u32,
    ) -> i32;
    fn WTSQueryUserToken(session: u32, token: *mut Raw) -> i32;
    fn WTSFreeMemory(data: Raw);
}

struct Memory(Raw);
impl Drop for Memory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WTSFreeMemory(self.0) };
        }
    }
}

#[derive(Clone, Copy)]
pub struct Session {
    pub id: u32,
    pub connected: bool,
}

pub fn users() -> io::Result<Vec<Session>> {
    let mut raw = ptr::null_mut();
    let mut count = 0;
    check(unsafe { WTSEnumerateSessionsW(ptr::null_mut(), 0, 1, &mut raw, &mut count) })?;
    let _sessions = Memory(raw.cast());
    let mut result = Vec::new();
    for i in 0..count as usize {
        let session = unsafe { &*raw.add(i) };
        // Listener, reset and down sessions cannot host an interactive logon.
        if session.id == 0 || session.state > 5 {
            continue;
        }
        let mut user = ptr::null_mut();
        let mut bytes = 0;
        check(unsafe {
            WTSQuerySessionInformationW(ptr::null_mut(), session.id, 5, &mut user, &mut bytes)
        })?;
        let user = Memory(user);
        if bytes >= 2 && !user.0.is_null() && unsafe { *user.0.cast::<u16>() } != 0 {
            result.push(Session {
                id: session.id,
                connected: session.state == 0,
            });
        }
    }
    Ok(result)
}

pub(crate) fn user_token(session: u32) -> io::Result<Handle> {
    let mut raw = ptr::null_mut();
    check(unsafe { WTSQueryUserToken(session, &mut raw) })?;
    let token = Handle::new(raw)?;
    Ok(token)
}
