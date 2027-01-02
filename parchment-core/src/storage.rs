use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    database::Collection,
    model::{
        Attachment, Block, BlockKind, BookmarkMetadata, Id, Page, PreviousBookmark, SharedMap,
        Workspace,
    },
    security::{self, Credentials},
};

mod chat;
pub use chat::ChatThread;
mod files;
#[cfg(windows)]
pub use files::restrict_directory;
pub use files::{file_identity, single_file_identity};
mod history;
pub use history::Version;
mod lan;
pub use lan::LanJournal;
mod library;
mod media;
pub use media::Media;
mod protection;
mod record_files;
mod reminders;
mod title_search;
mod tracking;
mod validated;
mod widget_media;
mod writer;
pub use validated::{Revision, ValidatedWorkspace};
pub use writer::{SaveReceipt, SnapshotData};

const SCHEMA_VERSION: i32 = 8;
const APPLICATION_ID: i32 = 0x4c46_4e54;

// Keep the preview with the block, separate from editable rich-text runs.
// Only human-readable card fields and the URL belong in full-text search.
#[derive(Serialize, Deserialize)]
struct BlockContent<T> {
    #[serde(flatten)]
    text: T,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    embedded_blocks: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background: Option<crate::model::TextColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callout_icon: Option<Arc<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<Box<crate::widgets::progress::Source>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    folded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reminder: Option<crate::database::Schedule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    widget: Option<Arc<crate::widgets::Widget>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    secondary: Option<Arc<Attachment>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bookmark: Option<Arc<BookmarkMetadata>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_bookmark: Option<Arc<PreviousBookmark>>,
}

pub fn searchable_text(block: &Block) -> String {
    let text = block.text.plain();
    if let Some(state) = &block.widget {
        return [
            Some(state.search_text()),
            Some(text),
            block.attachment.as_ref().map(|f| f.name.clone()),
            block.secondary.as_ref().map(|f| f.name.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    }
    if let Some(file) = &block.attachment {
        return format!("{}\n{text}", file.name);
    }
    // A previous preview belongs to a different URL and is display-only.
    let Some(card) = block
        .bookmark
        .as_ref()
        .filter(|card| crate::bookmarks::matches(block, &card.url))
    else {
        return text;
    };
    [
        card.title.as_deref(),
        card.site_name.as_deref(),
        card.description.as_deref(),
        card.image.as_ref().and_then(|image| image.alt.as_deref()),
        Some(text.as_str()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
}

pub struct Store {
    connection: Connection,
    media: media::Source,
    path: PathBuf,
    revision: i64,
    lan_epoch: u64,
    titles: title_search::Cache,
    credentials: Option<Credentials>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub page: Id,
    pub block: Option<Id>,
    pub property: Option<Id>,
    pub preview: String,
}

pub const SEARCH_LIMIT: usize = 100;

/// Quote user input as literal prefixes for both persisted and temporary FTS indexes.
pub fn search_terms(query: &str) -> String {
    query
        .split_whitespace()
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Store {
    /// An independent reminder process must never create a database, change
    /// the journal mode or advance the workspace revision.
    /// Only a borrowed reminder projection is exposed to the worker. Never
    /// return it as a workspace that could be edited and saved back to disk.
    pub fn read_changed<T>(
        path: &Path,
        previous: Option<i64>,
        project: impl FnOnce(&Workspace) -> T,
    ) -> Result<Option<(i64, T)>> {
        security::initialize()?;
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_millis(500))?;
        let tx = db.transaction()?;
        check_identity(&tx)?;
        let revision: i64 = tx.query_row(
            "SELECT revision FROM workspace WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        if Some(revision) == previous {
            return Ok(None);
        }
        Ok(Some((revision, reminders::read(&tx, project)?)))
    }

    pub fn open(path: &Path) -> Result<(Self, Workspace, Option<Id>)> {
        Self::open_with_key(path, None)
    }

    pub fn open_with_key(
        path: &Path,
        credentials: Option<Credentials>,
    ) -> Result<(Self, Workspace, Option<Id>)> {
        // Unlocking a missing or truncated workspace must never initialize it.
        let create = credentials.is_none();
        Self::open_workspace(path, credentials, create)
    }

    fn open_workspace(
        path: &Path,
        credentials: Option<Credentials>,
        create: bool,
    ) -> Result<(Self, Workspace, Option<Id>)> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        if create {
            fs::create_dir_all(destination_parent(path))?;
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let mut connection = protection::connect(path, flags, credentials.as_ref())?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version == 0 && create {
            let tables: i64 =
                tx.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
            ensure!(tables == 0, "This file is not a Parchment workspace");
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        } else {
            check_identity(&tx)?;
        }
        tx.commit()?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;

        // All rows and the revision must come from the same read snapshot.
        let tx = connection.transaction()?;
        let (revision, last_page): (i64, Option<String>) = tx.query_row(
            "SELECT revision, last_page FROM workspace WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let media = media::Source::new(path, credentials.clone(), revision)?;
        let workspace = read_workspace(&tx, Some(&media))?;
        tx.commit()?;
        let last_page = last_page.map(|id| Id::parse_str(&id)).transpose()?;
        Ok((
            Self {
                connection,
                media,
                path: path.to_path_buf(),
                revision,
                lan_epoch: lan::new_epoch(),
                titles: Default::default(),
                credentials,
            },
            workspace,
            last_page,
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn save(
        &mut self,
        previous: &Workspace,
        current: &Workspace,
        last_page: Option<Id>,
    ) -> Result<()> {
        self.save_with_session(previous, current, last_page, None)
    }

    pub fn tab_session(&self) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT data FROM tab_session WHERE singleton=1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn save_with_session(
        &mut self,
        previous: &Workspace,
        current: &Workspace,
        last_page: Option<Id>,
        session: Option<&str>,
    ) -> Result<()> {
        self.save_revision(
            previous,
            Revision::Pending(current),
            last_page,
            session,
            None,
        )
    }

    fn save_revision(
        &mut self,
        previous: &Workspace,
        revision: Revision<'_>,
        last_page: Option<Id>,
        session: Option<&str>,
        peer_state: Option<(lan::Update<'_>, &[u8])>,
    ) -> Result<()> {
        let current = revision.workspace();
        // Navigation alone only writes session state. The equality check
        // also catches any as-yet unreported edit in this same UI pass.
        // A sync capture can advance the journal without changing the
        // workspace. The identical saved document needs no validation, diff
        // or page history. Keep the revision check and atomic journal write.
        let metadata_only = (session.is_some() && previous == current)
            || (peer_state.is_some() && std::ptr::eq(previous, current));
        if !metadata_only && matches!(revision, Revision::Pending(_)) {
            current.validate()?;
        }
        let tx = writer::begin(&mut self.connection, self.revision, last_page, session)?;
        if metadata_only && peer_state.is_none() {
            lan::advance_session(&tx, self.revision)?;
        }

        if !metadata_only {
            let PageChanges { changes, deleted } = PageChanges::between(previous, current);
            if !changes.is_empty() || !deleted.is_empty() {
                save_pages(&tx, &self.media, &changes)?;
                history::capture_changes(&tx, &changes, chrono::Utc::now().timestamp_millis())?;
                save_blocks(&tx, &self.media, &changes, &deleted)?;
            }
            save_collections(&tx, &self.media, previous, current)?;
            library::save(&tx, &self.media, &previous.library, &current.library)?;
            for page in deleted {
                if page.cover.is_some() {
                    self.media.preserve(media::Location::Cover(page.id))?;
                }
                tx.prepare_cached("DELETE FROM pages WHERE id=?1")?
                    .execute([page.id.to_string()])?;
            }
        }
        if let Some((base, settings)) = peer_state {
            base.write(&tx)?;
            lan::write(&tx, "settings", settings)?;
        }
        self.media.commit(tx, self.revision + 1)?;
        self.revision += 1;
        if peer_state.is_some() {
            self.lan_epoch = lan::new_epoch();
        }
        Ok(())
    }

    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        self.search_visible(query, |_| true)
    }

    pub(crate) fn search_visible(
        &self,
        query: &str,
        visible: impl Fn(&Id) -> bool,
    ) -> Result<Vec<SearchHit>> {
        self.search_filtered(query, true, true, |page, _| visible(&page))
    }

    /// Apply both page and block constraints before counting results. Otherwise
    /// titles outside the requested scope could exhaust the entire hit budget.
    pub fn search_filtered(
        &self,
        query: &str,
        titles: bool,
        blocks: bool,
        accepts: impl Fn(Id, Option<Id>) -> bool,
    ) -> Result<Vec<SearchHit>> {
        let terms = search_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut results = if titles {
            self.titles
                .find(&self.connection, query, &terms, SEARCH_LIMIT, &|page| {
                    accepts(*page, None)
                })?
        } else {
            Vec::new()
        };
        if !blocks || results.len() == SEARCH_LIMIT {
            return Ok(results);
        }
        // Body, bookmark and attachment hits retain FTS5 prefix semantics.
        let mut statement = self.connection.prepare(
            "SELECT blocks.page, blocks.id, snippet(block_search, 0, '', '', '…', 16)
             FROM block_search JOIN blocks ON blocks.rowid = block_search.rowid
                  JOIN pages ON pages.id = blocks.page
             WHERE block_search MATCH ?1 AND pages.trashed = 0
             ORDER BY block_search.rank",
        )?;
        let mut rows = statement.query([terms])?;
        while let Some(row) = rows.next()? {
            let page = Id::parse_str(row.get_ref(0)?.as_str()?)?;
            let block = Id::parse_str(row.get_ref(1)?.as_str()?)?;
            if !accepts(page, Some(block)) {
                continue;
            }
            results.push(SearchHit {
                page,
                block: Some(block),
                property: None,
                preview: row.get(2)?,
            });
            if results.len() == SEARCH_LIMIT {
                break;
            }
        }
        Ok(results)
    }

    pub fn backup_to(&self, destination: &Path) -> Result<()> {
        copy_database(
            &self.connection,
            destination,
            self.credentials.as_ref(),
            None,
        )
    }

    pub fn save_copy(
        workspace: &Workspace,
        last_page: Option<Id>,
        destination: &Path,
        session: Option<&str>,
    ) -> Result<()> {
        Self::save_copy_with_key(destination, workspace, last_page, session, None)
    }

    pub fn save_copy_with_key(
        destination: &Path,
        workspace: &Workspace,
        last_page: Option<Id>,
        session: Option<&str>,
        credentials: Option<Credentials>,
    ) -> Result<()> {
        Self::create_file(
            destination,
            workspace,
            last_page,
            session,
            credentials,
            None,
        )
    }

    fn create_file(
        destination: &Path,
        workspace: &Workspace,
        last_page: Option<Id>,
        session: Option<&str>,
        credentials: Option<Credentials>,
        device: Option<lan::Device<'_>>,
    ) -> Result<()> {
        let directory = protection::private_directory(destination_parent(destination))?;
        let (mut store, empty, _) = Self::open_workspace(
            &directory.path().join("workspace.sqlite3"),
            credentials,
            true,
        )?;
        store.save_with_session(&empty, workspace, last_page, session)?;
        copy_database(
            &store.connection,
            destination,
            store.credentials.as_ref(),
            device,
        )
    }

    /// Validate the backup before creating a new workspace beside it or elsewhere.
    pub fn restore_to(source: &Path, destination: &Path) -> Result<()> {
        Self::restore_with_key(source, destination, None)
    }

    pub fn restore_with_key(
        source: &Path,
        destination: &Path,
        credentials: Option<Credentials>,
    ) -> Result<()> {
        let mut source = protection::connect(
            source,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            credentials.as_ref(),
        )?;
        let snapshot = source.transaction()?;
        verify_snapshot(&snapshot)?;
        copy_database(&snapshot, destination, credentials.as_ref(), None)
    }
}

fn check_identity(connection: &Connection) -> Result<()> {
    let id: i32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    ensure!(
        id == APPLICATION_ID,
        "This file is not a Parchment workspace"
    );
    let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        version == SCHEMA_VERSION,
        "Unsupported workspace format {version}. This Parchment version expects format {SCHEMA_VERSION}"
    );
    // The pre-release schema can change without a version bump. Validate
    // the required layout before any write or journal-mode change.
    connection
        .prepare_cached(
            "SELECT header, message_count, pages.mind_map FROM chat_threads, pages LIMIT 0",
        )
        .context(
            "Unsupported workspace format. This build needs the current development schema.",
        )?;
    Ok(())
}

fn verify_snapshot(db: &Connection) -> Result<()> {
    check_identity(db)?;
    let check: String = db.pragma_query_value(None, "quick_check", |row| row.get(0))?;
    ensure!(check == "ok", "Workspace integrity check failed: {check}");
    read_workspace(db, None)?;
    Ok(())
}

fn copy_database(
    source: &Connection,
    destination: &Path,
    credentials: Option<&Credentials>,
    device: Option<lan::Device<'_>>,
) -> Result<()> {
    let parent = destination_parent(destination);
    // Keep the intermediate snapshot and any journals private until this
    // file's device credentials and sync baseline have been removed.
    let directory = protection::private_directory(parent)?;
    let temporary = tempfile::NamedTempFile::new_in(directory.path())?;
    // SQLite's backup API is only used for like-for-like copies. In particular,
    // SQLCipher requires the destination to be keyed before copying any pages.
    let mut target = protection::connect(
        temporary.path(),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
        credentials,
    )?;
    let backup = rusqlite::backup::Backup::new(source, &mut target)?;
    backup.run_to_completion(128, Duration::from_millis(5), None)?;
    drop(backup);
    lan::prepare_copy(&mut target, device)?;
    target.close().map_err(|(_, error)| error)?;
    protection::check_sidecars(temporary.path())?;
    temporary.as_file().sync_all()?;
    protection::verify_header(temporary.path(), credentials)?;
    protection::check_sidecars(destination)?;
    temporary
        .persist_noclobber(destination)
        .with_context(|| format!("Could not create {}", destination.display()))?;
    // Persist the directory entry as well as the SQLite contents.
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn destination_parent(destination: &Path) -> &Path {
    destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// Build the save plan once. Navigation and lock changes must not create a
// history snapshot, and a title edit must not scan the block tree again.
struct PageChange<'a> {
    page: &'a Page,
    old: Option<&'a Page>,
    metadata: bool,
    blocks: bool,
    edited: bool,
}

#[derive(Default)]
struct PageChanges<'a> {
    changes: Vec<PageChange<'a>>,
    deleted: Vec<&'a Page>,
}

impl<'a> PageChanges<'a> {
    fn between(previous: &'a Workspace, current: &'a Workspace) -> Self {
        let mut plan = Self::default();
        previous
            .pages
            .visit_unshared(&current.pages, |_, old, new| {
                let Some(page) = new else {
                    if let Some(removed) = old {
                        plan.deleted.push(removed);
                    }
                    return;
                };
                let header = old.is_none_or(|p| {
                    p.title != page.title
                        || p.icon != page.icon
                        || p.cover != page.cover
                        || p.mind_map != page.mind_map
                });
                let metadata = header
                    || old.is_some_and(|p| {
                        p.trashed != page.trashed
                            || p.wide != page.wide
                            || p.position != page.position
                    });
                let blocks = old.is_none_or(|p| p.blocks != page.blocks);
                let flags = old.is_some_and(|p| p.locked != page.locked || p.parent != page.parent);
                if metadata || blocks || flags {
                    plan.changes.push(PageChange {
                        page,
                        old,
                        metadata,
                        blocks,
                        edited: header || blocks,
                    });
                }
            });
        plan
    }
}

fn save_pages(
    connection: &Connection,
    media: &media::Source,
    changes: &[PageChange<'_>],
) -> Result<()> {
    for change in changes.iter().filter(|c| c.metadata) {
        let page = change.page;
        let key = page.id.to_string();
        let prior = change.old.and_then(|p| p.cover.as_ref());
        let changed = prior != page.cover.as_ref();
        if changed && prior.is_some() {
            media.preserve(media::Location::Cover(page.id))?;
        }
        connection
            .prepare_cached(
                "INSERT INTO pages VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(id) DO UPDATE
             SET title=excluded.title, trashed=excluded.trashed, wide=excluded.wide,
                 icon=excluded.icon, position=excluded.position, mind_map=excluded.mind_map",
            )?
            .execute(params![
                key,
                page.title,
                page.trashed,
                page.wide,
                page.icon.as_deref(),
                page.position,
                page.mind_map
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?
            ])?;
        if changed {
            if let Some(cover) = &page.cover {
                connection
                    .prepare_cached("INSERT OR REPLACE INTO page_covers VALUES (?1,?2)")?
                    .execute(params![key, cover.load()?.as_ref()])?;
            } else {
                connection
                    .prepare_cached("DELETE FROM page_covers WHERE page=?1")?
                    .execute([key])?;
            }
        }
    }
    // All page rows must exist before inserting parent references.
    for change in changes {
        let page = change.page;
        if page.parent != change.old.and_then(|p| p.parent) {
            save_parent(connection, page)?;
        }
        if page.locked == change.old.is_some_and(|p| p.locked) {
            continue;
        }
        if page.locked {
            connection
                .prepare_cached("INSERT INTO page_locks (page) VALUES (?1)")?
                .execute([page.id.to_string()])?;
        } else {
            connection
                .prepare_cached("DELETE FROM page_locks WHERE page=?1")?
                .execute([page.id.to_string()])?;
        }
    }
    Ok(())
}

fn save_parent(connection: &Connection, page: &Page) -> Result<()> {
    if let Some(parent) = page.parent {
        connection
            .prepare_cached(
                "INSERT INTO page_parents (child, parent) VALUES (?1, ?2)
             ON CONFLICT(child) DO UPDATE SET parent=excluded.parent",
            )?
            .execute(params![page.id.to_string(), parent.to_string()])?;
    } else {
        connection
            .prepare_cached("DELETE FROM page_parents WHERE child=?1")?
            .execute([page.id.to_string()])?;
    }
    Ok(())
}

fn save_blocks(
    db: &Connection,
    source: &media::Source,
    changes: &[PageChange<'_>],
    deleted: &[&Page],
) -> Result<()> {
    // Only blocks displaced from their old slot need an ID lookup. A move
    // can cross pages, even out of a page being deleted in the same edit.
    let bodies = changes.iter().filter(|c| c.blocks);
    let mut displaced = BTreeMap::new();
    for page in deleted {
        displaced.extend(page.blocks.iter().map(|block| (block.id, block)));
    }
    for change in bodies.clone() {
        if let Some(old) = change.old {
            for (i, block) in old.blocks.iter().enumerate() {
                if change
                    .page
                    .blocks
                    .get(i)
                    .is_none_or(|new| new.id != block.id)
                {
                    displaced.insert(block.id, block);
                }
            }
        }
    }
    for change in bodies {
        let page = change.page.id.to_string();
        for (position, block) in change.page.blocks.iter().enumerate() {
            let same_slot = change
                .old
                .and_then(|p| p.blocks.get(position))
                .filter(|b| b.id == block.id);
            if same_slot == Some(block) {
                continue;
            }
            let previous = same_slot.or_else(|| displaced.remove(&block.id));
            let id = block.id.to_string();
            if previous == Some(block) {
                db.prepare_cached("UPDATE blocks SET page=?2, position=?3 WHERE id=?1")?
                    .execute(params![id, page, position as i64])?;
                continue;
            }
            let (metadata, media) = widget_media::split(block)?;
            db.prepare_cached(
                "INSERT INTO blocks VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET page=excluded.page, position=excluded.position,
                    depth=excluded.depth, kind=excluded.kind, rich_text=excluded.rich_text,
                    plain_text=excluded.plain_text",
            )?
            .execute(params![
                id,
                page,
                position as i64,
                block.depth,
                serde_json::to_string(&block.kind)?,
                serde_json::to_string(&BlockContent {
                    text: &block.text,
                    embedded_blocks: block.embedded_blocks.clone(),
                    background: block.background,
                    callout_icon: block.callout_icon.clone(),
                    progress: block.progress.clone(),
                    folded: block.folded,
                    reminder: block.reminder,
                    widget: metadata.widget.clone(),
                    secondary: metadata.secondary.clone(),
                    bookmark: block.bookmark.clone(),
                    previous_bookmark: block.previous_bookmark.clone(),
                })?,
                searchable_text(block)
            ])?;
            if previous.and_then(|b| b.attachment.as_ref()) != block.attachment.as_ref() {
                if previous.is_some_and(|b| b.attachment.is_some()) {
                    source.preserve(media::Location::Block(block.id))?;
                }
                save_attachment(db, block.id, block.attachment.as_deref())?;
            }
            widget_media::save(db, source, block.id, previous, media)?;
        }
    }
    for (id, old) in displaced {
        widget_media::retain(source, old)?;
        db.prepare_cached("DELETE FROM blocks WHERE id=?1")?
            .execute([id.to_string()])?;
    }
    Ok(())
}

fn read_page_parents(connection: &Connection, workspace: &mut Workspace) -> Result<()> {
    let mut statement = connection.prepare("SELECT child, parent FROM page_parents")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let child = Id::parse_str(row.get_ref(0)?.as_str()?)?;
        let page = workspace
            .pages
            .get_mut(&child)
            .context("Child page is missing")?;
        page.parent = Some(Id::parse_str(row.get_ref(1)?.as_str()?)?);
    }
    Ok(())
}

// Attachment data stays out of rich_text and the search index.
fn save_attachment(connection: &Connection, id: Id, file: Option<&Attachment>) -> Result<()> {
    if let Some(file) = file {
        connection.execute(
            "INSERT INTO block_attachments (block, name, data) VALUES (?1, ?2, ?3)
             ON CONFLICT(block) DO UPDATE SET name=excluded.name, data=excluded.data",
            params![id.to_string(), file.name, file.bytes.load()?.as_ref()],
        )?;
    } else {
        connection.execute(
            "DELETE FROM block_attachments WHERE block=?1",
            [id.to_string()],
        )?;
    }
    Ok(())
}

fn save_collections(
    connection: &Connection,
    media: &media::Source,
    previous: &Workspace,
    current: &Workspace,
) -> Result<()> {
    for id in previous
        .collections
        .keys()
        .filter(|id| !current.collections.contains_key(id))
    {
        for (row, values) in &previous.collections[id].records {
            record_files::retain(media, *row, values)?;
        }
        connection.execute("DELETE FROM collections WHERE id=?1", [id.to_string()])?;
    }
    // A page can move between collections. Remove its old row and retain
    // any attached files before inserting it under the new collection.
    let mut writes = BTreeMap::new();
    for (id, old) in &previous.collections {
        let Some(new) = current.collections.get(id) else {
            continue;
        };
        let mut removed = Vec::new();
        let mut changed = Vec::new();
        old.records
            .differences(&new.records, |page, before, after| {
                if let Some(values) = after {
                    changed.push((page, before, values));
                } else if let Some(values) = before {
                    removed.push((page, values));
                }
            });
        if !changed.is_empty() {
            writes.insert(*id, changed);
        }
        for (page, values) in removed {
            record_files::retain(media, page, values)?;
            connection
                .prepare_cached("DELETE FROM records WHERE page=?1")?
                .execute([page.to_string()])?;
        }
    }
    for (id, collection) in &current.collections {
        let previous = previous.collections.get(id);
        let key = id.to_string();
        if previous.is_none_or(|old| {
            old.name != collection.name
                || old.icon != collection.icon
                || old.parent != collection.parent
                || old.position != collection.position
        }) {
            connection.execute(
                "INSERT INTO collections (id, name, icon, parent, position) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name, icon=excluded.icon,
                 parent=excluded.parent, position=excluded.position",
                params![key, collection.name, collection.icon.as_deref(), collection.parent.map(|id| id.to_string()),
                    collection.position],
            )?;
        }
        if previous.is_none_or(|old| old.properties != collection.properties) {
            connection.execute("DELETE FROM properties WHERE collection=?1", [&key])?;
            for (index, property) in collection.properties.iter().enumerate() {
                connection
                    .prepare_cached("INSERT INTO properties VALUES (?1, ?2, ?3, ?4)")?
                    .execute(params![
                        property.id.to_string(),
                        key,
                        index as i64,
                        serde_json::to_string(property)?
                    ])?;
            }
        }
        if previous.is_none_or(|old| old.views != collection.views) {
            connection.execute("DELETE FROM views WHERE collection=?1", [&key])?;
            for (index, view) in collection.views.iter().enumerate() {
                connection
                    .prepare_cached("INSERT INTO views VALUES (?1, ?2, ?3, ?4)")?
                    .execute(params![
                        view.id.to_string(),
                        key,
                        index as i64,
                        serde_json::to_string(view)?
                    ])?;
            }
        }
        if previous.is_none() {
            for (&page, values) in &collection.records {
                record_files::save(connection, media, page, &key, None, values)?;
            }
        } else if let Some(changed) = writes.remove(id) {
            for (page, old, values) in changed {
                record_files::save(connection, media, page, &key, old, values)?;
            }
        }
    }
    tracking::save(connection, previous, current)
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Workspace(Option<&'a media::Source>),
    Reminders,
}

fn page_headers(connection: &Connection, scope: Scope<'_>) -> Result<SharedMap<Page>> {
    let mut pages = SharedMap::default();
    let mut statement = connection.prepare(match scope {
        Scope::Workspace(_) => {
            "SELECT id, title, trashed, wide, icon, position, mind_map FROM pages"
        }
        Scope::Reminders => "SELECT id, title, trashed, 0, NULL, 0, NULL FROM pages",
    })?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
        pages.insert(
            id,
            Page {
                id,
                parent: None,
                title: row.get(1)?,
                trashed: row.get(2)?,
                wide: row.get(3)?,
                locked: false,
                icon: row.get(4)?,
                cover: None,
                position: row.get(5)?,
                mind_map: row
                    .get_ref(6)?
                    .as_str_or_null()?
                    .map(serde_json::from_str)
                    .transpose()?,
                blocks: Default::default(),
            },
        );
    }
    if let Scope::Workspace(source) = scope {
        let mut covers = connection.prepare(if source.is_some() {
            "SELECT page, length(data) FROM page_covers"
        } else {
            "SELECT page, data FROM page_covers"
        })?;
        let mut rows = covers.query([])?;
        while let Some(row) = rows.next()? {
            let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
            let page = pages.get_mut(&id).context("Unowned page cover")?;
            page.cover = Some(Media::column(row, 1, source, media::Location::Cover(id))?);
        }
    }
    Ok(pages)
}

fn read_workspace(connection: &Connection, source: Option<&media::Source>) -> Result<Workspace> {
    let mut workspace = Workspace {
        pages: page_headers(connection, Scope::Workspace(source))?,
        ..Default::default()
    };
    {
        let mut locks = connection.prepare("SELECT page FROM page_locks")?;
        for id in locks.query_map([], |row| row.get::<_, String>(0))? {
            workspace
                .pages
                .get_mut(&Id::parse_str(&id?)?)
                .context("Locked page is missing")?
                .locked = true;
        }
    }
    let mut media = widget_media::read(connection, source)?;
    let mut statement = connection.prepare(if source.is_some() {
        "SELECT id, page, depth, kind, rich_text, name, length(data)
             FROM blocks LEFT JOIN block_attachments ON block = id ORDER BY page, position"
    } else {
        "SELECT id, page, depth, kind, rich_text, name, data
             FROM blocks LEFT JOIN block_attachments ON block = id ORDER BY page, position"
    })?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let page = Id::parse_str(row.get_ref(1)?.as_str()?)?;
        let content: BlockContent<_> = serde_json::from_str(row.get_ref(4)?.as_str()?)?;
        let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
        let mut block = Block {
            id,
            depth: row.get(2)?,
            kind: serde_json::from_str(row.get_ref(3)?.as_str()?)?,
            text: content.text,
            embedded_blocks: content.embedded_blocks,
            background: content.background,
            callout_icon: content.callout_icon,
            progress: content.progress,
            folded: content.folded,
            reminder: content.reminder,
            attachment: if let Some(name) = row.get(5)? {
                Some(Arc::new(Attachment {
                    name,
                    bytes: Media::column(row, 6, source, media::Location::Block(id))?,
                }))
            } else {
                None
            },
            bookmark: content.bookmark,
            widget: content.widget,
            secondary: content.secondary,
            previous_bookmark: content.previous_bookmark,
        };
        let mut files = media.remove(&block.id).unwrap_or_default();
        widget_media::restore(&mut block, false, &mut files)?;
        ensure!(files.is_empty(), "Unknown attachment in block");
        workspace
            .pages
            .get_mut(&page)
            .context("Block has no page")?
            .blocks
            .push(block);
    }
    ensure!(media.is_empty(), "Unowned block attachment");
    read_page_parents(connection, &mut workspace)?;
    workspace.collections = read_collections(connection, Scope::Workspace(source))?;
    workspace.library = library::read(connection, source)?;
    workspace.validate()?;
    Ok(workspace)
}

// Scan each table once. The properties and views tables have no index on
// collection, so querying them independently for each database is quadratic.
fn read_collections(connection: &Connection, scope: Scope<'_>) -> Result<SharedMap<Collection>> {
    let mut collections = SharedMap::default();
    let mut statement = connection.prepare(match scope {
        Scope::Workspace(_) => "SELECT id, name, icon, parent, position FROM collections",
        Scope::Reminders => "SELECT id, name, NULL, NULL, 0 FROM collections",
    })?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
        collections.insert(
            id,
            Collection {
                id,
                name: row.get(1)?,
                icon: row.get(2)?,
                parent: row
                    .get_ref(3)?
                    .as_str_or_null()?
                    .map(Id::parse_str)
                    .transpose()?,
                position: row.get(4)?,
                properties: Vec::new(),
                views: Vec::new(),
                records: Default::default(),
                tracking: Default::default(),
            },
        );
    }
    let mut statement = connection.prepare(match scope {
        Scope::Workspace(_) => {
            "SELECT collection, data FROM properties ORDER BY collection, position"
        }
        Scope::Reminders => {
            "SELECT collection, data FROM properties
            WHERE json_extract(data, '$.kind')='Date' ORDER BY collection, position"
        }
    })?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        collection_for(&mut collections, row)?
            .properties
            .push(serde_json::from_str(row.get_ref(1)?.as_str()?)?);
    }
    let Scope::Workspace(source) = scope else {
        return Ok(collections);
    };
    let mut statement =
        connection.prepare("SELECT collection, data FROM views ORDER BY collection, position")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        collection_for(&mut collections, row)?
            .views
            .push(serde_json::from_str(row.get_ref(1)?.as_str()?)?);
    }
    tracking::read(connection, &mut collections)?;
    let mut files = record_files::read(connection, source)?;
    let mut statement =
        connection.prepare("SELECT collection, page, property_values FROM records")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let page = Id::parse_str(row.get_ref(1)?.as_str()?)?;
        let values = record_files::load(&mut files, page, row.get_ref(2)?.as_str()?)?;
        collection_for(&mut collections, row)?
            .records
            .insert(page, values);
    }
    ensure!(files.is_empty(), "Unowned property files");
    Ok(collections)
}

fn collection_for<'a>(
    collections: &'a mut SharedMap<Collection>,
    row: &rusqlite::Row<'_>,
) -> Result<&'a mut Collection> {
    let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
    collections.get_mut(&id).context("Database is missing")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::{
            Calculation, Field, Filter, FilterMode, Layout, Operator, PropertyKind, Value,
            computed::{ComputedValues, Rollup, RollupOperation},
            formula::Formula,
        },
        model::RichText,
    };

    #[test]
    fn session_only_save_persists_navigation_and_preserves_conflict_checks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("navigation.sqlite3");
        let (mut first, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let page = w.add_page("Start", None);
        let last = w.add_page("Last", None);
        first.save(&empty, &w, Some(page))?;
        let (mut stale, _, _) = Store::open(&path)?;
        first.save_with_session(&w, &w, Some(last), Some("[]"))?;
        assert!(
            stale
                .save_with_session(&w, &w, Some(page), Some("{}"))
                .is_err()
        );
        let (mut db, roundtrip, recent) = Store::open(&path)?;
        assert_eq!(roundtrip, w);
        assert_eq!(recent, Some(last));
        assert_eq!(db.tab_session()?.as_deref(), Some("[]"));
        let mut edited = w.clone();
        edited.pages.get_mut(&last).unwrap().title = "After".into();
        db.save_with_session(&w, &edited, Some(page), Some("{}"))?;
        assert_eq!(Store::open(&path)?.1, edited);
        Ok(())
    }

    #[test]
    fn page_plan_handles_mixed_changes_and_detached_equal_pages() {
        let mut before = Workspace::default();
        let removed = before.add_page("Removed", None);
        let edited = before.add_page("Edited", None);
        let equal = before.add_page("Unchanged", None);
        let mut after = before.clone();
        after.pages.remove(&removed);
        after.pages.get_mut(&edited).unwrap().title = "Updated".into();
        after.pages.insert(equal, before.pages[&equal].clone());
        let added = after.add_page("Added", None);

        let plan = PageChanges::between(&before, &after);
        assert_eq!(plan.deleted, [&before.pages[&removed]]);
        assert_eq!(plan.changes.len(), 2);
        assert!(
            plan.changes
                .iter()
                .any(|c| c.page.id == added && c.old.is_none())
        );
        assert!(
            plan.changes
                .iter()
                .any(|c| c.page.id == edited && c.old == Some(&before.pages[&edited]))
        );
    }

    #[test]
    fn page_changes_distinguish_content_metadata_and_navigation() {
        let mut before = Workspace::default();
        for _ in 0..512 {
            before.add_page("Untouched", None);
        }
        let id = before.add_page("Selected", None);
        let mut after = before.clone();
        assert!(PageChanges::between(&before, &after).changes.is_empty());
        after.pages.get_mut(&id).unwrap().locked = true;
        let changes = PageChanges::between(&before, &after).changes;
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].edited && !changes[0].metadata && !changes[0].blocks);
        after.pages.get_mut(&id).unwrap().wide = true;
        let changes = PageChanges::between(&before, &after).changes;
        assert!(changes[0].metadata && !changes[0].edited);
        after.pages.get_mut(&id).unwrap().title = "Renamed".into();
        let changes = PageChanges::between(&before, &after).changes;
        assert!(changes[0].edited && !changes[0].blocks);
        let mut after = before.clone();
        after.pages.get_mut(&id).unwrap().blocks[0].text = RichText::from_plain("One change");
        let changes = PageChanges::between(&before, &after).changes;
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].page.id, id);
        assert!(changes[0].edited && changes[0].blocks && !changes[0].metadata);
    }

    #[test]
    fn moving_blocks_out_of_deleted_page_preserves_content_and_files() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("moves.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut before = Workspace::default();
        let source = before.add_page("Source", None);
        let target = before.add_page("Target", None);
        let blocks = &mut before.pages.get_mut(&source).unwrap().blocks;
        blocks[0].text = RichText::from_plain("Discard");
        let mut file = Block::of(BlockKind::File);
        file.attachment = Some(Arc::new(Attachment {
            name: "Shuttle.pdf".into(),
            bytes: (&b"payload"[..]).into(),
        }));
        let moved = file.id;
        blocks.push(file);
        store.save(&empty, &before, None)?;
        store.connection.execute_batch(
            "CREATE TEMP TRIGGER no_content_rewrite BEFORE UPDATE OF rich_text ON blocks
             BEGIN SELECT RAISE(ABORT, 'Unexpected content rewrite'); END;
             CREATE TEMP TRIGGER no_file_rewrite BEFORE UPDATE ON block_attachments
             BEGIN SELECT RAISE(ABORT, 'Unexpected file rewrite'); END;",
        )?;
        let mut after = before.clone();
        let mut source_page = after.pages.remove(&source).unwrap();
        let blocks = &mut after.pages.get_mut(&target).unwrap().blocks;
        blocks.insert(0, source_page.blocks.pop().unwrap());
        store.save(&before, &after, Some(target))?;
        assert!(store.search("Discard")?.is_empty());
        let hit = &store.search("Shuttle")?[0];
        assert_eq!((hit.page, hit.block), (target, Some(moved)));
        assert_eq!(Store::open(&path)?.1, after);
        assert_eq!(store.versions(target)?.len(), 1);
        Ok(())
    }

    #[test]
    fn bulk_read_preserves_each_databases_order_records_and_tracking() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("collections.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut workspace = Workspace::default();
        for n in 0..32 {
            let mut db = Collection::new(format!("Collection {n}"));
            let field = db.add_property(format!("Price {n}"), PropertyKind::Number);
            db.add_view(format!("Items {n}"), Layout::List);
            if n % 2 == 0 {
                db.views.reverse();
                db.properties.reverse();
            }
            if n % 3 != 0 {
                let id = db.add_record(&mut workspace.pages, "Record");
                db.records
                    .get_mut(&id)
                    .unwrap()
                    .insert(field, Value::Number(n as f64));
            }
            workspace.collections.insert(db.id, db);
        }
        store.save(&empty, &workspace, None)?;
        assert_eq!(Store::open(&path)?.1, workspace);
        Ok(())
    }

    #[test]
    fn lock_and_inline_styles_survive_reopen_and_unlock() -> Result<()> {
        use crate::model::{Marks, TextColor};
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("styles.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut workspace = empty.clone();
        let id = workspace.add_page("Styles", None);
        let page = workspace.pages.get_mut(&id).unwrap();
        page.locked = true;
        page.blocks[0].text = RichText::with_marks(
            "Hello",
            Marks {
                underline: true,
                color: Some(TextColor::Purple),
                highlight: Some(TextColor::Green),
                ..Default::default()
            },
        );
        store.save(&empty, &workspace, Some(id))?;
        drop(store);
        let (mut store, locked, _) = Store::open(&path)?;
        assert_eq!(locked, workspace);
        workspace.pages.get_mut(&id).unwrap().locked = false;
        store.save(&locked, &workspace, Some(id))?;
        assert_eq!(Store::open(&path)?.1, workspace);
        Ok(())
    }

    #[test]
    fn removing_a_child_block_keeps_the_hierarchy_after_reopen() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("children.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut workspace = empty.clone();
        let parent = workspace.add_page("Folder", None);
        let child = workspace.add_page("Inside", Some(parent));
        let other = workspace.add_page("Linked", None);
        let blocks = &mut workspace.pages.get_mut(&parent).unwrap().blocks;
        blocks[0].kind = BlockKind::ChildPage { page: child };
        blocks.push(Block::of(BlockKind::PageLink { page: Some(other) }));
        store.save(&empty, &workspace, Some(child))?;
        drop(store);
        let (mut store, original, _) = Store::open(&path)?;
        assert_eq!(original, workspace);
        workspace.pages.get_mut(&parent).unwrap().remove_block(0);
        assert_eq!(workspace.parent(child), Some(parent));
        store.save(&original, &workspace, Some(child))?;
        let reopened = Store::open(&path)?.1;
        assert_eq!(reopened, workspace);
        assert!(workspace.set_parent(child, None));
        store.save(&reopened, &workspace, Some(child))?;
        assert_eq!(Store::open(&path)?.1, workspace);
        Ok(())
    }

    #[test]
    fn attachments_follow_blocks_through_search_edits_and_backup() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("notes.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut workspace = empty.clone();
        let page = workspace.add_page("Notes", None);
        store.save(&empty, &workspace, Some(page))?;
        assert_eq!(
            store
                .connection
                .query_row("SELECT count(*) FROM block_attachments", [], |r| r
                    .get::<_, i64>(0))?,
            0
        );

        let before = workspace.clone();
        let blocks = &mut workspace.pages.get_mut(&page).unwrap().blocks;
        let mut image = Block::of(BlockKind::Image { width: None });
        image.text = RichText::from_plain("Boston skyline");
        image.attachment = Some(Arc::new(Attachment {
            name: "panorama.png".into(),
            bytes: vec![0x89, 0x50, 0, 0xff].into(),
        }));
        let id = image.id;
        blocks.push(image);
        let mut file = Block::of(BlockKind::File);
        file.attachment = Some(Arc::new(Attachment {
            name: "itinerary.pdf".into(),
            bytes: (&b"privatecontents"[..]).into(),
        }));
        blocks.push(file);
        store.save(&before, &workspace, Some(page))?;
        assert_eq!(store.search("panorama sky")?[0].block, Some(id));
        assert_eq!(store.search("itinerary")?[0].page, page);
        assert!(store.search("privatecontents")?.is_empty());
        assert_eq!(Store::open(&path)?.1, workspace);

        store.connection.execute_batch(
            "CREATE TEMP TRIGGER reject_rewrite BEFORE UPDATE ON block_attachments
             BEGIN SELECT RAISE(ABORT, 'Unexpected file rewrite'); END;",
        )?;
        let before = workspace.clone();
        let blocks = &mut workspace.pages.get_mut(&page).unwrap().blocks;
        blocks[1].kind = BlockKind::Image { width: Some(320) };
        blocks[1].text = RichText::from_plain("Sunset");
        blocks.swap(0, 1);
        store.save(&before, &workspace, Some(page))?;
        store
            .connection
            .execute_batch("DROP TRIGGER reject_rewrite")?;
        assert!(store.search("skyline")?.is_empty());
        assert_eq!(store.search("sunset")?[0].block, Some(id));

        let backup = directory.path().join("backup.sqlite3");
        let restored = directory.path().join("restored.sqlite3");
        store.backup_to(&backup)?;
        Store::restore_to(&backup, &restored)?;
        assert_eq!(Store::open(&restored)?.1, workspace);

        let before = workspace.clone();
        let blocks = &mut workspace.pages.get_mut(&page).unwrap().blocks;
        blocks[2].attachment = Some(Arc::new(Attachment {
            name: "ticket.pdf".into(),
            bytes: vec![0, 10].into(),
        }));
        blocks.remove(0);
        store.save(&before, &workspace, Some(page))?;
        assert!(store.search("panorama")?.is_empty());
        assert!(store.search("itinerary")?.is_empty());
        assert_eq!(store.search("ticket")?[0].page, page);
        assert_eq!(Store::open(&path)?.1, workspace);

        let before = workspace.clone();
        workspace.pages.get_mut(&page).unwrap().blocks[1].attachment = None;
        store.save(&before, &workspace, Some(page))?;
        let count: i64 =
            store
                .connection
                .query_row("SELECT count(*) FROM block_attachments", [], |row| {
                    row.get(0)
                })?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[test]
    fn workspace_round_trip_indexes_replaces_and_restores() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("notes.sqlite3");
        let (mut store, mut workspace, _) = Store::open(&path)?;
        let empty = workspace.clone();
        let page = workspace.add_page("Projects", None);
        let child = workspace.add_page("A notebook", Some(page));
        let mut block = Block::of(BlockKind::Checklist { checked: true });
        block.text = RichText::from_plain("File the yearly receipt");
        let block_id = block.id;
        workspace.pages.get_mut(&child).unwrap().blocks.push(block);
        let mut collection = Collection::new("Projects");
        collection.add_property("Due", PropertyKind::Date);
        let estimate = collection.add_property("Estimate", PropertyKind::Number);
        let doubled = collection.add_property("Adjusted estimate", PropertyKind::Formula);
        collection.properties.last_mut().unwrap().formula =
            Some(Formula::parse("[Estimate] * 2", |_| Ok(estimate)).map_err(anyhow::Error::msg)?);
        let relation = collection.add_relation("Depends on", collection.id);
        let total = collection.add_property("Dependency estimate", PropertyKind::Rollup);
        collection.properties.last_mut().unwrap().rollup = Some(Rollup {
            relation,
            target: Some(doubled),
            operation: RollupOperation::Sum,
        });
        let draft = collection.add_record(&mut workspace.pages, "Draft");
        let publish = collection.add_record(&mut workspace.pages, "Publish");
        collection
            .records
            .get_mut(&draft)
            .unwrap()
            .insert(estimate, Value::Number(3.0));
        collection
            .records
            .get_mut(&publish)
            .unwrap()
            .insert(relation, Value::Relation(vec![draft]));
        collection.add_view("Calendar", Layout::Calendar);
        let calendar = collection.views.last_mut().unwrap();
        calendar.filter_mode = FilterMode::Any;
        calendar.filters.push(Filter {
            field: Field::Property(total),
            op: Operator::Greater,
            value: Some(Value::Number(4.0)),
        });
        calendar.calculations.insert(total, Calculation::Sum);
        let collection_id = collection.id;
        workspace.collections.insert(collection.id, collection);
        store.save(&empty, &workspace, Some(child))?;
        assert_eq!(store.search("year rec")?[0].block, Some(block_id));

        let (mut second, before, last_page) = Store::open(&path)?;
        assert_eq!(before, workspace);
        assert_eq!(last_page, Some(child));
        let projects = &before.collections[&collection_id];
        let computed =
            ComputedValues::for_collection(&before, collection_id, &before.hidden_pages());
        let rows = projects.rows(&before.pages, projects.views.last().unwrap(), &computed);
        assert_eq!(rows, [publish]);
        assert_eq!(
            projects.calculate(total, Calculation::Sum, &rows, &computed),
            Some(6.0)
        );
        workspace.pages.get_mut(&child).unwrap().blocks.pop();
        store.save(&before, &workspace, Some(page))?;
        assert!(store.search("receipt")?.is_empty());
        assert!(second.save(&before, &before, None).is_err());

        let backup = directory.path().join("backup.sqlite3");
        let new = directory.path().join("restored.sqlite3");
        store.backup_to(&backup)?;
        assert!(store.backup_to(&backup).is_err());
        Store::restore_to(&backup, &new)?;
        let (_, restored, active) = Store::open(&new)?;
        assert_eq!(restored, workspace);
        assert_eq!(active, Some(page));
        Ok(())
    }

    #[test]
    fn incompatible_development_layout_is_never_rebuilt_or_restored() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("incompatible.sqlite3");
        let (store, _, _) = Store::open(&path)?;
        store
            .connection
            .execute_batch("DROP TABLE chat_messages; DROP TABLE chat_threads;")?;
        drop(store);
        let before = fs::read(&path)?;
        let Err(error) = Store::open(&path) else {
            panic!("Incompatible layout opened");
        };
        assert!(error.to_string().contains("Unsupported workspace format"));
        let restored = directory.path().join("copy.sqlite3");
        assert!(Store::restore_to(&path, &restored).is_err());
        assert!(!restored.exists());
        assert_eq!(fs::read(path)?, before);
        Ok(())
    }

    #[test]
    fn older_workspace_is_rejected_without_modifying_it() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("older.sqlite3");
        let (store, _, _) = Store::open(&path)?;
        store
            .connection
            .pragma_update(None, "user_version", SCHEMA_VERSION - 1)?;
        drop(store);
        let before = fs::read(&path)?;

        let Err(error) = Store::open(&path) else {
            panic!("An older workspace opened");
        };
        assert!(error.to_string().contains("Unsupported workspace format"));

        let destination = directory.path().join("restored.sqlite3");
        assert!(Store::restore_to(&path, &destination).is_err());
        assert!(!destination.exists());
        assert_eq!(fs::read(&path)?, before);
        Ok(())
    }

    #[test]
    fn a_failed_save_can_retry_the_same_complete_edit() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("workspace.sqlite3");
        let (mut store, saved, _) = Store::open(&path)?;
        let mut edited = saved.clone();
        let page = edited.add_page("Field notes", None);
        edited.pages.get_mut(&page).unwrap().blocks[0].text = RichText::from_plain("Rain at noon");

        let mut writer = Connection::open(&path)?;
        let lock = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        assert!(store.save(&saved, &edited, Some(page)).is_err());
        assert!(store.search("rain")?.is_empty());
        lock.rollback()?;

        store.save(&saved, &edited, Some(page))?;
        assert_eq!(store.search("rain")?[0].page, page);
        let (_, reopened, last_page) = Store::open(&path)?;
        assert_eq!(reopened, edited);
        assert_eq!(last_page, Some(page));
        Ok(())
    }
}
