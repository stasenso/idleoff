use std::{
    ffi::{c_void, OsString},
    fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};

type Raw = *mut c_void;
const REPARSE_POINT: u32 = 0x400;
const INHERIT_ONLY: u8 = 0x08;
const INHERIT_CHILDREN: u8 = 0x03;
const ACL_SIZE_INFORMATION: u32 = 2;
const FILE_OBJECT: u32 = 1;
const OWNER_AND_DACL: u32 = 5;
// DELETE, WRITE_DAC, WRITE_OWNER, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES,
// GENERIC_WRITE, and GENERIC_ALL.
const CONTROL_PATH: u32 = 0x500d_0140;
const WRITE_CONTENTS: u32 = 0x16; // FILE_WRITE_DATA, FILE_APPEND_DATA, FILE_WRITE_EA.
const INSTALL_FILES: [&str; 4] = [
    "idleoff-service.exe",
    "idleoff-agent.exe",
    "idleoff-tray.exe",
    "LICENSE.txt",
];

#[repr(C)]
struct AclInfo {
    count: u32,
    used: u32,
    free: u32,
}

#[repr(C)]
struct AceHeader {
    kind: u8,
    flags: u8,
    size: u16,
    mask: u32,
}

#[link(name = "advapi32")]
extern "system" {
    fn GetNamedSecurityInfoW(
        path: *const u16,
        object_type: u32,
        info: u32,
        owner: *mut Raw,
        group: *mut Raw,
        dacl: *mut Raw,
        sacl: *mut Raw,
        descriptor: *mut Raw,
    ) -> u32;
    fn GetAclInformation(acl: Raw, info: *mut AclInfo, len: u32, class: u32) -> i32;
    fn GetAce(acl: Raw, index: u32, ace: *mut Raw) -> i32;
    fn IsWellKnownSid(sid: Raw, kind: u32) -> i32;
    fn EqualSid(a: Raw, b: Raw) -> i32;
    fn ConvertStringSidToSidW(text: *const u16, sid: *mut Raw) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(memory: Raw) -> Raw;
    fn GetDriveTypeW(path: *const u16) -> u32;
}

#[link(name = "msi")]
extern "system" {
    fn MsiGetPropertyW(install: u32, name: *const u16, value: *mut u16, len: *mut u32) -> u32;
    fn MsiCreateRecord(fields: u32) -> u32;
    fn MsiRecordSetStringW(record: u32, field: u32, value: *const u16) -> u32;
    fn MsiProcessMessage(install: u32, kind: u32, record: u32) -> i32;
    fn MsiCloseHandle(handle: u32) -> u32;
}

struct Local(Raw);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn wide(value: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn trusted(sid: Raw, trusted_installer: Raw) -> bool {
    !sid.is_null()
        && unsafe {
            IsWellKnownSid(sid, 22) != 0 // LocalSystem
            || IsWellKnownSid(sid, 26) != 0 // Builtin Administrators
            || EqualSid(sid, trusted_installer) != 0
        }
}

fn check_acl(path: &Path, parent: bool, writable: u32, trusted_installer: Raw) -> io::Result<()> {
    let (mut owner, mut acl, mut descriptor) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    let status = unsafe {
        GetNamedSecurityInfoW(
            wide(path).as_ptr(),
            FILE_OBJECT,
            OWNER_AND_DACL,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    let _descriptor = Local(descriptor);
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    if acl.is_null() || !trusted(owner, trusted_installer) {
        return Err(io::Error::other(
            "a directory or file has an untrusted owner or no ACL",
        ));
    }
    let mut info = AclInfo {
        count: 0,
        used: 0,
        free: 0,
    };
    if unsafe {
        GetAclInformation(
            acl,
            &mut info,
            std::mem::size_of::<AclInfo>() as u32,
            ACL_SIZE_INFORMATION,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    for index in 0..info.count {
        let mut raw = ptr::null_mut();
        if unsafe { GetAce(acl, index, &mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ace = unsafe { &*raw.cast::<AceHeader>() };
        let inherits_to_target = parent && ace.flags & INHERIT_CHILDREN != 0;
        let applies_here = ace.flags & INHERIT_ONLY == 0;
        if !applies_here && !inherits_to_target {
            continue;
        }
        match ace.kind {
            1 | 6 | 10 | 12 => continue, // Deny ACEs do not grant write access.
            0 if ace.mask & (writable | CONTROL_PATH) == 0 => continue,
            0 => {
                let sid = unsafe { raw.cast::<AceHeader>().add(1).cast() };
                if trusted(sid, trusted_installer)
                    || (!applies_here && unsafe { IsWellKnownSid(sid, 3) != 0 })
                {
                    continue; // CREATOR OWNER is replaced with the trusted owner at creation.
                }
            }
            _ => {}
        }
        return Err(io::Error::other(
            "a directory or file grants write access to untrusted users",
        ));
    }
    Ok(())
}

fn check_directory(path: &Path) -> io::Result<()> {
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || path.parent().is_none()
        || parts.any(|part| match part {
            Component::Normal(name) => {
                let name: Vec<_> = name.encode_wide().collect();
                name.last().is_some_and(|&last| last == 32 || last == 46)
                    || name.iter().any(|&unit| {
                        unit < 32
                            || u8::try_from(unit).is_ok_and(|byte| b"<>:\"|?*".contains(&byte))
                    })
            }
            _ => true,
        })
    {
        return Err(io::Error::other(
            "the path must be an absolute directory on a local drive",
        ));
    }
    let trusted_installer = wide("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464");
    let mut sid = Local(ptr::null_mut());
    if unsafe { ConvertStringSidToSidW(trusted_installer.as_ptr(), &mut sid.0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let directories: Vec<_> = path.ancestors().collect();
    let root = directories.last().expect("absolute drive path");
    if unsafe { GetDriveTypeW(wide(root).as_ptr()) } != 3 {
        return Err(io::Error::other("the drive must be a local fixed drive"));
    }
    for (index, directory) in directories.iter().enumerate().skip(1).rev() {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
            return Err(io::Error::other(
                "the path contains a junction, symbolic link or non-directory",
            ));
        }
        // The existing parent must also protect the new directory and its inherited ACL.
        let parent = index == 1;
        check_acl(
            directory,
            parent,
            if parent { WRITE_CONTENTS } else { 0 },
            sid.0,
        )?;
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 => {
            return Err(io::Error::other(
                "the installation directory is not an ordinary directory",
            ));
        }
        Ok(_) => {}
    }
    check_acl(path, false, WRITE_CONTENTS, sid.0)?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let metadata = entry.metadata()?;
        if !INSTALL_FILES
            .iter()
            .any(|file| name.eq_ignore_ascii_case(file))
            || !metadata.is_file()
            || metadata.file_attributes() & REPARSE_POINT != 0
        {
            return Err(io::Error::other(
                "the directory contains files outside the IdleOff package",
            ));
        }
        check_acl(&entry.path(), false, WRITE_CONTENTS, sid.0)?;
    }
    Ok(())
}

fn target_path(install: u32) -> io::Result<PathBuf> {
    let name = wide("CustomActionData");
    let mut len = 0;
    let mut empty = 0;
    if unsafe { MsiGetPropertyW(install, name.as_ptr(), &mut empty, &mut len) } != 234
        || len > 32_767
    {
        return Err(io::Error::other("missing installation path"));
    }
    let mut value = vec![0; len as usize + 1];
    len += 1;
    let result = unsafe { MsiGetPropertyW(install, name.as_ptr(), value.as_mut_ptr(), &mut len) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(PathBuf::from(OsString::from_wide(&value[..len as usize])))
}

fn report_error(install: u32, error: &io::Error) {
    let text = wide(format!(
        "IdleOff cannot use this installation folder. Choose a new or empty folder under a protected local directory, for example Program Files. {error}."
    ));
    unsafe {
        let record = MsiCreateRecord(1);
        if record != 0 {
            MsiRecordSetStringW(record, 0, wide("[1]").as_ptr());
            MsiRecordSetStringW(record, 1, text.as_ptr());
            MsiProcessMessage(install, 0x0100_0000, record);
            MsiCloseHandle(record);
        }
    }
}

#[no_mangle]
pub extern "system" fn ValidateInstallDirectory(install: u32) -> u32 {
    match target_path(install).and_then(|path| check_directory(&path)) {
        Ok(()) => 0,
        Err(error) => {
            report_error(install, &error);
            1603
        }
    }
}
