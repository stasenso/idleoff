use crate::{security, types::*};
use std::{io, mem, ptr};

#[repr(C)]
struct LastInput {
    size: u32,
    tick: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
    fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> Raw;
    fn WaitForSingleObject(handle: Raw, millis: u32) -> u32;
    fn ReleaseMutex(handle: Raw) -> i32;
}

pub fn installer_busy() -> bool {
    // The installer owns this mutex throughout its execute sequence.
    let name = wide(r"Global\_MSIExecute");
    let mutex = match Handle::new(unsafe { OpenMutexW(0x0010_0001, 0, name.as_ptr()) }) {
        Ok(mutex) => mutex,
        Err(error) => return error.raw_os_error() != Some(2),
    };
    match unsafe { WaitForSingleObject(mutex.raw(), 0) } {
        0 | 0x80 => unsafe { ReleaseMutex(mutex.raw()) == 0 },
        _ => true,
    }
}

#[link(name = "user32")]
extern "system" {
    fn GetLastInputInfo(info: *mut LastInput) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn InitiateSystemShutdownExW(
        machine: *mut u16,
        message: *mut u16,
        timeout: u32,
        force: i32,
        reboot: i32,
        reason: u32,
    ) -> i32;
    fn AbortSystemShutdownW(machine: *mut u16) -> i32;
}

pub fn tick_count() -> u64 {
    ticks()
}

pub fn awake_millis() -> io::Result<u64> {
    let mut value = 0;
    check(unsafe { QueryUnbiasedInterruptTime(&mut value) })?;
    Ok(value / 10_000)
}

pub fn last_input() -> io::Result<(u64, u32)> {
    let mut info = LastInput {
        size: mem::size_of::<LastInput>() as u32,
        tick: 0,
    };
    check(unsafe { GetLastInputInfo(&mut info) })?;
    Ok((ticks(), info.tick))
}

pub fn enable_shutdown() -> io::Result<()> {
    security::enable_shutdown_privilege()
}

pub fn initiate_shutdown(delayed_seconds: u32, force: bool) -> io::Result<()> {
    let mut reason = wide("IdleOff — automatic shutdown due to inactivity.");
    check(unsafe {
        InitiateSystemShutdownExW(
            ptr::null_mut(),
            reason.as_mut_ptr(),
            delayed_seconds,
            force.into(),
            0,
            0x8004_0000,
        )
    })
}

pub fn abort_shutdown() -> io::Result<()> {
    check(unsafe { AbortSystemShutdownW(ptr::null_mut()) })
}
