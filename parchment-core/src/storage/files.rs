//! File identity, independent of the pathname and last edit time. A replaced
//! workspace must not inherit another workspace's grants or cached metadata.
use std::{fs, io, path::Path};

pub fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    Ok(info(path)?.0)
}

pub fn single_file_identity(path: &Path) -> io::Result<(u64, u64)> {
    let (identity, links) = info(path)?;
    if links != 1 {
        return Err(io::Error::other(
            "Use the original file without hard links.",
        ));
    }
    Ok(identity)
}

#[cfg(unix)]
fn info(path: &Path) -> io::Result<((u64, u64), u64)> {
    use std::os::unix::fs::MetadataExt;
    let file = fs::metadata(path)?;
    if !file.is_file() {
        return Err(io::Error::other("Choose a workspace file."));
    }
    Ok(((file.dev(), file.ino()), file.nlink()))
}

#[cfg(windows)]
fn info(path: &Path) -> io::Result<((u64, u64), u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)?;
    handle_info(file.as_raw_handle())
}

#[cfg(windows)]
pub(super) fn handle_info(
    handle: std::os::windows::io::RawHandle,
) -> io::Result<((u64, u64), u64)> {
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the caller keeps the file open for the duration of this call.
    if unsafe { GetFileInformationByHandle(handle, &mut data) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let id = (u64::from(data.nFileIndexHigh) << 32) | u64::from(data.nFileIndexLow);
    Ok((
        (u64::from(data.dwVolumeSerialNumber), id),
        u64::from(data.nNumberOfLinks),
    ))
}

#[cfg(windows)]
pub(super) fn wide(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::other("Invalid workspace path."));
    }
    value.push(0);
    Ok(value)
}

/// Apply before writing anything to a newly created directory. The owner
/// and Local System have access, inherited by child files and directories.
#[cfg(windows)]
pub fn restrict_directory(path: &Path) -> io::Result<()> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SetFileSecurityW,
        },
    };
    let path = wide(path)?;
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: both input strings include terminators. Windows allocates the
    // self-relative descriptor, which is released after setting the ACL.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows_sys::w!("D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)"),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let ok = SetFileSecurityW(
            path.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        );
        let result = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        LocalFree(descriptor);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_follows_renames_but_rejects_replacements_and_hard_links() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("工作.sqlite3");
        let moved = dir.path().join("other.sqlite3");
        fs::write(&path, b"one")?;
        let id = single_file_identity(&path)?;
        fs::rename(&path, &moved)?;
        assert_eq!(file_identity(&moved)?, id);
        fs::hard_link(&moved, &path)?;
        assert!(single_file_identity(&moved).is_err());
        fs::remove_file(&path)?;
        fs::write(&path, b"one")?;
        assert_ne!(file_identity(&path)?, id);
        Ok(())
    }
}
