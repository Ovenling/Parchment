//! The working copy and the saved copy are full workspaces. History only keeps
//! the old values of keys affected by each edit. Swapping an edit with the
//! live values produces its inverse without cloning the rest of the notebook.
use super::*;
use crate::{
    database::{Stamp, Tracking, Value},
    model::{Library, Page},
};
use std::{collections::BTreeMap, mem};

type Delta<T> = BTreeMap<Id, Option<T>>;

// Both maps are ordered. Walk them in lockstep so a one-row update doesn't
// allocate a set of every key or look up every key in the opposite tree.
fn changed<T: PartialEq>(
    before: &BTreeMap<Id, T>,
    after: &BTreeMap<Id, T>,
    mut visit: impl FnMut(Id, Option<&T>, Option<&T>),
) {
    let mut new = after.iter().peekable();
    for (&id, old) in before {
        while let Some((&key, item)) = new.next_if(|&(&key, _)| key < id) {
            visit(key, None, Some(item));
        }
        let current = new.next_if(|&(&key, _)| key == id).map(|(_, item)| item);
        if current != Some(old) {
            visit(id, Some(old), current);
        }
    }
    for (&key, item) in new {
        visit(key, None, Some(item));
    }
}

fn remember<T: Clone + PartialEq>(
    patch: &mut Delta<T>,
    before: &BTreeMap<Id, T>,
    after: &BTreeMap<Id, T>,
) {
    changed(before, after, |id, old, _| {
        // When typing is coalesced, retain the value before the first keystroke.
        patch.entry(id).or_insert_with(|| old.cloned());
    });
}

fn exchange<T>(patch: &mut Delta<T>, current: &mut BTreeMap<Id, T>) {
    for (&id, prior) in patch {
        *prior = match prior.take() {
            None => current.remove(&id),
            Some(value) => current.insert(id, value),
        };
    }
}

fn update<T: Clone>(keys: &Delta<T>, base: &mut BTreeMap<Id, T>, now: &BTreeMap<Id, T>) {
    for id in keys.keys() {
        if let Some(value) = now.get(id) {
            base.insert(*id, value.clone());
        } else {
            base.remove(id);
        }
    }
}

#[derive(Clone, Default)]
struct Rows {
    cells: Delta<BTreeMap<Id, Value>>,
    stamps: Delta<Stamp>,
    parents: Delta<Id>,
}

impl Rows {
    fn capture(&mut self, old: &Collection, current: &Collection) {
        remember(&mut self.cells, &old.records, &current.records);
        remember(
            &mut self.stamps,
            &old.tracking.stamps,
            &current.tracking.stamps,
        );
        remember(
            &mut self.parents,
            &old.tracking.parents,
            &current.tracking.parents,
        );
    }

    fn swap(&mut self, db: &mut Collection) {
        exchange(&mut self.cells, &mut db.records);
        exchange(&mut self.stamps, &mut db.tracking.stamps);
        exchange(&mut self.parents, &mut db.tracking.parents);
    }
}

// Save schema, view settings and counters once. The three potentially large
// record maps travel separately, including for a database renamed mid-edit.
fn header(db: &Collection) -> Collection {
    Collection {
        id: db.id,
        name: db.name.clone(),
        icon: db.icon.clone(),
        parent: db.parent,
        position: db.position,
        properties: db.properties.clone(),
        views: db.views.clone(),
        records: Default::default(),
        tracking: Tracking {
            next: db.tracking.next,
            layout: db.tracking.layout.clone(),
            ..Default::default()
        },
    }
}

#[derive(Clone)]
pub(super) struct Edit {
    position: Position,
    pages: Delta<Page>,
    collections: Delta<Collection>,
    rows: BTreeMap<Id, Rows>,
    library: Option<Library>,
}

impl Edit {
    fn new(position: Position) -> Self {
        Self {
            position,
            pages: Default::default(),
            collections: Default::default(),
            rows: Default::default(),
            library: None,
        }
    }

    fn remember_row(&mut self, original: &Workspace, collection: Id, id: Id) {
        let db = &original.collections[&collection];
        self.collections
            .entry(collection)
            .or_insert_with(|| Some(header(db)));
        let rows = self.rows.entry(collection).or_default();
        rows.cells
            .entry(id)
            .or_insert_with(|| db.records.get(&id).cloned());
        rows.stamps
            .entry(id)
            .or_insert_with(|| db.tracking.stamps.get(&id).cloned());
    }

    fn capture(&mut self, old: &Workspace, current: &Workspace) {
        remember(&mut self.pages, &old.pages, &current.pages);
        changed(&old.collections, &current.collections, |id, prior, next| {
            match (prior, next) {
                (Some(a), Some(b)) => {
                    self.collections
                        .entry(id)
                        .or_insert_with(|| Some(header(a)));
                    self.rows.entry(id).or_default().capture(a, b);
                }
                // Inserting or removing a database always starts its own step.
                _ => {
                    self.collections.insert(id, prior.cloned());
                }
            }
        });
        if self.library.is_none() && old.library != current.library {
            self.library = Some(old.library.clone());
        }
    }

    // The first mutation after a save shares the saved snapshot. Once a draft
    // exists, refresh just the affected keys for the next input event.
    fn advance(&self, base: &mut Workspace, live: &Workspace) {
        update(&self.pages, &mut base.pages, &live.pages);
        for id in self.collections.keys() {
            let Some(current) = live.collections.get(id) else {
                base.collections.remove(id);
                continue;
            };
            let Some(rows) = self.rows.get(id) else {
                base.collections.insert(*id, current.clone());
                continue;
            };
            let old = base.collections.get_mut(id).unwrap();
            let mut next = header(current);
            next.records = mem::take(&mut old.records);
            next.tracking.stamps = mem::take(&mut old.tracking.stamps);
            next.tracking.parents = mem::take(&mut old.tracking.parents);
            update(&rows.cells, &mut next.records, &current.records);
            update(
                &rows.stamps,
                &mut next.tracking.stamps,
                &current.tracking.stamps,
            );
            update(
                &rows.parents,
                &mut next.tracking.parents,
                &current.tracking.parents,
            );
            *old = next;
        }
        if self.library.is_some() {
            base.library.clone_from(&live.library);
        }
    }

    pub(super) fn swap(&mut self, w: &mut Workspace, position: Position) -> Position {
        exchange(&mut self.pages, &mut w.pages);
        for (id, patch) in &mut self.rows {
            let db = w.collections.get_mut(id).unwrap();
            patch.swap(db);
            let target = self.collections.get_mut(id).unwrap().as_mut().unwrap();
            mem::swap(&mut db.records, &mut target.records);
            mem::swap(&mut db.tracking.stamps, &mut target.tracking.stamps);
            mem::swap(&mut db.tracking.parents, &mut target.tracking.parents);
        }
        exchange(&mut self.collections, &mut w.collections);
        if let Some(previous) = &mut self.library {
            // A scheduled action already ran. Undo must not schedule it again.
            previous
                .automations
                .restore_checkpoints(&w.library.automations);
            // Workspace management is independent of undoable page edits.
            previous.name.clone_from(&w.library.name);
            previous.workspace_id = w.library.workspace_id;
            previous
                .merged_sources
                .clone_from(&w.library.merged_sources);
            mem::swap(previous, &mut w.library);
        }
        mem::replace(&mut self.position, position)
    }

    pub(super) fn enrich(&mut self, preview: &crate::bookmarks::Preview) -> bool {
        // Steps for unrelated pages inherit the preview from the live page.
        self.pages
            .get_mut(&preview.page_id())
            .is_none_or(|page| preview.apply_to_page(page.as_mut()))
    }
}

/// A tool change can be reverted even after unrelated edits. Compare
/// only the affected entities with the original post-image before swapping.
pub(super) struct Reversal {
    before: Edit,
    after: Edit,
}

impl Reversal {
    pub(super) fn new(position: Position, old: &Workspace, new: &Workspace) -> Self {
        let mut before = Edit::new(position.clone());
        before.capture(old, new);
        let mut after = Edit::new(position);
        after.capture(new, old);
        Self { before, after }
    }

    pub(super) fn apply(&self, current: &Workspace) -> Result<Workspace> {
        let mut check = current.clone();
        for id in self.after.rows.keys() {
            anyhow::ensure!(
                check.collections.contains_key(id),
                "The affected database no longer exists"
            );
        }
        self.after
            .clone()
            .swap(&mut check, self.after.position.clone());
        anyhow::ensure!(
            &check == current,
            "This item changed again. Undo its newer edits first."
        );
        self.before
            .clone()
            .swap(&mut check, self.before.position.clone());
        check.validate()?;
        Ok(check)
    }
}

impl Notebook {
    /// Cursor movement and extending an existing text drag cannot change the
    /// model. Starts, drops and presses still use the ordinary command path.
    pub(super) fn navigating_body(&self, ctx: &egui::Context) -> bool {
        let editor = &self.tabs.current().editor;
        let moving = editor.navigating_text(ctx);
        let selecting = editor.selecting_text();
        (moving || selecting)
            && ctx.input(|input| {
                input.events.iter().all(|event| match event {
                    egui::Event::MouseMoved(_) | egui::Event::PointerMoved(_) => {
                        !input.pointer.any_down() || selecting
                    }
                    egui::Event::Key { pressed: false, .. } => true,
                    egui::Event::Key { key, modifiers, .. }
                        if moving && !modifiers.alt && !modifiers.command =>
                    {
                        matches!(
                            key,
                            Key::ArrowUp
                                | Key::ArrowDown
                                | Key::ArrowRight
                                | Key::ArrowLeft
                                | Key::Home
                                | Key::End
                                | Key::PageUp
                                | Key::PageDown
                        )
                    }
                    _ => false,
                })
            })
    }

    /// The focused editor is the only pane receiving text events. A record
    /// also needs the previous row and stamp in the same undo step.
    pub(super) fn typing_snapshot(&self, ctx: &egui::Context) -> Option<(Position, Page)> {
        let (Route::Page(id) | Route::Record { page: id, .. }) = self.route() else {
            return None;
        };
        if self.file_drag.is_some()
            || !self.workspace.library.automations.rules.is_empty()
            || !self.tabs.current().editor.typing_in_body(ctx)
            || egui::Popup::is_any_open(ctx)
            || !ctx.input(|input| {
                input.events.iter().all(|e| match e {
                    egui::Event::Text(_) | egui::Event::Ime(_) | egui::Event::MouseMoved(_) => true,
                    egui::Event::PointerMoved(_) => !input.pointer.any_down(),
                    egui::Event::Key { key, modifiers, .. } => {
                        !modifiers.command
                            && !modifiers.alt
                            && !matches!(
                                key,
                                Key::Tab
                                    | Key::Escape
                                    | Key::Enter
                                    | Key::ArrowUp
                                    | Key::ArrowDown
                                    | Key::ArrowLeft
                                    | Key::ArrowRight
                                    | Key::Home
                                    | Key::End
                            )
                    }
                    _ => false,
                })
            })
        {
            return None;
        }
        let page = self.workspace.pages.get(&id)?;
        if page.locked
            || page.mind_map.is_some()
            || page.blocks.iter().any(|b| {
                matches!(
                    b.kind,
                    BlockKind::Widget(_) | BlockKind::DatabaseView { .. } | BlockKind::Bookmark
                )
            })
        {
            return None;
        }
        Some((self.position(), page.clone()))
    }

    pub(super) fn record_typing(
        &mut self,
        ctx: &egui::Context,
        position: Position,
        old: Page,
        typing: bool,
    ) {
        let current = &self.workspace.pages[&old.id];
        if current == &old {
            return;
        }
        let focused = ctx.memory(|m| m.focused());
        let now = Instant::now();
        let merge = typing
            && self.last_typing.is_some_and(|(route, id, then)| {
                route == position.route
                    && Some(id) == focused
                    && now.duration_since(then) < Duration::from_millis(650)
            })
            && self
                .undo
                .back()
                .is_some_and(|last| last.pages.contains_key(&old.id));
        if !merge {
            self.undo.push_back(Edit::new(position));
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.pop_front();
            }
        }
        let record = self
            .workspace
            .collections
            .values()
            .find(|db| db.records.contains_key(&old.id))
            .map(|db| db.id);
        let plain = old.blocks.len() == current.blocks.len()
            && old
                .blocks
                .iter()
                .zip(&current.blocks)
                .all(|(a, b)| a.id == b.id && a.kind == b.kind && a.reminder == b.reminder);
        if plain {
            if !self
                .links
                .as_mut()
                .and_then(std::sync::Arc::get_mut)
                .is_some_and(|index| index.refresh_page(&old, &self.workspace))
            {
                self.links = None;
            }
            self.draft = None;
            for tab in &mut self.tabs.items {
                if matches!(tab.route, Route::Page(id) | Route::Record {page:id,..} if id==old.id) {
                    tab.editor.invalidate_page();
                }
            }
            if record.is_none() && self.dirty.is_none() {
                self.dirty_note = Some(old.id);
            } else if self.dirty_note != Some(old.id) {
                self.dirty_note = None;
            }
            self.schedule_save();
        } else {
            self.mark_dirty();
        }
        if let Some(db) = record {
            self.undo
                .back_mut()
                .unwrap()
                .remember_row(&self.workspace, db, old.id);
            self.workspace
                .track_page_text_edit(db, old.id, chrono::Local::now().naive_local());
            self.dirty_note = None;
            if plain {
                self.refresh_cells(&BTreeSet::from([(db, old.id)]), None);
            }
        }
        self.undo
            .back_mut()
            .unwrap()
            .pages
            .entry(old.id)
            .or_insert(Some(old));
        self.last_typing = focused.filter(|_| typing).map(|id| (self.route(), id, now));
        self.redo.clear();
    }

    // A cell signal is a hint. If the same pass also changed a page, view,
    // schema or another record, the full diff must still see the whole edit.
    pub(super) fn only_cells(&self, old: &Workspace, rows: &BTreeSet<(Id, Id)>) -> bool {
        let w = &self.workspace;
        !rows.is_empty()
            && w.library.automations.rules.is_empty()
            && w.collections.len() == old.collections.len()
            && w.library == old.library
            && w.pages == old.pages
            && rows.iter().all(|(db, row)| {
                old.collections
                    .get(db)
                    .is_some_and(|c| c.records.contains_key(row))
            })
            && w.collections.iter().all(|(db, current)| {
                let Some(prev) = old.collections.get(db) else {
                    return false;
                };
                header(prev) == header(current)
                    && prev.tracking == current.tracking
                    && prev.records.len() == current.records.len()
                    && prev
                        .records
                        .iter()
                        .zip(&current.records)
                        .all(|((id, a), (key, b))| {
                            id == key && (a == b || rows.contains(&(*db, *id)))
                        })
            })
    }

    fn refresh_cells(&mut self, rows: &BTreeSet<(Id, Id)>, old: Option<&Workspace>) {
        for tab in &mut self.tabs.items {
            tab.databases.refresh_rows(&self.workspace, rows, old);
        }
        self.search_cache = Default::default();
        self.pdf_index.invalidate();
        self.reminders.minute = None;
        if let Some(tasks) = &mut self.tasks {
            tasks.invalidate();
        }
    }

    pub(super) fn record_cells(
        &mut self,
        mut before: Snapshot,
        mut rows: BTreeSet<(Id, Id)>,
        merge: bool,
        now: chrono::NaiveDateTime,
    ) {
        self.workspace
            .reconcile_row_relations(&before.workspace, &mut rows);
        self.workspace
            .track_row_edits(&before.workspace, now, &rows);
        self.refresh_cells(&rows, Some(&before.workspace));
        if !merge
            || self.undo.back().is_none_or(|last| {
                last.rows.is_empty() || last.collections.len() != last.rows.len()
            })
        {
            self.undo.push_back(Edit::new(before.position));
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.pop_front();
            }
        }
        let edit = self.undo.back_mut().unwrap();
        for &(db, id) in &rows {
            edit.remember_row(&before.workspace, db, id);
        }
        self.draft = std::sync::Arc::get_mut(&mut before.workspace)
            .map(|base| edit.advance(base, &self.workspace))
            .map(|_| before.workspace);
        self.dirty_note = None;
        self.schedule_save();
    }

    pub(super) fn record_edit(&mut self, mut before: Snapshot, typing: bool) {
        let merge = typing
            && self.undo.back().is_some_and(|last| {
                last.collections.len() == last.rows.len()
                    && before
                        .workspace
                        .collections
                        .keys()
                        .eq(self.workspace.collections.keys())
            });
        if !merge {
            self.undo.push_back(Edit::new(before.position));
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.pop_front();
            }
        }
        let edit = self.undo.back_mut().unwrap();
        edit.capture(&before.workspace, &self.workspace);
        let same_tree = edit.library.is_none()
            && edit.collections.is_empty()
            && edit.pages.keys().all(|id| {
                let Some(old) = before.workspace.pages.get(id) else {
                    return false;
                };
                let Some(now) = self.workspace.pages.get(id) else {
                    return false;
                };
                old.parent == now.parent
                    && old.trashed == now.trashed
                    && old.title == now.title
                    && old.icon == now.icon
                    && old.position == now.position
            });
        let tree = same_tree.then(|| self.sidebar_tree.take()).flatten();
        let links = if same_tree
            && let Some(index) = self.links.as_mut().and_then(std::sync::Arc::get_mut)
            && index.refresh_text(
                &before.workspace,
                &self.workspace,
                edit.pages.keys().copied(),
            ) {
            self.links.take()
        } else {
            None
        };
        let draft = std::sync::Arc::get_mut(&mut before.workspace).map(|base| {
            edit.advance(base, &self.workspace);
        });
        self.mark_dirty();
        self.sidebar_tree = tree;
        self.links = links;
        if draft.is_some() {
            self.draft = Some(before.workspace);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::PropertyKind;
    use std::sync::Arc;

    #[test]
    fn deleting_text_in_a_split_record_preserves_undo_and_automatic_values() -> Result<()> {
        use egui::{Event, RawInput};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("split-record.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let note = app.recent_page.unwrap();
        let mut db = Collection::new("Records");
        let row = db.add_record(&mut app.workspace.pages, "Row");
        db.add_property("Edited", PropertyKind::Edited);
        let collection = db.id;
        app.workspace.collections.insert(collection, db);
        let target = &mut app.workspace.pages.get_mut(&row).unwrap().blocks[0];
        target.text = crate::model::RichText::from_plain("abc");
        let block = target.id;
        app.tabs.open(Route::Page(row));
        app.tabs.arrange(tabs::Arrangement::Columns);
        app.mark_dirty();
        assert!(app.flush());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, events| {
            ctx.run_ui(
                RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400., 820.),
                    )),
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            )
            .drop_without_applying_deltas();
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        app.tabs.current_mut().editor.focus_block(block);
        frame(&mut app, vec![]);
        frame(&mut app, vec![key(Key::Home)]);
        assert!(app.draft.is_none());
        let initial = app.workspace.clone();
        frame(&mut app, vec![key(Key::Delete)]);
        assert_eq!(app.workspace.pages[&row].blocks[0].text.plain(), "bc");
        assert_eq!(app.workspace.pages[&note], initial.pages[&note]);
        assert!(app.undo.back().unwrap().rows.contains_key(&collection));
        frame(&mut app, vec![key(Key::End)]);
        frame(&mut app, vec![key(Key::Backspace)]);
        assert_eq!(app.workspace.pages[&row].blocks[0].text.plain(), "b");
        let result = app.workspace.clone();
        assert!(app.flush());
        app.history(false);
        app.history(false);
        assert_eq!(app.workspace, initial);
        app.history(true);
        app.history(true);
        assert_eq!(app.workspace, result);
        assert_eq!(Store::open(&path)?.1, result);
        Ok(())
    }

    #[test]
    fn inline_undo_includes_inverse_rows_and_rejects_compound_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("cells"), None, false)?;
        let mut first = Collection::new("Books");
        let mut second = Collection::new("Authors");
        let a = first.add_record(&mut app.workspace.pages, "Persuasion");
        let b = second.add_record(&mut app.workspace.pages, "Jane Austen");
        let (books, authors) = (first.id, second.id);
        let field = first.add_relation("By", authors);
        app.workspace.collections.insert(books, first);
        app.workspace.collections.insert(authors, second);
        let reverse = app.workspace.pair_relation(books, field, None).unwrap();
        app.mark_dirty();
        assert!(app.flush());
        let original = app.workspace.clone();
        let before = app.snapshot();
        let rows = BTreeSet::from([(books, a)]);
        app.workspace
            .collections
            .get_mut(&books)
            .unwrap()
            .records
            .get_mut(&a)
            .unwrap()
            .insert(field, Value::Relation(vec![b]));
        assert!(app.only_cells(&original, &rows));
        app.workspace.pages.get_mut(&a).unwrap().title.push('!');
        assert!(!app.only_cells(&original, &rows));
        app.workspace.pages.get_mut(&a).unwrap().title.pop();
        app.record_cells(before, rows, false, chrono::Local::now().naive_local());
        assert_eq!(
            app.workspace.collections[&authors].records[&b][&reverse],
            Value::Relation(vec![a])
        );
        let result = app.workspace.clone();
        app.history(false);
        assert_eq!(app.workspace, original);
        app.history(true);
        assert_eq!(app.workspace, result);
        Ok(())
    }

    #[test]
    fn successive_text_edits_reuse_the_draft_and_keep_previews_current() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("draft.sqlite3"), None, false)?;
        let id = app.recent_page.unwrap();
        let other = app.workspace.add_page("Other", None);
        app.mark_dirty();
        assert!(app.flush());
        app.links = Some(Arc::new(links::Index::new(&app.workspace, &app.saved)));
        let saved = Arc::downgrade(&app.saved);
        let mut allocation = None;
        for i in 0..8 {
            let before = app.snapshot();
            let value = format!("Changed {i}");
            app.workspace.pages.get_mut(&id).unwrap().blocks[0].text =
                crate::model::RichText::from_plain(&value);
            app.record_edit(before, i > 0);
            let index = app.links.as_ref().unwrap();
            assert_eq!(
                index.names.iter().find(|p| p.id == id).unwrap().captions()[0].1,
                value
            );
            assert!(
                index
                    .names
                    .iter()
                    .find(|p| p.id == other)
                    .unwrap()
                    .blocks
                    .get()
                    .is_none()
            );
            if i > 0 {
                let draft = app.draft.as_ref().unwrap();
                assert_eq!(draft.as_ref(), &app.workspace);
                assert_eq!(
                    *allocation.get_or_insert(Arc::as_ptr(draft)),
                    Arc::as_ptr(draft)
                );
            }
        }
        assert!(app.flush());
        assert!(saved.upgrade().is_none());
        assert_eq!(app.undo.len(), 1);
        app.history(false);
        assert!(app.workspace.pages[&id].blocks[0].text.is_empty());
        app.history(true);
        assert_eq!(app.workspace.pages[&id].blocks[0].text.plain(), "Changed 7");
        Ok(())
    }

    #[test]
    fn one_row_edit_only_retains_changed_keys_and_survives_save_undo_redo() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("rows.sqlite3"), None, false)?;
        let mut db = Collection::new("Jobs");
        let db_id = db.id;
        let amount = db.add_property("Amount", PropertyKind::Number);
        let ids = (0..1024)
            .map(|i| db.add_record(&mut app.workspace.pages, i.to_string()))
            .collect::<Vec<_>>();
        let row = ids[777];
        app.workspace.collections.insert(db_id, db);
        app.mark_dirty();
        assert!(app.flush());
        let original = app.saved.clone();
        let before = app.snapshot();
        assert!(Arc::ptr_eq(&original, &before.workspace));
        let db = app.workspace.collections.get_mut(&db_id).unwrap();
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(amount, Value::Number(12.));
        db.set_parent_record(row, Some(ids[100]));
        db.name = "Changed".into();
        app.workspace.pages.get_mut(&row).unwrap().title = "New".into();
        app.workspace.track_edits(
            &before.workspace,
            chrono::Local::now().naive_local() + chrono::Duration::minutes(2),
        );
        app.record_edit(before, false);
        let stored = app.undo.back().unwrap();
        let rows = &stored.rows[&db_id];
        assert_eq!(
            (
                stored.pages.len(),
                rows.stamps.len(),
                rows.parents.len(),
                rows.cells.len()
            ),
            (1, 1, 1, 1)
        );
        let schema = stored.collections[&db_id].as_ref().unwrap();
        assert!(schema.records.is_empty() && schema.tracking.stamps.is_empty());
        app.mark_dirty();
        assert!(app.flush());
        let edited = app.saved.clone();
        for _ in 0..2 {
            app.history(false);
            assert_eq!(&app.workspace, original.as_ref());
            assert!(app.flush());
            app.history(true);
            assert_eq!(&app.workspace, edited.as_ref());
            assert!(app.flush());
        }
        Ok(())
    }

    #[test]
    fn coalesced_edits_keep_first_values_and_later_additions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes.sqlite3"), None, false)?;
        let original = app.workspace.clone();
        let id = app.recent_page.unwrap();
        for (i, text) in ["a", "ab", "abc"].into_iter().enumerate() {
            let before = app.snapshot();
            app.workspace.pages.get_mut(&id).unwrap().title = text.into();
            if i == 1 {
                app.workspace.add_page("Additional", Some(id));
            }
            app.record_edit(before, i > 0);
            app.mark_dirty();
        }
        assert_eq!(app.undo.len(), 1);
        let edited = app.workspace.clone();
        app.history(false);
        assert_eq!(app.workspace, original);
        app.history(true);
        assert_eq!(app.workspace, edited);
        Ok(())
    }

    #[test]
    fn a_whole_database_can_be_added_then_modified_and_removed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("db.sqlite3"), None, false)?;
        let initial = app.workspace.clone();
        let before = app.snapshot();
        let mut db = Collection::new("Items");
        let id = db.id;
        db.add_record(&mut app.workspace.pages, "One");
        app.workspace.collections.insert(id, db);
        app.record_edit(before, false);
        let one = app.workspace.clone();
        let before = app.snapshot();
        app.workspace
            .collections
            .get_mut(&id)
            .unwrap()
            .add_record(&mut app.workspace.pages, "Two");
        app.record_edit(before, true);
        let two = app.workspace.clone();
        let before = app.snapshot();
        app.workspace = initial.clone();
        app.record_edit(before, true);
        for expected in [&two, &one, &initial] {
            app.history(false);
            assert_eq!(&app.workspace, expected);
        }
        for expected in [&one, &two, &initial] {
            app.history(true);
            assert_eq!(&app.workspace, expected);
        }
        Ok(())
    }
}
