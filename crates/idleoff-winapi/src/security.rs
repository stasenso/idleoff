use crate::types::*;
use std::{io, ptr};

#[repr(C)]
struct Luid {
    low: u32,
    high: i32,
}

#[repr(C)]
struct Privileges {
    count: u32,
    luid: Luid,
    attributes: u32,
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: Raw, access: u32, token: *mut Raw) -> i32;
    fn OpenThreadToken(thread: Raw, access: u32, open_as_self: i32, token: *mut Raw) -> i32;
    fn LookupPrivilegeValueW(system: *const u16, name: *const u16, luid: *mut Luid) -> i32;
    fn AdjustTokenPrivileges(
        token: Raw,
        disable_all: i32,
        state: *const Privileges,
        size: u32,
        old: *mut Privileges,
        returned: *mut u32,
    ) -> i32;
    fn GetTokenInformation(token: Raw, class: u32, data: Raw, size: u32, returned: *mut u32)
        -> i32;
    fn CheckTokenMembership(token: Raw, sid: Raw, member: *mut i32) -> i32;
    fn ConvertStringSidToSidW(text: *const u16, sid: *mut Raw) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        text: *const u16,
        revision: u32,
        desc: *mut Raw,
        size: *mut u32,
    ) -> i32;
    fn ImpersonateNamedPipeClient(pipe: Raw) -> i32;
    fn RevertToSelf() -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> Raw;
    fn GetCurrentThread() -> Raw;
    fn GetCurrentProcessId() -> u32;
    fn SetLastError(error: u32);
}

pub(crate) fn descriptor(sddl: &str) -> io::Result<Local> {
    let mut raw = ptr::null_mut();
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl).as_ptr(),
            1,
            &mut raw,
            ptr::null_mut(),
        )
    })?;
    Ok(Local(raw))
}

fn is_member(token: Raw, sid: &str) -> io::Result<bool> {
    let mut raw = ptr::null_mut();
    check(unsafe { ConvertStringSidToSidW(wide(sid).as_ptr(), &mut raw) })?;
    let sid = Local(raw);
    let mut member = 0;
    check(unsafe { CheckTokenMembership(token, sid.0, &mut member) })?;
    Ok(member != 0)
}

pub fn require_admin() -> io::Result<()> {
    if is_member(ptr::null_mut(), "S-1-5-32-544")? {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "administrator elevation is required",
        ))
    }
}

pub fn current_pid() -> u32 {
    unsafe { GetCurrentProcessId() }
}

pub(crate) fn enable_shutdown_privilege() -> io::Result<()> {
    let mut raw = ptr::null_mut();
    check(unsafe { OpenProcessToken(GetCurrentProcess(), 0x20 | 0x08, &mut raw) })?;
    let token = Handle::new(raw)?;
    let mut state = Privileges {
        count: 1,
        luid: Luid { low: 0, high: 0 },
        attributes: 2,
    };
    check(unsafe {
        LookupPrivilegeValueW(
            ptr::null(),
            wide("SeShutdownPrivilege").as_ptr(),
            &mut state.luid,
        )
    })?;
    unsafe { SetLastError(0) };
    check(unsafe {
        AdjustTokenPrivileges(token.raw(), 0, &state, 0, ptr::null_mut(), ptr::null_mut())
    })?;
    code(error_code() as i32)
}

fn token_session(token: &Handle) -> io::Result<u32> {
    let mut session = 0u32;
    let mut returned = 0;
    check(unsafe {
        GetTokenInformation(
            token.raw(),
            12,
            (&mut session as *mut u32).cast(),
            4,
            &mut returned,
        )
    })?;
    Ok(session)
}

pub(crate) fn interactive_client(pipe: Raw) -> io::Result<(u32, bool)> {
    let mut raw = ptr::null_mut();
    check(unsafe { ImpersonateNamedPipeClient(pipe) })?;
    let result = check(unsafe { OpenThreadToken(GetCurrentThread(), 0x08, 1, &mut raw) });
    // Continuing as the client after a failed revert would change the service's security context.
    if unsafe { RevertToSelf() } == 0 {
        std::process::abort();
    }
    result?;
    let token = Handle::new(raw)?;
    let session = token_session(&token)?;
    let interactive = is_member(token.raw(), "S-1-5-4")? || is_member(token.raw(), "S-1-5-14")?;
    Ok((session, interactive))
}
