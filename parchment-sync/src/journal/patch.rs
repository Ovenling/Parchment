//! Changes carry only modified items. In particular, a caption edit must
//! not resend the file, nor a table cell edit the entire database.
use anyhow::{Context, Result, ensure};
use parchment_core::{
    database::{Collection, Stamp, Tracking, Value},
    model::{Block, Id, Library, Page, SharedMap, Template, Workspace},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, mem};

#[derive(PartialEq, Serialize, Deserialize)]
pub(super) struct Patch {
    pages: BTreeMap<Id, Edit<Page, PageEdit>>,
    collections: BTreeMap<Id, Edit<Collection, DatabaseEdit>>,
    library: Option<Box<LibraryEdit>>,
}

#[derive(PartialEq, Serialize, Deserialize)]
enum Edit<T, E> {
    Remove,
    Add(Box<T>),
    Update(Box<E>),
}

type Items<T> = BTreeMap<Id, T>;
type Delta<T> = BTreeMap<Id, Option<T>>;

fn edits<T: Clone + PartialEq, E>(
    old: &SharedMap<T>,
    new: &SharedMap<T>,
    update: impl Fn(&T, &T) -> E,
) -> Items<Edit<T, E>> {
    let mut changes = BTreeMap::new();
    old.differences(new, |id, before, after| {
        let edit = match (before, after) {
            (Some(before), Some(item)) => Edit::Update(Box::new(update(before, item))),
            (None, Some(item)) => Edit::Add(Box::new(item.clone())),
            (_, None) => Edit::Remove,
        };
        changes.insert(id, edit);
    });
    changes
}

fn apply_edits<T: Clone, E>(
    changes: &Items<Edit<T, E>>,
    items: &mut SharedMap<T>,
    update: impl Fn(&E, &mut T) -> Result<()>,
) -> Result<()> {
    for (&id, edit) in changes {
        match edit {
            Edit::Remove => {
                items.remove(&id).context("Missing item for LAN deletion")?;
            }
            Edit::Add(item) => ensure!(
                items.insert(id, (**item).clone()).is_none(),
                "Duplicate LAN item"
            ),
            Edit::Update(change) => {
                update(change, items.get_mut(&id).context("Missing LAN item")?)?
            }
        }
    }
    Ok(())
}

fn changed<T: Clone + PartialEq>(old: &Items<T>, new: &Items<T>) -> Delta<T> {
    let mut values: Delta<T> = new
        .iter()
        .filter(|(id, value)| old.get(*id) != Some(*value))
        .map(|(&id, value)| (id, Some(value.clone())))
        .collect();
    values.extend(
        old.keys()
            .filter(|id| !new.contains_key(*id))
            .map(|&id| (id, None)),
    );
    values
}

fn row_changes<T: Clone + PartialEq>(old: &SharedMap<T>, new: &SharedMap<T>) -> Delta<T> {
    let mut delta = Delta::new();
    old.differences(new, |id, _, value| {
        delta.insert(id, value.cloned());
    });
    delta
}

fn update_rows<T: Clone>(changes: &Delta<T>, items: &mut SharedMap<T>) {
    for (&id, row) in changes {
        if let Some(values) = row {
            items.insert(id, values.clone());
        } else {
            items.remove(&id);
        }
    }
}

fn update<T: Clone>(changes: &Delta<T>, items: &mut Items<T>) {
    for (&id, value) in changes {
        match value {
            Some(v) => {
                items.insert(id, v.clone());
            }
            None => {
                items.remove(&id);
            }
        }
    }
}

impl Patch {
    pub(super) fn between(before: &Workspace, after: &Workspace) -> Self {
        Self {
            pages: edits(&before.pages, &after.pages, PageEdit::between),
            collections: edits(
                &before.collections,
                &after.collections,
                DatabaseEdit::between,
            ),
            library: (before.library != after.library).then(|| {
                let mut header = after.library.clone();
                header.templates.clear();
                Box::new(LibraryEdit {
                    header,
                    templates: changed(&before.library.templates, &after.library.templates),
                })
            }),
        }
    }

    pub(super) fn apply(&self, w: &mut Workspace) -> Result<()> {
        apply_edits(&self.pages, &mut w.pages, PageEdit::apply)?;
        apply_edits(&self.collections, &mut w.collections, DatabaseEdit::apply)?;
        if let Some(change) = &self.library {
            let mut library = change.header.clone();
            library.templates = mem::take(&mut w.library.templates);
            update(&change.templates, &mut library.templates);
            w.library = library;
        }
        Ok(())
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
struct LibraryEdit {
    header: Library,
    templates: Delta<Template>,
}

#[derive(PartialEq, Serialize, Deserialize)]
struct PageEdit {
    header: Option<Page>,
    keep_cover: bool,
    keep_icon: bool,
    order: Option<Vec<Id>>,
    blocks: Vec<BlockEdit>,
}

// A retained optional field can also be explicitly cleared. Distinguish the
// two so removals survive propagation through a peer that never saw the file.
#[derive(PartialEq, Serialize, Deserialize)]
struct BlockEdit {
    value: Block,
    keep_file: bool,
    keep_secondary: bool,
    keep_widget: bool,
    keep_bookmark: bool,
    keep_previous: bool,
}

fn omit<T: PartialEq>(old: Option<&T>, new: &mut Option<T>) -> bool {
    if old.is_some() && old == new.as_ref() {
        *new = None;
        true
    } else {
        false
    }
}

impl BlockEdit {
    fn between(before: Option<&Block>, after: &Block) -> Self {
        let mut value = after.clone();
        Self {
            keep_file: omit(
                before.and_then(|b| b.attachment.as_ref()),
                &mut value.attachment,
            ),
            keep_secondary: omit(
                before.and_then(|b| b.secondary.as_ref()),
                &mut value.secondary,
            ),
            keep_widget: omit(before.and_then(|b| b.widget.as_ref()), &mut value.widget),
            keep_bookmark: omit(
                before.and_then(|b| b.bookmark.as_ref()),
                &mut value.bookmark,
            ),
            keep_previous: omit(
                before.and_then(|b| b.previous_bookmark.as_ref()),
                &mut value.previous_bookmark,
            ),
            value,
        }
    }

    fn apply(&self, old: Option<&Block>) -> Result<Block> {
        let mut value = self.value.clone();
        if self.keep_file {
            value.attachment = old.context("Missing LAN file")?.attachment.clone();
        }
        if self.keep_secondary {
            value.secondary = old.context("Missing LAN image")?.secondary.clone();
        }
        if self.keep_widget {
            value.widget = old.context("Missing LAN widget")?.widget.clone();
        }
        if self.keep_bookmark {
            value.bookmark = old.context("Missing LAN bookmark")?.bookmark.clone();
        }
        if self.keep_previous {
            value.previous_bookmark = old
                .context("Missing LAN preview")?
                .previous_bookmark
                .clone();
        }
        Ok(value)
    }
}

impl PageEdit {
    fn header(page: &Page) -> Page {
        Page {
            id: page.id,
            title: page.title.clone(),
            parent: page.parent,
            position: page.position,
            icon: page.icon.clone(),
            cover: page.cover.clone(),
            mind_map: page.mind_map.clone(),
            blocks: Vec::new(),
            trashed: page.trashed,
            wide: page.wide,
            locked: page.locked,
        }
    }

    fn between(before: &Page, after: &Page) -> Self {
        let mut header = Self::header(after);
        let keep_cover = omit(before.cover.as_ref(), &mut header.cover);
        let keep_icon = omit(before.icon.as_ref(), &mut header.icon);
        let mut previous = Self::header(before);
        if keep_cover {
            previous.cover = None;
        }
        if keep_icon {
            previous.icon = None;
        }
        let ordered = after.blocks.iter().map(|b| b.id);
        let order =
            (!ordered.clone().eq(before.blocks.iter().map(|b| b.id))).then(|| ordered.collect());
        let blocks = if order.is_none() {
            before
                .blocks
                .iter()
                .zip(&after.blocks)
                .filter(|(a, b)| a != b)
                .map(|(a, b)| BlockEdit::between(Some(a), b))
                .collect()
        } else {
            let prior: Items<_> = before.blocks.iter().map(|b| (b.id, b)).collect();
            after
                .blocks
                .iter()
                .filter_map(|block| {
                    let old = prior.get(&block.id).copied();
                    (old != Some(block)).then(|| BlockEdit::between(old, block))
                })
                .collect()
        };
        Self {
            header: (previous != header).then_some(header),
            keep_cover,
            keep_icon,
            order,
            blocks,
        }
    }

    fn apply(&self, page: &mut Page) -> Result<()> {
        if let Some(header) = &self.header {
            ensure!(
                header.id == page.id && header.blocks.is_empty(),
                "Invalid LAN page header"
            );
            let mut next = header.clone();
            if self.keep_cover {
                next.cover = page.cover.take();
            }
            if self.keep_icon {
                next.icon = page.icon.take();
            }
            next.blocks = mem::take(&mut page.blocks);
            *page = next;
        }
        if let Some(order) = &self.order {
            let mut blocks: Items<_> = page.blocks.drain(..).map(|b| (b.id, b)).collect();
            for edit in &self.blocks {
                let id = edit.value.id;
                let value = edit.apply(blocks.get(&id))?;
                blocks.insert(id, value);
            }
            for id in order {
                page.blocks.push(
                    blocks
                        .remove(id)
                        .context("Missing or duplicate LAN block")?,
                );
            }
        } else {
            // between emits edits in page order. Resume after the last match
            // but still accept older or unordered lists of edits.
            let mut cursor = 0;
            for edit in &self.blocks {
                let matches = |block: &Block| block.id == edit.value.id;
                let pos = page.blocks[cursor..]
                    .iter()
                    .position(matches)
                    .map(|i| cursor + i)
                    .or_else(|| page.blocks[..cursor].iter().position(matches))
                    .context("Missing edited LAN block")?;
                cursor = pos + 1;
                let prior = &mut page.blocks[pos];
                *prior = edit.apply(Some(prior))?;
            }
        }
        Ok(())
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
struct DatabaseEdit {
    header: Option<Collection>,
    rows: Delta<Items<Value>>,
    cells: Items<Delta<Value>>,
    parents: Delta<Id>,
    stamps: Delta<Stamp>,
}

impl DatabaseEdit {
    fn header(db: &Collection) -> Collection {
        Collection {
            id: db.id,
            name: db.name.clone(),
            parent: db.parent,
            position: db.position,
            icon: db.icon.clone(),
            properties: db.properties.clone(),
            views: db.views.clone(),
            records: Default::default(),
            tracking: Tracking {
                next: db.tracking.next,
                layout: db.tracking.layout.clone(),
                ..Tracking::default()
            },
        }
    }

    fn between(before: &Collection, after: &Collection) -> Self {
        let header = Self::header(after);
        let mut rows = Delta::new();
        let mut cells = Items::new();
        before.records.differences(&after.records, |id, old, new| {
            if let (Some(old), Some(values)) = (old, new) {
                cells.insert(id, changed(old, values));
            } else {
                rows.insert(id, new.cloned());
            }
        });
        Self {
            header: (Self::header(before) != header).then_some(header),
            rows,
            cells,
            parents: row_changes(&before.tracking.parents, &after.tracking.parents),
            stamps: row_changes(&before.tracking.stamps, &after.tracking.stamps),
        }
    }

    fn apply(&self, db: &mut Collection) -> Result<()> {
        if let Some(header) = &self.header {
            ensure!(
                header.id == db.id
                    && header.records.is_empty()
                    && header.tracking.parents.is_empty()
                    && header.tracking.stamps.is_empty(),
                "Invalid LAN database header"
            );
            let mut next = header.clone();
            next.records = mem::take(&mut db.records);
            next.tracking.parents = mem::take(&mut db.tracking.parents);
            next.tracking.stamps = mem::take(&mut db.tracking.stamps);
            *db = next;
        }
        for (id, row) in &self.rows {
            ensure!(
                row.is_some() != db.records.contains_key(id),
                "Invalid LAN record insertion or deletion"
            );
        }
        for (id, changes) in &self.cells {
            ensure!(!self.rows.contains_key(id), "Conflicting LAN record edits");
            let row = db
                .records
                .get_mut(id)
                .context("Missing edited LAN record")?;
            update(changes, row);
        }
        update_rows(&self.rows, &mut db.records);
        update_rows(&self.stamps, &mut db.tracking.stamps);
        update_rows(&self.parents, &mut db.tracking.parents);
        Ok(())
    }
}

#[test]
fn edits_without_moves_handle_gaps_unordered_and_missing_blocks() -> Result<()> {
    use parchment_core::model::BlockKind;
    let mut page = Page::new("Test");
    page.blocks = (0..128).map(|_| Block::of(BlockKind::Paragraph)).collect();
    let mut after = page.clone();
    for block in after.blocks.iter_mut().step_by(3) {
        block.folded = true;
    }
    let mut patch = PageEdit::between(&page, &after);
    assert!(patch.order.is_none());
    let mut ordered = page.clone();
    patch.apply(&mut ordered)?;
    assert_eq!(ordered, after);
    patch.blocks.reverse();
    patch.apply(&mut page)?;
    assert_eq!(page, after);
    page.blocks.remove(0);
    assert!(patch.apply(&mut page).is_err());
    Ok(())
}
