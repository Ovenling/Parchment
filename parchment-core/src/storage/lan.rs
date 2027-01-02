//! Pairing belongs to this file on this device. Keep the private settings
//! and the compressed merge baseline out of Workspace, FTS and page history.
//! Both use the workspace connection, including its SQLCipher key when set.
use super::*;

/// A new handle or any change to the grant or journal invalidates cached
/// signed entries. A regular save only advances the document revision.
pub(super) fn new_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Pairing and later appends both store sealed records separately from
/// the small, replaceable header. Only the sync crate interprets the bytes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LanJournal {
    pub header: Vec<u8>,
    pub entries: Vec<u8>,
}

impl LanJournal {
    pub fn is_empty(&self) -> bool {
        self.header.is_empty() && self.entries.is_empty()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Update<'a> {
    header: &'a [u8],
    entries: &'a [u8],
    checkpoint: Option<Id>,
}

impl Update<'_> {
    pub(super) fn write(self, db: &Connection) -> Result<()> {
        ensure!(!self.header.is_empty(), "Missing sync journal header");
        write(db, "base", self.header)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS lan_chunks (
                seq INTEGER PRIMARY KEY, data BLOB NOT NULL
            )",
        )?;
        if !self.entries.is_empty() {
            db.execute("INSERT INTO lan_chunks(data) VALUES (?1)", [self.entries])?;
        }
        if let Some(stamp) = self.checkpoint {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS lan_checkpoint (
                    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
                    revision INTEGER NOT NULL, valid_through INTEGER NOT NULL, stamp BLOB NOT NULL
                )",
            )?;
            db.execute(
                "INSERT OR REPLACE INTO lan_checkpoint
                 SELECT 1, revision, revision, ?1 FROM workspace WHERE singleton=1",
                [stamp.as_bytes()],
            )?;
        }
        Ok(())
    }
}

/// Only called inside a navigation-only save. A content edit must break
/// the chain even if a later tab save happens before the next LAN round.
pub(super) fn advance_session(tx: &Connection, previous: i64) -> Result<()> {
    if tx.table_exists(None, "lan_checkpoint")? {
        tx.execute(
            "UPDATE lan_checkpoint SET valid_through=?1 WHERE singleton=1 AND valid_through=?2",
            params![previous + 1, previous],
        )?;
    }
    Ok(())
}

pub(super) struct Device<'a> {
    settings: &'a [u8],
    base: &'a LanJournal,
}

fn read(db: &Connection, slot: &str) -> Result<Option<Vec<u8>>> {
    if !db.table_exists(None, "lan_private")? {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT data FROM lan_private WHERE slot=?1",
            [slot],
            |row| row.get(0),
        )
        .optional()?)
}

fn journal(db: &Connection) -> Result<LanJournal> {
    let Some(header) = read(db, "base")? else {
        ensure!(
            !db.table_exists(None, "lan_chunks")?,
            "Missing sync journal header"
        );
        return Ok(LanJournal::default());
    };
    ensure!(!header.is_empty(), "Missing sync journal header");
    let mut entries = Vec::new();
    let mut stmt = db.prepare_cached("SELECT data FROM lan_chunks ORDER BY seq")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        entries.extend_from_slice(row.get_ref(0)?.as_blob()?);
    }
    Ok(LanJournal { header, entries })
}

// SQLite backups include free pages. Scrub the old bytes on *every*
// replacement as well as removal, including overflow pages from large bases.
fn secure_delete(db: &Connection) -> Result<()> {
    let mode: i32 = db.pragma_update_and_check(None, "secure_delete", 1, |row| row.get(0))?;
    ensure!(mode == 1, "Could not enable secure deletion of sync data");
    Ok(())
}

pub(super) fn write(db: &Connection, slot: &str, data: &[u8]) -> Result<()> {
    secure_delete(db)?;
    // Separate rows let small grant changes leave the large baseline untouched.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS lan_private (
             slot TEXT PRIMARY KEY CHECK(slot IN ('settings','base')),
             data BLOB NOT NULL
         ) WITHOUT ROWID",
    )?;
    db.execute(
        "INSERT INTO lan_private(slot,data) VALUES (?1,?2)
         ON CONFLICT(slot) DO UPDATE SET data=excluded.data",
        params![slot, data],
    )?;
    Ok(())
}

fn clear(db: &Connection) -> Result<()> {
    secure_delete(db)?;
    db.execute_batch("DROP TABLE IF EXISTS lan_chunks; DROP TABLE IF EXISTS lan_checkpoint; DROP TABLE IF EXISTS lan_private")?;
    Ok(())
}

/// Always remove the source identity from the private, unpublished target.
/// Only a newly paired device supplies its own settings and baseline.
pub(super) fn prepare_copy(target: &mut Connection, device: Option<Device<'_>>) -> Result<()> {
    let tx = target.transaction()?;
    if tx.table_exists(None, "lan_private")? {
        clear(&tx)?;
    }
    if let Some(device) = device {
        write(&tx, "settings", device.settings)?;
        Update {
            header: &device.base.header,
            entries: &device.base.entries,
            checkpoint: None,
        }
        .write(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

impl Store {
    pub fn open_existing(path: &Path) -> Result<(Self, Workspace, Option<Id>)> {
        Self::open_workspace(path, None, false)
    }

    pub fn lan_revision(&self) -> i64 {
        self.revision
    }

    pub fn lan_epoch(&self) -> u64 {
        self.lan_epoch
    }

    /// Open a worker connection for an already-staged sync. An independent
    /// writer must hold the same editor epoch as its snapshot.
    pub fn lan_writer(&self) -> impl FnOnce() -> Result<Store> + use<> {
        let open = self.writer();
        let epoch = self.lan_epoch;
        move || {
            let mut db = open()?;
            db.lan_epoch = epoch;
            Ok(db)
        }
    }

    pub fn accept_lan_write(&mut self, writer: &Store) -> Result<()> {
        ensure!(
            self.media.identity() == writer.media.identity()
                && self.path == writer.path
                && writer.revision == self.revision + 1,
            "Workspace changed during synchronization"
        );
        self.revision = writer.revision;
        self.lan_epoch = writer.lan_epoch;
        Ok(())
    }

    /// A save outside sync advances the revision without refreshing this
    /// stamp. Readers must then rebuild the history and capture local edits.
    pub fn lan_checkpoint(&self) -> Result<Option<(i64, Id)>> {
        let db = &self.connection;
        if !db.table_exists(None, "lan_checkpoint")? {
            return Ok(None);
        }
        Ok(db
            .query_row(
                "SELECT revision, stamp FROM lan_checkpoint WHERE singleton=1 AND valid_through=?1",
                [self.revision],
                |r| {
                    let revision: i64 = r.get(0)?;
                    Ok(r.get_ref(1)?
                        .as_blob()
                        .ok()
                        .and_then(|b| Id::from_slice(b).ok())
                        .map(|id| (revision, id)))
                },
            )
            .optional()?
            .flatten())
    }

    /// A background owner can validate its sealed round without loading a
    /// plain workspace. The caller must also hold the matching file lease.
    pub fn plain_lan_revision(path: &Path) -> Result<i64> {
        let db = protection::connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY, None)?;
        check_identity(&db)?;
        Ok(db.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)
    }

    /// A second instance can revoke access even when this editor is clean.
    /// Check before honoring a read, as well as the CAS during each write.
    pub fn check_lan_revision(&self) -> Result<()> {
        ensure!(
            file_identity(&self.path)? == self.media.identity(),
            "The workspace file was replaced. Reopen it before syncing."
        );
        let revision: i64 = self.connection.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            revision == self.revision,
            "Another instance changed this workspace. Reopen it before syncing."
        );
        Ok(())
    }

    /// Opaque device credentials and peer grants. Unpaired files have no row.
    pub fn lan_settings(&self) -> Result<Option<Vec<u8>>> {
        read(&self.connection, "settings")
    }

    pub fn lan_base(&self) -> Result<LanJournal> {
        journal(&self.connection)
    }

    /// Pin one WAL snapshot with a tiny revision read. The worker consumes
    /// the potentially large journal and releases this connection before
    /// verification, decompression or any network I/O.
    pub fn lan_reader(&self) -> Result<impl FnOnce() -> Result<LanJournal> + Send + use<>> {
        let identity = self.media.identity();
        ensure!(
            file_identity(&self.path)? == identity,
            "The workspace file was replaced"
        );
        let db = protection::connect(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            self.credentials.as_ref(),
        )?;
        db.execute_batch("BEGIN")?;
        check_identity(&db)?;
        let revision: i64 = db.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            revision == self.revision && file_identity(&self.path)? == identity,
            "Workspace changed before reading sync history"
        );
        Ok(move || journal(&db))
    }

    /// Change grants without touching the baseline, or forget both on unpair.
    /// A grant change invalidates writers that still hold the old permissions.
    pub fn set_lan_settings(&mut self, settings: Option<&[u8]>) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE workspace SET revision=revision+1 WHERE singleton=1 AND revision=?1",
            [self.revision],
        )?;
        ensure!(
            updated == 1,
            "Another instance changed this workspace. Reopen it before changing sync settings."
        );
        match settings {
            Some(data) => write(&tx, "settings", data)?,
            None => clear(&tx)?,
        }
        self.media.commit(tx, self.revision + 1)?;
        self.revision += 1;
        self.lan_epoch = new_epoch();
        Ok(())
    }

    /// Append the new signed operations while publishing a new journal header.
    pub fn append_peer_state(
        &mut self,
        previous: &Workspace,
        current: &Workspace,
        last_page: Option<Id>,
        header: &[u8],
        entries: &[u8],
        settings: &[u8],
    ) -> Result<()> {
        self.append_peer_checkpoint(
            previous,
            current,
            last_page,
            (header, entries),
            settings,
            None,
        )
    }

    pub fn append_peer_checkpoint<'a>(
        &mut self,
        previous: &Workspace,
        current: impl Into<Revision<'a>>,
        last_page: Option<Id>,
        batch: (&[u8], &[u8]),
        settings: &[u8],
        checkpoint: Option<Id>,
    ) -> Result<()> {
        let (header, entries) = batch;
        self.save_revision(
            previous,
            current.into(),
            last_page,
            None,
            Some((
                Update {
                    header,
                    entries,
                    checkpoint,
                },
                settings,
            )),
        )
    }

    /// Publish a new replica only after its content and local pairing are
    /// durable. This uses the same no-overwrite path as a new workspace copy.
    pub fn create_synced(
        path: &Path,
        workspace: &Workspace,
        credentials: Option<Credentials>,
        settings: &[u8],
        base: &LanJournal,
    ) -> Result<()> {
        Self::create_file(
            path,
            workspace,
            None,
            None,
            credentials,
            Some(Device { settings, base }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::Key;

    const GRANT: &[u8] = b"LAN-PRIVATE-device-grant";
    const BASE: &[u8] = b"LAN-PRIVATE-baseline-page";

    fn journal_with_header(bytes: &[u8]) -> LanJournal {
        LanJournal {
            header: bytes.to_vec(),
            entries: Vec::new(),
        }
    }

    fn assert_scrubbed(path: &Path) -> Result<()> {
        let bytes = fs::read(path)?;
        let marker = b"LAN-PRIVATE";
        assert!(
            !bytes.windows(marker.len()).any(|w| w == marker),
            "{path:?}"
        );
        Ok(())
    }

    #[test]
    fn checkpoint_persists_cell_edits_and_moves_between_existing_collections() -> Result<()> {
        use crate::database::{PropertyKind, Value};

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut original = empty.clone();
        let mut source = Collection::new("Source");
        let destination = Collection::new("Destination");
        let (from, to) = (source.id, destination.id);
        let column = source.add_property("Notes", PropertyKind::Text);
        let edited = source.add_record(&mut original.pages, "Edited");
        let moved = source.add_record(&mut original.pages, "Moved");
        let removed = source.add_record(&mut original.pages, "Removed");
        original.collections.insert(from, source);
        original.collections.insert(to, destination);
        store.save(&empty, &original, None)?;

        let mut changed = original.clone();
        changed
            .collections
            .get_mut(&from)
            .unwrap()
            .records
            .get_mut(&edited)
            .unwrap()
            .insert(column, Value::Text("Updated".into()));
        assert!(original.pages.shares_index(&changed.pages));
        store.append_peer_checkpoint(&original, &changed, None, (BASE, b""), GRANT, None)?;
        assert_eq!(Store::open_existing(&path)?.1, changed);

        let mut next = changed.clone();
        let source = next.collections.get_mut(&from).unwrap();
        for row in [moved, removed] {
            source.records.remove(&row);
            source.tracking.stamps.remove(&row);
        }
        next.pages.remove(&removed);
        let destination = next.collections.get_mut(&to).unwrap();
        destination.records.insert(moved, BTreeMap::new());
        destination.register_record(moved);
        destination.add_record(&mut next.pages, "New");
        store.append_peer_checkpoint(&changed, &next, None, (BASE, b""), GRANT, None)?;
        drop(store);
        assert_eq!(Store::open_existing(&path)?.1, next);
        Ok(())
    }

    #[test]
    fn new_replica_appends_without_rewriting_its_first_batch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("paired");
        let doc = Workspace::default();
        let initial = LanJournal {
            header: b"first".to_vec(),
            entries: BASE.repeat(64),
        };
        Store::create_synced(&path, &doc, None, GRANT, &initial)?;
        let (mut store, _, _) = Store::open(&path)?;
        assert_eq!(store.lan_base()?, initial);
        store.append_peer_state(&doc, &doc, None, b"second", b"new", GRANT)?;
        let first: Vec<u8> =
            store
                .connection
                .query_row("SELECT data FROM lan_chunks WHERE seq=1", [], |r| r.get(0))?;
        assert_eq!(first, initial.entries);
        assert_eq!(
            store.lan_base()?.entries,
            [first.as_slice(), b"new"].concat()
        );
        store.connection.execute_batch("DROP TABLE lan_chunks")?;
        assert!(store.lan_base().is_err());
        Ok(())
    }

    #[test]
    fn incremental_journal_readers_are_revision_pinned_and_copies_exclude_chunks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notebook");
        let backup = dir.path().join("backup");
        let (mut store, doc, _) = Store::open(&path)?;
        let first = BASE.repeat(2000);
        store.append_peer_state(&doc, &doc, None, b"first", &first, GRANT)?;
        let epoch = store.lan_epoch();
        let pinned = store.lan_reader()?;
        store.append_peer_state(&doc, &doc, None, b"second", b"delta", GRANT)?;
        assert_ne!(epoch, store.lan_epoch());
        let before = pinned()?;
        assert_eq!(before.header, b"first");
        assert_eq!(before.entries, first);
        let after = LanJournal {
            header: b"second".to_vec(),
            entries: [first.as_slice(), b"delta"].concat(),
        };
        assert_eq!(store.lan_base()?, after);
        let epoch = store.lan_epoch();
        store.connection.execute_batch(
            "CREATE TEMP TRIGGER fail_append BEFORE INSERT ON lan_chunks
              BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
        )?;
        assert!(
            store
                .append_peer_state(&doc, &doc, None, b"bad", b"uncommitted", GRANT)
                .is_err()
        );
        assert_eq!(store.lan_epoch(), epoch);
        assert_eq!(store.lan_base()?, after);
        store.backup_to(&backup)?;
        assert_scrubbed(&backup)?;
        assert!(Store::open(&backup)?.0.lan_base()?.is_empty());
        store.set_lan_settings(None)?;
        assert!(store.lan_base()?.is_empty());
        assert!(!store.connection.table_exists(None, "lan_chunks")?);
        Ok(())
    }

    #[test]
    fn checkpoint_follows_only_tab_updates_and_is_scrubbed_from_copies() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        let backup = dir.path().join("backup");
        let (mut store, doc, _) = Store::open(&path)?;
        let stamp = crate::model::new_id();
        store.append_peer_checkpoint(&doc, &doc, None, (BASE, b""), GRANT, Some(stamp))?;
        let revision = store.lan_revision();
        store.save_with_session(&doc, &doc, None, Some("new tab"))?;
        assert_eq!(store.lan_checkpoint()?, Some((revision, stamp)));
        store.backup_to(&backup)?;
        assert!(Store::open(&backup)?.0.lan_checkpoint()?.is_none());
        store
            .connection
            .execute("UPDATE lan_checkpoint SET stamp=x'01'", [])?;
        assert!(store.lan_checkpoint()?.is_none());
        store.set_lan_settings(None)?;
        assert!(!store.connection.table_exists(None, "lan_checkpoint")?);
        Ok(())
    }

    #[test]
    fn pairing_changes_preserve_navigation_and_block_stale_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("workspace.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        assert_eq!(store.lan_settings()?, None);
        assert!(store.lan_base()?.is_empty());
        let mut w = empty.clone();
        let page = w.add_page("Start", None);
        store.save_with_session(&empty, &w, Some(page), Some("[]"))?;
        let (mut stale, _, _) = Store::open(&path)?;
        store.set_lan_settings(Some(GRANT))?;
        assert!(stale.set_lan_settings(None).is_err());
        assert!(stale.set_lan_settings(Some(b"stale")).is_err());
        assert!(
            stale
                .append_peer_state(&w, &w, None, b"stale", b"", GRANT)
                .is_err()
        );
        assert!(stale.save(&w, &w, None).is_err());
        assert_eq!(store.lan_settings()?.as_deref(), Some(GRANT));
        assert!(store.lan_base()?.is_empty());
        store.append_peer_state(&w, &w, Some(page), BASE, b"", GRANT)?;
        store.set_lan_settings(Some(b"updated"))?;
        store.save(&w, &w, Some(page))?;
        store.save_with_session(&w, &w, Some(page), Some("[1]"))?;
        assert_eq!(store.lan_settings()?.unwrap(), b"updated");
        assert_eq!(store.lan_base()?.header, BASE);
        let (mut stale, _, _) = Store::open(&path)?;
        store.set_lan_settings(None)?;
        assert!(
            stale
                .append_peer_state(&w, &w, None, BASE, b"", GRANT)
                .is_err()
        );
        let (store, loaded, last) = Store::open(&path)?;
        assert_eq!((loaded, last), (w, Some(page)));
        assert_eq!(store.tab_session()?.as_deref(), Some("[1]"));
        assert_eq!(store.lan_settings()?, None);
        assert!(store.lan_base()?.is_empty());
        Ok(())
    }

    #[test]
    fn replica_creation_is_exclusive_and_failed_baseline_rolls_back_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("replica.sqlite3");
        let mut w = Workspace::default();
        let page = w.add_page("Original", None);
        Store::create_synced(&path, &w, None, GRANT, &journal_with_header(BASE))?;
        assert!(
            Store::create_synced(
                &path,
                &Workspace::default(),
                None,
                b"other",
                &journal_with_header(BASE)
            )
            .is_err()
        );
        let (mut store, loaded, last) = Store::open(&path)?;
        assert_eq!(loaded, w);
        assert_eq!(last, None);
        assert_eq!(store.lan_settings()?.as_deref(), Some(GRANT));
        let mut after = w.clone();
        after.pages.get_mut(&page).unwrap().title = "Received".into();
        store.connection.execute_batch(
            "CREATE TEMP TRIGGER fail_base BEFORE UPDATE ON lan_private
             WHEN NEW.slot='base' BEGIN SELECT RAISE(ABORT, 'Baseline write failed'); END;",
        )?;
        let before = store.revision;
        assert!(
            store
                .append_peer_state(&w, &after, Some(page), b"new", b"", GRANT)
                .is_err()
        );
        assert_eq!(store.revision, before);
        assert_eq!(store.lan_base()?.header, BASE);
        assert_eq!(Store::open(&path)?.1, w);
        assert!(store.versions(page)?.is_empty());
        assert!(store.search("Received")?.is_empty());
        store.connection.execute_batch("DROP TRIGGER fail_base")?;
        store.append_peer_state(&w, &after, Some(page), b"new", b"", GRANT)?;
        let (reopened, loaded, last) = Store::open(&path)?;
        assert_eq!(reopened.revision, before + 1);
        assert_eq!((loaded, last), (after, Some(page)));
        assert_eq!(reopened.lan_base()?.header, b"new");
        assert_eq!(reopened.versions(page)?.len(), 1);
        assert_eq!(reopened.search("Received")?[0].page, page);
        Ok(())
    }

    #[test]
    fn copies_strip_current_and_replaced_private_bytes_but_back_up_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("paired.sqlite3");
        let backup = dir.path().join("backup.sqlite3");
        let restored = dir.path().join("restored.sqlite3");
        let copy = dir.path().join("copy.sqlite3");
        let unpaired = dir.path().join("unpaired.sqlite3");
        let mut w = Workspace::default();
        let page = w.add_page("Notes", None);
        Store::create_synced(
            &source,
            &w,
            None,
            &GRANT.repeat(512),
            &journal_with_header(&BASE.repeat(4096)),
        )?;
        let (mut db, _, _) = Store::open(&source)?;
        // Exercise overflow pages even on builds without secure deletion by default.
        db.connection.pragma_update(None, "secure_delete", 0)?;
        db.set_lan_settings(Some(GRANT))?;
        db.append_peer_state(&w, &w, Some(page), &BASE.repeat(1024), b"", GRANT)?;
        let version = db.save_version(&w.pages[&page], "Before sharing")?;
        db.backup_to(&backup)?;
        // A restore source can be a paired file copied by other software.
        Store::restore_to(&source, &restored)?;
        Store::save_copy(&w, Some(page), &copy, None)?;
        assert_eq!(db.lan_settings()?.as_deref(), Some(GRANT));
        assert_eq!(db.lan_base()?.header, BASE.repeat(1024));
        db.set_lan_settings(None)?;
        db.backup_to(&unpaired)?;
        for path in [&backup, &restored, &copy, &unpaired] {
            assert_scrubbed(path)?;
            let (db, loaded, last) = Store::open(path)?;
            assert_eq!(loaded, w);
            assert_eq!(last, Some(page));
            assert!(!db.connection.table_exists(None, "lan_private")?);
            assert!(db.lan_settings()?.is_none());
            assert!(db.lan_base()?.is_empty());
            if path != &copy {
                assert_eq!(db.read_version(page, version)?, w.pages[&page]);
            }
        }
        Ok(())
    }

    #[test]
    fn encrypted_replica_keeps_local_identity_through_password_changes_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("private.sqlite3");
        let backup = dir.path().join("backup.sqlite3");
        let key = (Key::new([11; 32]), [12; 16]);
        let rotated = (Key::new([21; 32]), [22; 16]);
        let mut w = Workspace::default();
        let page = w.add_page("Notebook", None);
        Store::create_synced(
            &path,
            &w,
            Some(key.clone()),
            GRANT,
            &journal_with_header(BASE),
        )?;
        assert_scrubbed(&path)?;
        assert!(Store::open(&path).is_err());
        let (mut db, _, _) = Store::open_with_key(&path, Some(key))?;
        assert_eq!(db.lan_base()?.header, BASE);
        db.protect(Some(rotated.clone()))?;
        db.append_peer_state(&w, &w, Some(page), &BASE.repeat(512), b"", GRANT)?;
        db.backup_to(&backup)?;
        for entry in fs::read_dir(dir.path())? {
            assert_scrubbed(&entry?.path())?;
        }
        let (copy, loaded, _) = Store::open_with_key(&backup, Some(rotated))?;
        assert_eq!(loaded, w);
        assert!(copy.lan_settings()?.is_none());
        assert!(copy.lan_base()?.is_empty());
        db.protect(None)?;
        assert_eq!(db.lan_settings()?.as_deref(), Some(GRANT));
        assert_eq!(db.lan_base()?.header, BASE.repeat(512));
        Ok(())
    }
}
