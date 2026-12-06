use crate::types::*;
use std::{io, mem, ptr};

const HKLM: Raw = 0x80000002u32 as i32 as isize as Raw;
const HKCU: Raw = 0x80000001u32 as i32 as isize as Raw;
const WOW64_64: u32 = 0x0100;

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(
        key: Raw,
        path: *const u16,
        reserved: u32,
        class: *mut u16,
        options: u32,
        access: u32,
        attributes: *const Attributes,
        result: *mut Raw,
        disposition: *mut u32,
    ) -> i32;
    fn RegOpenKeyExW(
        key: Raw,
        path: *const u16,
        options: u32,
        access: u32,
        result: *mut Raw,
    ) -> i32;
    fn RegSetValueExW(
        key: Raw,
        name: *const u16,
        reserved: u32,
        kind: u32,
        value: *const u8,
        size: u32,
    ) -> i32;
    fn RegQueryValueExW(
        key: Raw,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        value: *mut u8,
        size: *mut u32,
    ) -> i32;
    fn RegDeleteTreeW(key: Raw, path: *const u16) -> i32;
    fn RegCloseKey(key: Raw) -> i32;
}

pub struct Key(Raw);
impl Key {
    pub fn open(path: &str) -> io::Result<Self> {
        Self::open_under(HKLM, path)
    }

    pub fn open_user(path: &str) -> io::Result<Self> {
        Self::open_under(HKCU, path)
    }

    fn open_under(root: Raw, path: &str) -> io::Result<Self> {
        let mut key = ptr::null_mut();
        code(unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, WOW64_64 | 1, &mut key) })?;
        Ok(Self(key))
    }

    pub fn create(path: &str, volatile: bool) -> io::Result<Self> {
        Self::create_under(HKLM, path, volatile)
    }

    pub fn create_user(path: &str) -> io::Result<Self> {
        Self::create_under(HKCU, path, false)
    }

    fn create_under(root: Raw, path: &str, volatile: bool) -> io::Result<Self> {
        let mut key = ptr::null_mut();
        code(unsafe {
            RegCreateKeyExW(
                root,
                wide(path).as_ptr(),
                0,
                ptr::null_mut(),
                volatile.into(),
                WOW64_64 | 3,
                ptr::null(),
                &mut key,
                ptr::null_mut(),
            )
        })?;
        Ok(Self(key))
    }

    pub fn remove(path: &str) -> io::Result<()> {
        match unsafe { RegDeleteTreeW(HKLM, wide(path).as_ptr()) } {
            0 | 2 | 3 => Ok(()),
            error => code(error),
        }
    }

    pub fn binary<const N: usize>(&self, name: &str) -> io::Result<Option<[u8; N]>> {
        let mut value = [0; N];
        match self.read_binary(name, &mut value)? {
            Some(size) if size == N => Ok(Some(value)),
            Some(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid registry value size",
            )),
            None => Ok(None),
        }
    }

    pub fn read_binary(&self, name: &str, value: &mut [u8]) -> io::Result<Option<usize>> {
        let mut size = u32::try_from(value.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "registry buffer is too large")
        })?;
        let mut kind = 0;
        match unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                ptr::null_mut(),
                &mut kind,
                value.as_mut_ptr(),
                &mut size,
            )
        } {
            0 if kind == 3 && size as usize <= value.len() => Ok(Some(size as usize)),
            0 | 234 => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid registry value",
            )),
            2 => Ok(None),
            error => Err(io::Error::from_raw_os_error(error)),
        }
    }

    pub fn set_binary(&self, name: &str, value: &[u8]) -> io::Result<()> {
        self.set(name, 3, value.as_ptr(), value.len())
    }

    pub fn set_string(&self, name: &str, value: &str) -> io::Result<()> {
        let value = wide(value);
        self.set(
            name,
            1,
            value.as_ptr().cast(),
            mem::size_of_val(value.as_slice()),
        )
    }

    pub fn set_dword(&self, name: &str, value: u32) -> io::Result<()> {
        self.set(name, 4, value.to_le_bytes().as_ptr(), 4)
    }

    fn set(&self, name: &str, kind: u32, value: *const u8, bytes: usize) -> io::Result<()> {
        code(unsafe { RegSetValueExW(self.0, wide(name).as_ptr(), 0, kind, value, bytes as u32) })
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}
