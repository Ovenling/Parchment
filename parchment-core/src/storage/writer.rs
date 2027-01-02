//! The editor keeps its reader. A single worker owns a separate connection,
//! opened lazily without loading a second copy of the workspace.
use super::*;

pub enum SnapshotData {
    Whole(Arc<Workspace>),
    Note(Box<Page>),
}

pub(super) fn begin<'a>(
    db: &'a mut Connection,
    revision: i64,
    last_page: Option<Id>,
    session: Option<&str>,
) -> Result<rusqlite::Transaction<'a>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let updated = tx.execute(
        "UPDATE workspace SET revision = revision + 1, last_page = ?1
         WHERE singleton = 1 AND revision = ?2",
        params![last_page.map(|id| id.to_string()), revision],
    )?;
    ensure!(
        updated == 1,
        "Another instance changed this workspace. Save a copy to keep your pending edits."
    );
    check_identity(&tx)?;
    // Tab locations and document changes commit at the same revision.
    if let Some(session) = session {
        tx.execute(
            "INSERT INTO tab_session VALUES (1, ?1)
            ON CONFLICT(singleton) DO UPDATE SET data=excluded.data",
            [session],
        )?;
    }
    Ok(tx)
}

// Only rich text may differ. The original workspace passed validation; no
// ownership, schedules, record values or cross-page IDs can change here.
fn only_text(old: &Page, new: &Page) -> bool {
    old.title == new.title && text_or_title(old, new)
}

pub(super) fn text_or_title(old: &Page, new: &Page) -> bool {
    // Exhaustive patterns force new fields to be classified before the
    // fast path can bypass workspace validation.
    macro_rules! same_except {
        ($ty:ident, $a:expr, $b:expr, [$($skip:ident),+], $($field:ident),+) => {{
            let $ty { $($skip: _,)+ $($field),+ } = $a;
            $( $field == &$b.$field )&&+
        }};
    }
    same_except!(
        Page,
        old,
        new,
        [blocks, title],
        id,
        parent,
        icon,
        cover,
        position,
        mind_map,
        trashed,
        wide,
        locked
    ) && old.blocks.len() == new.blocks.len()
        && old.blocks.iter().zip(&new.blocks).all(|(a, b)| {
            same_except!(
                Block,
                a,
                b,
                [text],
                id,
                depth,
                kind,
                embedded_blocks,
                background,
                callout_icon,
                progress,
                folded,
                reminder,
                widget,
                secondary,
                attachment,
                bookmark,
                previous_bookmark
            )
        })
}

pub struct SaveReceipt {
    previous: i64,
    revision: i64,
    identity: (u64, u64),
}

impl Store {
    pub fn writer(&self) -> impl FnOnce() -> Result<Store> + use<> {
        let path = self.path.clone();
        let credentials = self.credentials.clone();
        let revision = self.revision;
        let media = self.media.clone();
        move || {
            let connection = protection::connect(
                &path,
                OpenFlags::SQLITE_OPEN_READ_WRITE,
                credentials.as_ref(),
            )?;
            ensure!(
                file_identity(&path)? == media.identity(),
                "The workspace file was replaced"
            );
            check_identity(&connection)?;
            connection.pragma_update(None, "foreign_keys", true)?;
            connection.pragma_update(None, "synchronous", "FULL")?;
            Ok(Store {
                connection,
                path,
                credentials,
                revision,
                media,
                lan_epoch: 0,
                titles: Default::default(),
            })
        }
    }

    /// A foreground commit (e.g. a sync merge) can advance the baseline
    /// between queued saves. The transaction still checks the on-disk version.
    pub fn write_snapshot(
        &mut self,
        revision: i64,
        previous: &Arc<Workspace>,
        snapshot: SnapshotData,
        page: Option<Id>,
        session: &str,
    ) -> Result<(SaveReceipt, SnapshotData)> {
        let identity = self.media.identity();
        ensure!(
            file_identity(&self.path)? == identity,
            "The workspace file was replaced"
        );
        self.revision = revision;
        let next = match snapshot {
            SnapshotData::Note(new)
                if previous
                    .pages
                    .get(&new.id)
                    .is_some_and(|old| only_text(old, &new)) =>
            {
                let old = &previous.pages[&new.id];
                let tx = begin(&mut self.connection, revision, page, Some(session))?;
                if old != new.as_ref() {
                    let changes = [PageChange {
                        page: &new,
                        old: Some(old),
                        metadata: false,
                        blocks: true,
                        edited: true,
                    }];
                    history::capture_changes(&tx, &changes, chrono::Utc::now().timestamp_millis())?;
                    save_blocks(&tx, &self.media, &changes, &[])?;
                }
                self.media.commit(tx, revision + 1)?;
                self.revision += 1;
                // Most writes need only publish the single committed page.
                // If a sync, export or preview owns the prior snapshot, fork
                // it on the worker so the UI need not copy it.
                if Arc::strong_count(previous) > 2 {
                    let mut doc = (**previous).clone();
                    doc.pages.insert(new.id, *new);
                    SnapshotData::Whole(Arc::new(doc))
                } else {
                    SnapshotData::Note(new)
                }
            }
            other => {
                let doc = match other {
                    SnapshotData::Whole(doc) => doc,
                    SnapshotData::Note(note) => {
                        let mut doc = (**previous).clone();
                        doc.pages.insert(note.id, *note);
                        Arc::new(doc)
                    }
                };
                self.save_with_session(previous, &doc, page, Some(session))?;
                SnapshotData::Whole(doc)
            }
        };
        Ok((
            SaveReceipt {
                previous: revision,
                revision: self.revision,
                identity,
            },
            next,
        ))
    }

    pub fn accept_save(&mut self, receipt: SaveReceipt) -> Result<()> {
        ensure!(
            self.revision == receipt.previous && self.media.identity() == receipt.identity,
            "Workspace changed during background save"
        );
        self.revision = receipt.revision;
        Ok(())
    }
}

#[test]
fn note_fast_path_permits_only_top_level_text_edits() {
    let old = Page::new("Note");
    let mut new = old.clone();
    new.blocks[0].text = crate::model::RichText::from_plain("Changed");
    assert!(only_text(&old, &new));
    new.locked = true;
    assert!(!only_text(&old, &new));
    new.locked = false;
    new.blocks[0].folded = true;
    assert!(!only_text(&old, &new));
    new.blocks.clear();
    assert!(!only_text(&old, &new));
}
