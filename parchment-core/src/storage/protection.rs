//! Change protection by exporting a complete database, including tables the
//! in-memory workspace doesn't represent (versions, search indexes, etc.).
use super::*;
use crate::security::{Key, WorkspaceId};
use rusqlite::{
    ffi,
    types::{ToSqlOutput, ValueRef},
};
#[cfg(unix)]
use rustix::fs::{CWD, RenameFlags, renameat_with};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(super) fn private_directory(parent: &Path) -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?)
}

#[cfg(windows)]
pub(super) fn private_directory(parent: &Path) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir_in(parent)?;
    restrict_directory(dir.path())?;
    Ok(dir)
}

pub(super) fn connect(
    path: &Path,
    flags: OpenFlags,
    credentials: Option<&Credentials>,
) -> Result<Connection> {
    security::initialize()?;
    let db = Connection::open_with_flags(path, flags)
        .with_context(|| format!("Could not open {}", path.display()))?;
    if let Some((key, id)) = credentials {
        security::apply_key(&db, key, id)?;
    }
    db.busy_timeout(Duration::from_millis(250))?;
    Ok(db)
}

pub(super) fn verify_header(path: &Path, credentials: Option<&Credentials>) -> Result<()> {
    ensure!(
        security::encrypted_id(path)? == credentials.map(|(_, id)| *id),
        "Could not verify workspace encryption"
    );
    Ok(())
}

pub(super) fn check_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        ensure!(
            !Path::new(&name).try_exists()?,
            "A SQLite journal still exists here. Close other workspace instances or choose another path."
        );
    }
    Ok(())
}

impl Store {
    pub fn credentials(&self) -> Option<(&Key, WorkspaceId)> {
        self.credentials.as_ref().map(|(key, id)| (key, *id))
    }

    pub fn protect(&mut self, next: Option<Credentials>) -> Result<()> {
        self.check_original()?;
        self.media.disconnect();
        // SQLite checkpoints and removes the WAL itself when switching to
        // rollback mode. This requires exclusive access to the current WAL.
        let mode: String = self
            .connection
            .pragma_update_and_check(None, "journal_mode", "DELETE", |r| r.get(0))
            .context("Close other instances of this workspace before changing the password")?;
        ensure!(mode == "delete", "Could not checkpoint the workspace");

        match self.replace_database(next) {
            Ok(mut store) => {
                self.media.rekey(&store.media);
                store.media = self.media.clone();
                *self = store;
                Ok(())
            }
            Err(error) => {
                // The export connection is gone and has released its locks.
                // Only restore WAL on the actual original, never a replacement.
                if self.check_original().is_ok() {
                    self.connection.pragma_update(None, "journal_mode", "WAL")?;
                }
                Err(error)
            }
        }
    }

    #[cfg(unix)]
    fn check_original(&self) -> Result<()> {
        let info = fs::symlink_metadata(&self.path)?;
        ensure!(
            info.is_file() && info.nlink() == 1,
            "Open the original workspace file and remove any hard links before changing protection."
        );
        let mut moved: i32 = 0;
        // SAFETY: SQLite's Unix VFS writes one int for HAS_MOVED. The connection
        // and output remain valid throughout this synchronous call.
        let rc = unsafe {
            ffi::sqlite3_file_control(
                self.connection.handle(),
                c"main".as_ptr(),
                ffi::SQLITE_FCNTL_HAS_MOVED,
                (&raw mut moved).cast(),
            )
        };
        ensure!(
            rc == ffi::SQLITE_OK && moved == 0,
            "Workspace file changed. Reopen it and try again."
        );
        Ok(())
    }

    fn replace_database(&mut self, next: Option<Credentials>) -> Result<Store> {
        let parent = destination_parent(&self.path);
        let directory = private_directory(parent)?;
        let temporary = directory.path().join("workspace.sqlite3");
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(&temporary)?;

        // Use a dedicated connection so failures release the exclusive lock
        // and detach the export database without disturbing the live store.
        let mut source = connect(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE,
            self.credentials.as_ref(),
        )?;
        source.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA main.locking_mode=EXCLUSIVE;")?;
        let raw = next.as_ref().map(|(key, id)| security::raw_key(key, id));
        source.execute(
            "ATTACH DATABASE ?1 AS converted KEY ?2",
            params![
                ToSqlOutput::Borrowed(ValueRef::Text(temporary.as_os_str().as_encoded_bytes())),
                raw.as_ref().map_or("", |key| key.as_str())
            ],
        )?;
        drop(raw);
        let tx = source.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        check_identity(&tx)?;
        let revision: i64 = tx.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            revision == self.revision,
            "Another instance changed this workspace. Reopen it before changing protection."
        );
        tx.query_row("SELECT sqlcipher_export('converted')", [], |_| Ok(()))?;
        // sqlcipher_export deliberately leaves these database headers behind.
        tx.pragma_update(Some("converted"), "application_id", APPLICATION_ID)?;
        tx.pragma_update(Some("converted"), "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        source.execute_batch("DETACH DATABASE converted")?;
        // main.locking_mode=EXCLUSIVE retains the lock through the exchange.
        file.sync_all()?;
        drop(file);
        verify_header(&temporary, next.as_ref())?;
        {
            let db = connect(&temporary, OpenFlags::SQLITE_OPEN_READ_ONLY, next.as_ref())?;
            verify_snapshot(&db)?;
            ensure!(
                !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
                "Invalid references in exported workspace"
            );
        }
        check_sidecars(&temporary)?;
        self.check_original()?;
        check_sidecars(&self.path)?;

        #[cfg(windows)]
        {
            self.replace_windows(source, directory, &temporary, next)
        }
        #[cfg(unix)]
        {
            // Exchange within the same filesystem, keeping the original in a
            // private directory until the new file has been opened successfully.
            let swap = || renameat_with(CWD, &temporary, CWD, &self.path, RenameFlags::EXCHANGE);
            swap().context("Could not atomically replace the workspace")?;
            let result = (|| -> Result<Self> {
                fs::File::open(parent)?.sync_all()?;
                let (store, _, _) = Self::open_workspace(&self.path, next, false)?;
                ensure!(
                    store.revision == self.revision,
                    "Workspace changed during conversion"
                );
                fs::remove_file(&temporary)?;
                Ok(store)
            })();
            if result.is_err()
                && let Err(error) = swap()
            {
                // Never let TempDir destroy the original if the filesystem itself
                // fails while rolling back.
                let _ = directory.keep();
                anyhow::bail!(
                    "Could not restore the original workspace at {}: {error}",
                    temporary.display()
                );
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RichText;

    fn credentials(byte: u8) -> Credentials {
        (Key::new([byte; 32]), [byte + 1; 16])
    }

    #[test]
    fn encrypt_rotate_decrypt_keeps_history_attachments_search_and_session() -> Result<()> {
        let dir = tempfile::Builder::new().prefix("O'Brien 的 ").tempdir()?;
        let path = dir.path().join("notes '1'.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let id = w.add_page("PrivateTitle", None);
        let page = w.pages.get_mut(&id).unwrap();
        page.blocks[0].text = RichText::from_plain("PrivateMessage");
        let mut file = Block::of(BlockKind::File);
        file.attachment = Some(Arc::new(Attachment {
            name: "secret.txt".into(),
            bytes: (&b"PrivateAttachment"[..]).into(),
        }));
        page.blocks.push(file);
        store.save_with_session(&empty, &w, Some(id), Some("PrivateSession"))?;
        let version = store.save_version(&w.pages[&id], "PrivateVersion")?;
        let revision = store.revision;
        let first = credentials(11);
        let second = credentials(22);
        store.protect(Some(first.clone()))?;
        assert_eq!(store.revision, revision);
        assert_eq!(store.read_version(id, version)?, w.pages[&id]);
        assert_eq!(store.search("PrivateMessage")?[0].page, id);
        assert_eq!(store.search("PrivateTitle")?[0].page, id);
        #[cfg(unix)]
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        let before = w.clone();
        w.pages.get_mut(&id).unwrap().blocks[0].text = RichText::from_plain("PrivateEdit");
        store.save(&before, &w, Some(id))?;
        assert!(store.search("PrivateMessage")?.is_empty());
        assert_eq!(store.search("PrivateEdit")?[0].page, id);
        // Inspect the encrypted database and live SQLite sidecars.
        for entry in fs::read_dir(dir.path())? {
            let bytes = fs::read(entry?.path())?;
            assert!(!bytes.windows(7).any(|window| window == b"Private"));
        }
        store.protect(Some(second.clone()))?;
        drop(store);
        assert_eq!(security::encrypted_id(&path)?, Some(second.1));
        let bytes = fs::read(&path)?;
        assert!(Store::open(&path).is_err());
        assert!(Store::open_with_key(&path, Some((first.0, second.1))).is_err());
        assert_eq!(fs::read(&path)?, bytes);
        let (mut store, loaded, recent) = Store::open_with_key(&path, Some(second))?;
        assert_eq!(loaded, w);
        assert_eq!(recent, Some(id));
        store.protect(None)?;
        assert!(store.credentials().is_none());
        drop(store);
        assert_eq!(security::encrypted_id(&path)?, None);
        let (store, loaded, _) = Store::open(&path)?;
        assert_eq!(loaded, w);
        assert_eq!(store.tab_session()?.as_deref(), Some("PrivateSession"));
        assert_eq!(store.read_version(id, version)?, before.pages[&id]);
        Ok(())
    }

    #[test]
    fn backup_copy_and_restore_are_encrypted_and_keep_the_original_salt() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("data.sqlite3");
        let backup = dir.path().join("backup.sqlite3");
        let restored = dir.path().join("restored.sqlite3");
        let key = credentials(51);
        let mut w = Workspace::default();
        w.rename("SecretWorkspace")?;
        let id = w.add_page("SecretPage", None);
        assert!(Store::open_with_key(&path, Some(key.clone())).is_err());
        assert!(!path.exists());
        Store::save_copy_with_key(&path, &w, Some(id), Some("[]"), Some(key.clone()))?;
        let (mut store, _, _) = Store::open_with_key(&path, Some(key.clone()))?;
        let version = store.save_version(&w.pages[&id], "First")?;
        store.backup_to(&backup)?;
        assert!(Store::restore_to(&backup, &restored).is_err());
        assert!(Store::restore_with_key(&backup, &restored, Some(credentials(88))).is_err());
        assert!(!restored.exists());
        Store::restore_with_key(&backup, &restored, Some(key.clone()))?;
        drop(store);
        for file in [&path, &backup, &restored] {
            assert_eq!(security::encrypted_id(file)?, Some(key.1));
            let bytes = fs::read(file)?;
            for text in ["SecretPage", "SecretWorkspace"] {
                assert!(!bytes.windows(text.len()).any(|b| b == text.as_bytes()));
            }
            let (store, loaded, recent) = Store::open_with_key(file, Some(key.clone()))?;
            assert_eq!(store.read_version(id, version)?, w.pages[&id]);
            assert_eq!(store.tab_session()?.as_deref(), Some("[]"));
            assert_eq!(loaded, w);
            assert_eq!(recent, Some(id));
        }
        Ok(())
    }

    #[test]
    fn protection_rejects_concurrent_or_stale_stores_and_linked_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("data.sqlite3");
        let (mut stale, empty, _) = Store::open(&path)?;
        let (mut other, _, _) = Store::open(&path)?;
        assert!(stale.protect(Some(credentials(44))).is_err());
        let mut w = empty.clone();
        let id = w.add_page("Keep me", None);
        other.save(&empty, &w, None)?;
        drop(other);
        assert!(stale.protect(Some(credentials(44))).is_err());
        drop(stale);
        let (mut store, loaded, _) = Store::open(&path)?;
        assert_eq!(loaded, w);
        let link = dir.path().join("link.sqlite3");
        fs::hard_link(&path, &link)?;
        assert!(store.protect(Some(credentials(44))).is_err());
        assert!(store.credentials().is_none());
        fs::remove_file(link)?;
        store.protect(Some(credentials(44)))?;
        assert_eq!(store.search("Keep")?[0].page, id);
        Ok(())
    }

    #[test]
    fn failed_export_validation_preserves_original_key_and_live_store() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("data.sqlite3");
        let key = credentials(12);
        let mut w = Workspace::default();
        let id = w.add_page("Keep me", None);
        Store::save_copy_with_key(&path, &w, Some(id), None, Some(key.clone()))?;
        let (mut store, _, _) = Store::open_with_key(&path, Some(key.clone()))?;
        // Inject a bad reference to exercise the post-export integrity check.
        store.connection.execute_batch(
            "PRAGMA foreign_keys=OFF;
             CREATE TABLE test_refs(page TEXT REFERENCES pages(id));
             INSERT INTO test_refs VALUES('missing');
             PRAGMA foreign_keys=ON;",
        )?;
        assert!(store.protect(None).is_err());
        assert_eq!(store.credentials().unwrap().1, key.1);
        store.connection.execute_batch("DROP TABLE test_refs")?;
        store.save_version(&w.pages[&id], "Still open")?;
        drop(store);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        assert_eq!(security::encrypted_id(&path)?, Some(key.1));
        assert_eq!(Store::open_with_key(&path, Some(key))?.1, w);
        Ok(())
    }
}
