use crate::types::check;
use std::{io, mem};

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
struct DynamicTimeZone {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: SystemTime,
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: SystemTime,
    daylight_bias: i32,
    key_name: [u16; 128],
    dynamic_daylight_disabled: u8,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetDynamicTimeZoneInformation(zone: *mut DynamicTimeZone) -> u32;
    fn GetSystemTime(time: *mut SystemTime);
    fn SystemTimeToTzSpecificLocalTimeEx(
        zone: *const DynamicTimeZone,
        utc: *const SystemTime,
        local: *mut SystemTime,
    ) -> i32;
    fn SystemTimeToFileTime(time: *const SystemTime, file_time: *mut FileTime) -> i32;
    fn FileTimeToSystemTime(file_time: *const FileTime, time: *mut SystemTime) -> i32;
}

pub struct TimeZone(DynamicTimeZone);

impl TimeZone {
    pub fn current() -> io::Result<Self> {
        let mut zone: DynamicTimeZone = unsafe { mem::zeroed() };
        if unsafe { GetDynamicTimeZoneInformation(&mut zone) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(zone))
    }

    /// Projects UTC onto the captured zone's civil clock. The result encodes
    /// the local calendar fields on a linear axis for schedule comparisons.
    pub fn local_millis(&self) -> io::Result<u64> {
        let mut utc = SystemTime::default();
        unsafe { GetSystemTime(&mut utc) };
        self.project(&utc)
    }

    pub fn local_millis_after(&self, seconds: u32) -> io::Result<u64> {
        let mut utc = SystemTime::default();
        unsafe { GetSystemTime(&mut utc) };
        let ticks = (civil_millis(&utc)? + u64::from(seconds) * 1000) * 10_000;
        let future = FileTime {
            low: ticks as u32,
            high: (ticks >> 32) as u32,
        };
        check(unsafe { FileTimeToSystemTime(&future, &mut utc) })?;
        self.project(&utc)
    }

    fn project(&self, utc: &SystemTime) -> io::Result<u64> {
        let mut local = SystemTime::default();
        check(unsafe { SystemTimeToTzSpecificLocalTimeEx(&self.0, utc, &mut local) })?;
        civil_millis(&local)
    }
}

fn civil_millis(time: &SystemTime) -> io::Result<u64> {
    let mut serial = FileTime::default();
    check(unsafe { SystemTimeToFileTime(time, &mut serial) })?;
    Ok(((u64::from(serial.high) << 32) | u64::from(serial.low)) / 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "kernel32")]
    extern "system" {
        fn EnumDynamicTimeZoneInformation(index: u32, zone: *mut DynamicTimeZone) -> u32;
    }

    #[test]
    fn uses_the_captured_zone_and_its_dst_rules() -> io::Result<()> {
        let mut pacific: DynamicTimeZone = unsafe { mem::zeroed() };
        for index in 0.. {
            let result = unsafe { EnumDynamicTimeZoneInformation(index, &mut pacific) };
            if result != 0 {
                return Err(io::Error::from_raw_os_error(result as i32));
            }
            let len = pacific.key_name.iter().position(|&c| c == 0).unwrap_or(128);
            if String::from_utf16_lossy(&pacific.key_name[..len]) == "Pacific Standard Time" {
                break;
            }
        }
        let zone = TimeZone(pacific);
        for (month, local_hour) in [(1, 4), (7, 5)] {
            let utc = SystemTime {
                year: 2026,
                month,
                day: 15,
                hour: 12,
                ..SystemTime::default()
            };
            let local = SystemTime {
                hour: local_hour,
                ..utc
            };
            assert_eq!(zone.project(&utc)?, civil_millis(&local)?);
        }
        TimeZone::current()?.local_millis()?;
        Ok(())
    }
}
