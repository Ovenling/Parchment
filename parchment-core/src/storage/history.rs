//! Versions are scoped to a page. Automatic versions participate in the
//! regular save transaction, so a rejected save cannot leave stray history.
use super::*;
use chrono::{DateTime, Local, NaiveDate};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::io::{Read, Write};

const INTERVAL_MS: i64 = 5 * 60 * 1000;
const AUTO_LIMIT: i64 = 100;

pub struct Version {
    pub id: i64,
    pub created: i64,
    pub name: Option<String>,
    pub title: String,
}

fn capture(db: &Connection, source: &Page, timestamp: i64, label: Option<&str>) -> Result<i64> {
    let mut page = source.clone();
    let mut files = widget_media::Files::new();
    if let Some(cover) = page.cover.take() {
        files.insert("cover".into(), cover);
    }
    for block in &mut page.blocks {
        widget_media::detach(block, true, &mut files)?;
    }
    let mut encoded = ZlibEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut encoded, &page)?;
    encoded.flush()?;
    let key = page.id.to_string();
    db.execute(
        "INSERT INTO page_versions(page,created,name,title,snapshot) VALUES(?1,?2,?3,?4,?5)",
        params![key, timestamp, label, page.title, encoded.finish()?],
    )?;
    let id = db.last_insert_rowid();
    for (owner, bytes) in files {
        let digest = bytes.digest()?;
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM version_blobs WHERE digest=?1)",
            [&digest[..]],
            |row| row.get::<_, bool>(0),
        )? {
            db.execute(
                "INSERT INTO version_blobs(digest,data) VALUES(?1,?2)",
                params![&digest[..], bytes.load()?.as_ref()],
            )?;
        }
        db.execute(
            "INSERT INTO version_files(version,owner,digest) VALUES(?1,?2,?3)",
            params![id, owner, &digest[..]],
        )?;
    }
    if label.is_none() {
        db.execute(
            "DELETE FROM page_versions WHERE id IN (
                SELECT id FROM page_versions WHERE page=?1 AND name IS NULL
                ORDER BY id DESC LIMIT -1 OFFSET ?2
             )",
            params![key, AUTO_LIMIT],
        )?;
    }
    Ok(id)
}

pub(super) fn capture_changes(db: &Connection, changes: &[PageChange<'_>], now: i64) -> Result<()> {
    let mut changes = changes.iter().filter(|c| c.edited).peekable();
    if changes.peek().is_none() {
        return Ok(());
    }
    // Edit dates reflect every save even when multiple edits share a version.
    let mut edits = db.prepare_cached(
        "INSERT INTO page_edits(page,edited) VALUES(?1,?2)
         ON CONFLICT(page) DO UPDATE SET edited=excluded.edited",
    )?;
    let mut latest = db.prepare_cached(
        "SELECT created FROM page_versions WHERE page=?1 AND name IS NULL ORDER BY id DESC LIMIT 1",
    )?;
    for change in changes {
        let page = change.page;
        let id = page.id.to_string();
        edits.execute(params![id, now])?;
        let Some(old) = change.old else {
            continue;
        };
        let previous: Option<i64> = latest.query_row([id], |row| row.get(0)).optional()?;
        // Preserve the beginning of each editing interval. Always retain a
        // version before removing a block, even in the middle of a burst.
        if previous.is_some_and(|then| (0..INTERVAL_MS).contains(&now.saturating_sub(then)))
            && old.blocks.len() <= page.blocks.len()
        {
            continue;
        }
        capture(db, old, now, None)?;
    }
    Ok(())
}

impl Store {
    pub fn page_edit_dates(&self) -> Result<BTreeMap<Id, NaiveDate>> {
        let mut dates = BTreeMap::new();
        let mut statement = self
            .connection
            .prepare("SELECT page,edited FROM page_edits")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let stamp =
                DateTime::from_timestamp_millis(row.get(1)?).context("Invalid page edit time")?;
            dates.insert(
                Id::parse_str(&row.get::<_, String>(0)?)?,
                stamp.with_timezone(&Local).date_naive(),
            );
        }
        Ok(dates)
    }

    pub fn versions(&self, page: Id) -> Result<Vec<Version>> {
        let mut statement = self.connection.prepare(
            "SELECT id,created,name,title FROM page_versions WHERE page=?1 ORDER BY id DESC",
        )?;
        let versions = statement.query_map([page.to_string()], |r| {
            Ok(Version {
                id: r.get(0)?,
                created: r.get(1)?,
                name: r.get(2)?,
                title: r.get(3)?,
            })
        })?;
        Ok(versions.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_version(&mut self, page: &Page, name: &str) -> Result<i64> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let revision: i64 = tx.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            revision == self.revision,
            "Another instance changed this workspace. Reopen it before saving a version."
        );
        let name = if name.trim().is_empty() {
            "Saved version"
        } else {
            name.trim()
        };
        let id = capture(&tx, page, chrono::Utc::now().timestamp_millis(), Some(name))?;
        tx.commit()?;
        Ok(id)
    }

    pub fn read_version(&self, page: Id, version: i64) -> Result<Page> {
        let bytes: Vec<u8> = self
            .connection
            .query_row(
                "SELECT snapshot FROM page_versions WHERE page=?1 AND id=?2",
                params![page.to_string(), version],
                |row| row.get(0),
            )
            .context("Page version is unavailable")?;
        let data = ZlibDecoder::new(&bytes[..]).take(256 * 1024 * 1024);
        let mut content: Page = serde_json::from_reader(data)?;
        ensure!(content.id == page, "Page version belongs to another page");
        let mut files = widget_media::Files::new();
        let mut statement=self.connection.prepare(
            "SELECT f.owner,b.data FROM version_files f JOIN version_blobs b ON f.digest=b.digest WHERE f.version=?1")?;
        let mut rows = statement.query([version])?;
        while let Some(row) = rows.next()? {
            files.insert(row.get(0)?, Media::from(row.get::<_, Arc<[u8]>>(1)?));
        }
        content.cover = files.remove("cover");
        for block in &mut content.blocks {
            widget_media::restore(block, true, &mut files)?;
        }
        ensure!(
            files.is_empty(),
            "Invalid attachment references in page version"
        );
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Marks, RichText, TextColor};

    #[test]
    fn embed_selection_is_persisted_separately_from_the_live_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("selection.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut original = empty.clone();
        let source = original.add_page("Source", None);
        let host = original.add_page("Notes", None);
        let selected = original.pages[&source].blocks[0].id;
        let mut embed = Block::of(BlockKind::PageEmbed { page: Some(source) });
        embed.embedded_blocks.push(selected);
        original.pages.get_mut(&host).unwrap().blocks = vec![embed];
        store.save(&empty, &original, Some(host))?;
        drop(store);
        let (mut store, reopened, _) = Store::open(&path)?;
        assert_eq!(reopened, original);
        let mut edited = reopened.clone();
        edited.pages.get_mut(&host).unwrap().blocks[0]
            .embedded_blocks
            .clear();
        store.save(&reopened, &edited, Some(host))?;
        drop(store);
        let (store, current, _) = Store::open(&path)?;
        assert_eq!(current, edited);
        let old = store.versions(host)?[0].id;
        assert_eq!(store.read_version(host, old)?, original.pages[&host]);
        Ok(())
    }

    #[test]
    fn mind_map_layout_edits_persist_without_rewriting_the_blocks_and_create_history() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("map.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut original = empty.clone();
        let mut page = Page::new_mind_map("Plan");
        let id = page.id;
        let root = page.mind_map.as_ref().unwrap().root;
        let target = original.add_page("Specs", None);
        let mut note = Block::of(BlockKind::Paragraph);
        note.text = RichText::from_plain("Instructions");
        page.add_map_node(
            root,
            Block::in_layout(vec![
                note,
                Block::of(BlockKind::PageEmbed { page: Some(target) }),
            ]),
        )
        .unwrap();
        original.pages.insert(id, page);
        store.save(&empty, &original, Some(id))?;
        let mut edited = original.clone();
        let map = edited
            .pages
            .get_mut(&id)
            .unwrap()
            .mind_map
            .as_mut()
            .unwrap();
        map.nodes[1].x = -128;
        map.nodes[1].y = 50;
        map.nodes[1].size = Some([300, 124]);
        let changes = PageChanges::between(&original, &edited).changes;
        assert_eq!(changes.len(), 1);
        assert!(changes[0].edited && changes[0].metadata && !changes[0].blocks);
        store.save(&original, &edited, Some(id))?;
        drop(store);
        let (store, reopened, _) = Store::open(&path)?;
        assert_eq!(reopened, edited);
        let version = store.versions(id)?[0].id;
        assert_eq!(store.read_version(id, version)?, original.pages[&id]);
        Ok(())
    }

    #[test]
    fn old_page_survives_restart_with_nested_media_and_purge_releases_blobs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("history.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut original = empty.clone();
        let owner = original.add_page("Original", None);
        let other = original.add_page("Other", None);
        let page = original.pages.get_mut(&owner).unwrap();
        let bytes: Media = vec![139; 1024 * 128].into();
        page.cover = Some(bytes.clone());
        page.blocks[0].text = RichText::with_marks(
            "ёлка",
            Marks {
                underline: true,
                color: Some(TextColor::Green),
                ..Default::default()
            },
        );
        let mut file = Block::of(BlockKind::File);
        file.attachment = Some(Arc::new(Attachment {
            name: "Document.txt".into(),
            bytes,
        }));
        page.blocks.push(Block::in_layout(vec![file]));
        store.save(&empty, &original, Some(owner))?;
        let named = store.save_version(&original.pages[&owner], "First draft")?;
        let mut edited = original.clone();
        let page = edited.pages.get_mut(&owner).unwrap();
        page.title = "After".into();
        page.cover = None;
        page.blocks.pop();
        page.blocks[0].text = RichText::from_plain("New");
        store.save(&original, &edited, Some(owner))?;
        drop(store);
        let (mut store, reopened, _) = Store::open(&path)?;
        assert_eq!(reopened, edited);
        let versions = store.versions(owner)?;
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[1].name.as_deref(), Some("First draft"));
        assert_eq!(store.read_version(owner, named)?, original.pages[&owner]);
        assert_eq!(
            store.read_version(owner, versions[0].id)?,
            original.pages[&owner]
        );
        assert!(store.read_version(other, named).is_err());
        assert!(store.search("ёлка")?.is_empty());
        let blobs = |s: &Store| {
            s.connection
                .query_row("SELECT count(*) FROM version_blobs", [], |r| {
                    r.get::<_, i64>(0)
                })
        };
        assert_eq!(blobs(&store)?, 1);
        let mut purged = reopened.clone();
        purged.pages.remove(&owner);
        store.save(&reopened, &purged, Some(other))?;
        assert_eq!(blobs(&store)?, 0);
        assert!(store.versions(owner)?.is_empty());
        Ok(())
    }

    #[test]
    fn short_edits_coalesce_and_retention_preserves_named_versions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut store, mut w, _) = Store::open(&dir.path().join("edits.db"))?;
        let id = w.add_page("One", None);
        store.save(&Workspace::default(), &w, Some(id))?;
        let named = store.save_version(&w.pages[&id], "Milestone")?;
        let mut edited = w.clone();
        edited.pages.get_mut(&id).unwrap().title = "Two".into();
        let tx = store.connection.transaction()?;
        capture_changes(&tx, &PageChanges::between(&w, &edited).changes, 100)?;
        capture_changes(&tx, &PageChanges::between(&edited, &w).changes, 101)?;
        assert_eq!(
            tx.query_row("SELECT count(*) FROM page_versions", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
        for i in 1..=AUTO_LIMIT {
            capture_changes(
                &tx,
                &PageChanges::between(&edited, &w).changes,
                100 + i * INTERVAL_MS,
            )?;
        }
        tx.commit()?;
        let list = store.versions(id)?;
        assert_eq!(list.len() as i64, AUTO_LIMIT + 1);
        assert_eq!(list.last().unwrap().id, named);
        assert_eq!(list.first().unwrap().title, "Two");
        Ok(())
    }

    #[test]
    fn rejected_workspace_writes_cannot_capture_phantom_versions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("race.db");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut initial = empty.clone();
        let id = initial.add_page("Text", None);
        store.save(&empty, &initial, None)?;
        let (mut stale, _, _) = Store::open(&path)?;
        let mut changed = initial.clone();
        changed.pages.get_mut(&id).unwrap().locked = true;
        store.save(&initial, &changed, None)?;
        changed.pages.get_mut(&id).unwrap().title = "Failed".into();
        assert!(stale.save(&initial, &changed, None).is_err());
        assert!(stale.save_version(&initial.pages[&id], "Stale").is_err());
        assert!(store.versions(id)?.is_empty());
        Ok(())
    }
}
