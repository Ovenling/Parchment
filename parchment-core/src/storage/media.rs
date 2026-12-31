//! Media belongs to a snapshot, including undo and work in flight. A clone
//! shares the descriptor. On first use the bytes come from the same file
//! and revision that supplied the descriptor. Before changing that row,
//! keep the old bytes alive for just the remaining owners of the snapshot.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Mutex, OnceLock, Weak},
};

const CACHE_BYTES: usize = 32 * 1024 * 1024;
const CACHE_ENTRIES: usize = 128;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Location {
    Cover(Id),
    Block(Id),
    Widget(Id, String),
    Record(Id, String),
    Template(Id, String),
}

impl Location {
    fn read(&self, db: &Connection, header: bool) -> Result<Arc<[u8]>> {
        let (query, id, owner) = match self {
            Self::Cover(id) => ("SELECT data FROM page_covers WHERE page=?1", id, None),
            Self::Block(id) => (
                "SELECT data FROM block_attachments WHERE block=?1",
                id,
                None,
            ),
            Self::Widget(id, owner) => (
                "SELECT data FROM widget_media WHERE block=?1 AND owner=?2",
                id,
                Some(owner),
            ),
            Self::Record(id, owner) => (
                "SELECT data FROM property_files WHERE page=?1 AND owner=?2",
                id,
                Some(owner),
            ),
            Self::Template(id, owner) => (
                "SELECT data FROM template_media WHERE template=?1 AND owner=?2",
                id,
                Some(owner),
            ),
        };
        let partial;
        let mut stmt = db.prepare_cached(if header {
            partial = format!("SELECT substr(data,1,1024) FROM ({query})");
            &partial
        } else {
            query
        })?;
        let id = id.to_string();
        Ok(if let Some(owner) = owner {
            stmt.query_row(params![id, owner], |r| r.get(0))?
        } else {
            stmt.query_row([id], |r| r.get(0))?
        })
    }
}

#[derive(Clone)]
pub(super) struct Source(Arc<Mutex<Reader>>);

struct Reader {
    path: PathBuf,
    identity: (u64, u64),
    credentials: Option<Credentials>,
    revision: i64,
    connection: Option<Connection>,
    cache: VecDeque<(Weak<Data>, Arc<[u8]>)>,
    deferred: HashMap<Location, Weak<Data>>,
    size: usize,
}

impl Source {
    pub(super) fn new(
        path: &Path,
        credentials: Option<Credentials>,
        revision: i64,
    ) -> Result<Self> {
        Ok(Self(Arc::new(Mutex::new(Reader {
            path: path.to_path_buf(),
            identity: file_identity(path)?,
            credentials,
            revision,
            connection: None,
            cache: VecDeque::new(),
            size: 0,
            deferred: HashMap::new(),
        }))))
    }

    fn reader(&self) -> std::sync::MutexGuard<'_, Reader> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn identity(&self) -> (u64, u64) {
        self.reader().identity
    }

    // Publish the new revision without allowing a read in the gap after commit.
    pub(super) fn commit(&self, tx: rusqlite::Transaction<'_>, revision: i64) -> Result<()> {
        let mut reader = self.reader();
        tx.commit()?;
        reader.revision = revision;
        Ok(())
    }

    // Undo, a typed draft and a sync worker can all outlive the current
    // contents. The previous model may itself be a deserialized copy, so
    // recover the original handle by its storage key, not object equality.
    pub(super) fn preserve(&self, key: Location) -> Result<()> {
        let old = self.reader().deferred.get(&key).and_then(Weak::upgrade);
        if let Some(data) = old
            && data.ready.get().is_none()
        {
            let bytes = self.load(&data, &key, false)?;
            let _ = data.ready.set(bytes);
        }
        self.reader().deferred.remove(&key);
        Ok(())
    }

    pub(super) fn disconnect(&self) {
        self.reader().connection = None;
    }

    pub(super) fn rekey(&self, new: &Self) {
        let mut reader = self.reader();
        let new = new.reader();
        reader.connection = None;
        reader.identity = new.identity;
        reader.credentials.clone_from(&new.credentials);
    }

    fn load(&self, data: &Arc<Data>, location: &Location, header: bool) -> Result<Arc<[u8]>> {
        let mut reader = self.reader();
        if let Some(ready) = data.ready.get() {
            return Ok(ready.clone());
        }
        if let Some(i) = reader
            .cache
            .iter()
            .position(|(id, _)| std::ptr::eq(id.as_ptr(), Arc::as_ptr(data)))
        {
            let entry = reader.cache.remove(i).unwrap();
            let found = entry.1.clone();
            reader.cache.push_back(entry);
            return Ok(found);
        }
        ensure!(
            reader.revision >= 0 && file_identity(&reader.path)? == reader.identity,
            "This workspace was closed or replaced"
        );
        if reader.connection.is_none() {
            reader.connection = Some(protection::connect(
                &reader.path,
                OpenFlags::SQLITE_OPEN_READ_ONLY,
                reader.credentials.as_ref(),
            )?);
        }
        let db = reader.connection.as_ref().unwrap();
        let tx = db.unchecked_transaction()?;
        let revision: i64 = tx.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            revision == reader.revision,
            "Workspace changed on disk. Reopen it to read this attachment."
        );
        let bytes = location.read(&tx, header)?;
        ensure!(
            bytes.len() == if header { data.len.min(1024) } else { data.len },
            "Attachment length changed"
        );
        tx.commit()?;
        if header {
            return Ok(bytes);
        }
        if bytes.len() <= CACHE_BYTES {
            while reader.cache.len() >= CACHE_ENTRIES || reader.size + bytes.len() > CACHE_BYTES {
                if let Some((_, old)) = reader.cache.pop_front() {
                    reader.size -= old.len();
                }
            }
            reader.size += bytes.len();
            reader
                .cache
                .push_back((Arc::downgrade(data), bytes.clone()));
        }
        Ok(bytes)
    }
}

impl Store {
    /// Reopening after background sync can replace the file or advance its
    /// revision. Reuse the old in-memory workspace only if both match.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.path == other.path
            && self.media.identity() == other.media.identity()
    }

    /// Remove credentials and cached file contents on an explicit lock.
    pub fn forget_media(&self) {
        let mut reader = self.media.reader();
        reader.connection = None;
        reader.credentials = None;
        reader.revision = -1;
        reader.cache.clear();
        reader.size = 0;
    }
}

#[derive(Clone)]
pub struct Media(Arc<Data>);

struct Data {
    len: usize,
    ready: OnceLock<Arc<[u8]>>,
    digest: OnceLock<[u8; 32]>,
    header: OnceLock<Arc<[u8]>>,
    deferred: Option<(Source, Location)>,
}

impl Media {
    pub(super) fn column(
        row: &rusqlite::Row<'_>,
        pos: usize,
        source: Option<&Source>,
        location: Location,
    ) -> Result<Self> {
        if let Some(source) = source {
            let data = Arc::new(Data {
                len: usize::try_from(row.get::<_, i64>(pos)?)?,
                ready: OnceLock::new(),
                digest: OnceLock::new(),
                header: OnceLock::new(),
                deferred: Some((source.clone(), location.clone())),
            });
            source
                .reader()
                .deferred
                .insert(location, Arc::downgrade(&data));
            Ok(Self(data))
        } else {
            Ok(Self::from(row.get::<_, Arc<[u8]>>(pos)?))
        }
    }

    pub fn len(&self) -> usize {
        self.0.len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub fn header(&self) -> Result<&[u8]> {
        if let Some(ready) = self.0.ready.get() {
            return Ok(&ready[..ready.len().min(1024)]);
        }
        if let Some(header) = self.0.header.get() {
            return Ok(header);
        }
        let (source, location) = self.0.deferred.as_ref().context("Missing media")?;
        let header = source.load(&self.0, location, true)?;
        Ok(self
            .0
            .header
            .get_or_init(|| header[..header.len().min(1024)].into()))
    }
    pub fn load(&self) -> Result<Arc<[u8]>> {
        if let Some(ready) = self.0.ready.get() {
            return Ok(ready.clone());
        }
        let (source, location) = self.0.deferred.as_ref().context("Missing media")?;
        source.load(&self.0, location, false)
    }

    pub fn digest(&self) -> Result<[u8; 32]> {
        if let Some(digest) = self.0.digest.get() {
            return Ok(*digest);
        }
        let bytes = self.load()?;
        Ok(*self.0.digest.get_or_init(|| Sha256::digest(&bytes).into()))
    }
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media").field("bytes", &self.len()).finish()
    }
}

impl PartialEq for Media {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.len() == other.len()
                && matches!((self.load(),other.load()),(Ok(a),Ok(b)) if a == b))
    }
}
impl Eq for Media {}
impl From<Arc<[u8]>> for Media {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self(Arc::new(Data {
            len: bytes.len(),
            ready: OnceLock::from(bytes),
            digest: OnceLock::new(),
            header: OnceLock::new(),
            deferred: None,
        }))
    }
}
impl From<Vec<u8>> for Media {
    fn from(bytes: Vec<u8>) -> Self {
        Self::from(Arc::<[u8]>::from(bytes))
    }
}
impl From<&[u8]> for Media {
    fn from(bytes: &[u8]) -> Self {
        Self::from(Arc::<[u8]>::from(bytes))
    }
}
impl Default for Media {
    fn default() -> Self {
        Self::from(Vec::new())
    }
}

impl Serialize for Media {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.load()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Media {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Arc::<[u8]>::deserialize(deserializer).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{PropertyKind, Value};

    fn file(name: &str, byte: u8) -> Arc<Attachment> {
        Arc::new(Attachment {
            name: name.into(),
            bytes: vec![byte; 8192].into(),
        })
    }

    #[test]
    fn reads_are_lazy_and_old_handles_survive_replacement_even_from_other_snapshots() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("media");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let id = w.add_page("Media", None);
        let page = w.pages.get_mut(&id).unwrap();
        page.cover = Some(vec![1; 4096].into());
        let mut block = Block::of(BlockKind::Widget(crate::widgets::Kind::Compare));
        block.attachment = Some(file("left", 2));
        block.secondary = Some(file("right", 3));
        page.blocks.push(block);
        let mut db = Collection::new("Table");
        let row = db.add_record(&mut w.pages, "Row");
        let field = db.add_property("Picture", PropertyKind::Files);
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(field, Value::Files(vec![file("extra", 4)]));
        let table = db.id;
        w.collections.insert(table, db);
        store.save(&empty, &w, None)?;
        drop(store);
        let (mut store, deferred, _) = Store::open(&path)?;
        let original = &deferred.pages[&id];
        let cover = original.cover.as_ref().unwrap();
        let primary = &original.blocks[1].attachment.as_ref().unwrap().bytes;
        let secondary = &original.blocks[1].secondary.as_ref().unwrap().bytes;
        let Value::Files(list) = &deferred.collections[&table].records[&row][&field] else {
            unreachable!()
        };
        let property = &list[0].bytes;
        assert_eq!(store.media.reader().deferred.len(), 4);
        assert!(store.media.reader().connection.is_none());
        assert_eq!(primary.header()?, &[2; 1024]);
        assert_eq!(store.media.reader().size, 0);
        assert_eq!(cover.load()?.as_ref(), &[1; 4096]);
        assert_eq!(store.media.reader().size, 4096);
        assert!(Arc::ptr_eq(&cover.load()?, &cover.load()?));

        let mut replaced = w.clone();
        let page = replaced.pages.get_mut(&id).unwrap();
        page.cover = Some(vec![5; 4096].into());
        page.blocks[1].attachment = Some(file("left", 6));
        page.blocks[1].secondary = None;
        replaced.collections.remove(&table);
        store.save(&w, &replaced, None)?;
        assert_eq!(store.media.reader().deferred.len(), 0);
        assert_eq!(primary.load()?.as_ref(), &[2; 8192]);
        assert_eq!(secondary.load()?.as_ref(), &[3; 8192]);
        assert_eq!(property.load()?.as_ref(), &[4; 8192]);
        assert_eq!(cover.load()?.as_ref(), &[1; 4096]);
        assert_eq!(Store::open_existing(&path)?.1, replaced);
        store.save(&replaced, &deferred, None)?;
        assert_eq!(Store::open_existing(&path)?.1, w);
        Ok(())
    }

    #[test]
    fn reordering_does_not_rewrite_the_cover() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("covers");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let id = w.add_page("Document", None);
        w.pages.get_mut(&id).unwrap().cover = Some(b"image".as_slice().into());
        store.save(&empty, &w, None)?;
        drop(store);
        let (mut store, old, _) = Store::open(&path)?;
        let mut next = old.clone();
        next.pages.get_mut(&id).unwrap().position += 1;
        store.save(&old, &next, None)?;
        assert_eq!(
            old.pages[&id].cover.as_ref().unwrap().load()?.as_ref(),
            b"image"
        );
        store.connection.execute_batch("CREATE TEMP TRIGGER no_cover BEFORE INSERT ON page_covers BEGIN SELECT RAISE(ABORT, 'cover rewritten'); END;")?;
        let mut moved = next.clone();
        moved.pages.get_mut(&id).unwrap().position += 1;
        store.save(&next, &moved, None)?;
        let (_, restored, _) = Store::open_existing(&path)?;
        assert_eq!(restored, moved);
        Ok(())
    }

    #[test]
    fn reader_follows_rekey_and_refuses_stale_or_locked_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("encrypted");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let id = w.add_page("Secrets", None);
        w.pages.get_mut(&id).unwrap().cover = Some(vec![15; 2048].into());
        store.save(&empty, &w, None)?;
        drop(store);
        let (mut store, deferred, _) = Store::open_existing(&path)?;
        let cover = deferred.pages[&id].cover.as_ref().unwrap();
        assert_eq!(cover.header()?, &[15; 1024]);
        let credentials = (security::Key::new([5; 32]), [18; 16]);
        store.protect(Some(credentials.clone()))?;
        assert_eq!(cover.load()?.as_ref(), &[15; 2048]);
        store.protect(None)?;
        let (second, stale, _) = Store::open_existing(&path)?;
        assert!(store.same_snapshot(&second));
        store.save_with_session(&deferred, &deferred, None, Some("[]"))?;
        assert!(!store.same_snapshot(&second));
        let stale_cover = stale.pages[&id].cover.as_ref().unwrap();
        assert!(stale_cover.load().is_err());
        assert!(serde_json::to_vec(stale_cover).is_err());
        store.forget_media();
        assert!(cover.load().is_err());
        Ok(())
    }

    #[test]
    fn loaded_media_has_bounded_residency_and_serializes_as_the_original_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lru");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        for i in 0..=CACHE_ENTRIES {
            let id = w.add_page("Cover", None);
            w.pages.get_mut(&id).unwrap().cover = Some(vec![i as u8; 128].into());
        }
        store.save(&empty, &w, None)?;
        drop(store);
        let (store, loaded, _) = Store::open_existing(&path)?;
        let first = Arc::downgrade(
            &loaded
                .pages
                .values()
                .next()
                .unwrap()
                .cover
                .as_ref()
                .unwrap()
                .load()?,
        );
        assert_eq!(serde_json::to_vec(&loaded)?, serde_json::to_vec(&w)?);
        assert!(first.upgrade().is_none());
        let reader = store.media.reader();
        assert_eq!(reader.cache.len(), CACHE_ENTRIES);
        assert_eq!(reader.size, CACHE_ENTRIES * 128);
        Ok(())
    }
}
