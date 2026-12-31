//! The SQLite Win32 VFS opens files without FILE_SHARE_DELETE, so both
//! connections must be closed before publishing the validated export.
use super::*;
use std::{io, ptr};
use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

fn replace(target: &Path, new: &Path, backup: &Path) -> io::Result<()> {
    let target = files::wide(target)?;
    let new = files::wide(new)?;
    let backup = files::wide(backup)?;
    // SAFETY: all three paths remain live and NUL-terminated during the call.
    // Keep the original's permissions and request a rollback file on disk.
    let ok = unsafe {
        ReplaceFileW(
            target.as_ptr(),
            new.as_ptr(),
            backup.as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Store {
    pub(super) fn check_original(&self) -> Result<()> {
        ensure!(
            fs::symlink_metadata(&self.path)?.is_file(),
            "Open the original workspace file."
        );
        let mut handle: std::os::windows::io::RawHandle = ptr::null_mut();
        // SAFETY: this VFS returns a borrowed HANDLE. The caller holds the
        // connection until after handle_info finishes. Do not close it here.
        let rc = unsafe {
            ffi::sqlite3_file_control(
                self.connection.handle(),
                c"main".as_ptr(),
                ffi::SQLITE_FCNTL_WIN32_GET_HANDLE,
                (&raw mut handle).cast(),
            )
        };
        ensure!(
            rc == ffi::SQLITE_OK && !handle.is_null(),
            "Reopen the workspace and try again."
        );
        let (identity, links) = files::handle_info(handle)?;
        ensure!(
            links == 1,
            "Remove any hard links before changing protection."
        );
        ensure!(
            identity == file_identity(&self.path)?,
            "Workspace file changed. Reopen it and try again."
        );
        Ok(())
    }

    pub(super) fn replace_windows(
        &mut self,
        source: Connection,
        directory: tempfile::TempDir,
        converted: &Path,
        next: Option<Credentials>,
    ) -> Result<Self> {
        let original = directory.path().join("original.sqlite3");
        let id = single_file_identity(&self.path)?;
        // Keep the exclusive SQL lock until the last possible moment.
        let placeholder = Connection::open_in_memory()?;
        drop(std::mem::replace(&mut self.connection, placeholder));
        drop(source);
        let attempt = (|| -> Result<Self> {
            ensure!(
                single_file_identity(&self.path)? == id,
                "The workspace was replaced."
            );
            check_sidecars(&self.path)?;
            replace(&self.path, converted, &original)
                .context("Could not replace the workspace. Close other instances and try again.")?;
            // Detect even a short writer between releasing SQLite's handle
            // and replacing the path. A mismatch restores that newer file.
            ensure!(
                file_identity(&original)? == id,
                "The workspace was replaced."
            );
            {
                let prior = connect(
                    &original,
                    OpenFlags::SQLITE_OPEN_READ_ONLY,
                    self.credentials.as_ref(),
                )?;
                let revision: i64 = prior.query_row(
                    "SELECT revision FROM workspace WHERE singleton=1",
                    [],
                    |row| row.get(0),
                )?;
                ensure!(
                    revision == self.revision,
                    "Workspace changed during conversion"
                );
            }
            let (new, _, _) = Self::open_workspace(&self.path, next, false)?;
            ensure!(
                new.revision == self.revision,
                "Workspace changed during conversion"
            );
            fs::remove_file(&original)?;
            Ok(new)
        })();
        if attempt.is_err() {
            // ReplaceFileW can fail after moving the original aside. Never
            // clean up the only good copy if rollback itself fails.
            let restore = || -> io::Result<()> {
                if !original.try_exists()? {
                    return Ok(());
                }
                if !self.path.try_exists()? {
                    return fs::rename(&original, &self.path);
                }
                replace(
                    &self.path,
                    &original,
                    &directory.path().join("failed.sqlite3"),
                )
            };
            if let Err(error) = restore() {
                let _ = directory.keep();
                anyhow::bail!(
                    "Could not restore the original workspace at {}: {error}",
                    original.display()
                );
            }
            ensure!(
                file_identity(&self.path)? == id,
                "Workspace changed. Reopen it."
            );
            let (recovered, _, _) =
                Self::open_workspace(&self.path, self.credentials.clone(), false)?;
            // Keep our revision so a newer writer still blocks a stale edit.
            self.connection = recovered.connection;
        }
        attempt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    #[test]
    fn failed_windows_replacement_recovers_the_live_connection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("busy.sqlite3");
        let (mut store, mut saved, _) = Store::open(&path)?;
        let id = single_file_identity(&path)?;
        let blocker = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)?;
        assert!(store.protect(Some((Key::new([11; 32]), [12; 16]))).is_err());
        drop(blocker);
        assert_eq!(single_file_identity(&path)?, id);
        assert!(store.credentials().is_none());
        let before = saved.clone();
        let page = saved.add_page("After a failed conversion", None);
        store.save(&before, &saved, Some(page))?;
        drop(store);
        assert_eq!(Store::open_existing(&path)?.1, saved);
        Ok(())
    }
}
