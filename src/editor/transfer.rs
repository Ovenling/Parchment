//! A block operation includes its entire indented subtree, even when folded.
//! The owning page can contain several independent editors in tabs or columns.
use super::{edit, footnotes, map_node};
use crate::{
    model::{Block, BlockKind, Id, Marks, Page, RichText, Workspace, new_id},
    widgets::{Kind, Widget},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

fn subtree(page: &mut Page, id: Id) -> Result<(&mut Page, Range<usize>)> {
    ensure!(
        !page.trashed && !page.locked,
        "Unlock or restore the source page first."
    );
    let body = page.containing(id).context("The block was removed.")?;
    ensure!(!body.locked, "The selected section is locked.");
    let start = edit::index(body, id).context("The block was removed.")?;
    let end = edit::subtree_end(&body.blocks, start);
    Ok((body, start..end))
}

type Notes = BTreeMap<Id, String>;

fn markers(blocks: &[Block]) -> BTreeSet<Id> {
    blocks
        .iter()
        .flat_map(|b| &b.text.runs)
        .filter_map(|r| r.marks.footnote)
        .collect()
}

fn definitions(blocks: &[Block], ids: &BTreeSet<Id>) -> Notes {
    let mut result = Notes::new();
    for block in blocks {
        if let Some(Widget::Footnotes(section)) = block.widget.as_deref() {
            for (&id, text) in &section.notes {
                if ids.contains(&id) {
                    result.insert(id, text.clone());
                }
            }
        }
    }
    result
}

fn add_notes(page: &mut Page, notes: Notes) {
    if notes.is_empty() {
        return;
    }
    let i = page
        .blocks
        .iter()
        .position(|b| b.kind == BlockKind::Widget(Kind::Footnotes))
        .unwrap_or_else(|| {
            page.blocks
                .push(Block::of(BlockKind::Widget(Kind::Footnotes)));
            page.blocks.len() - 1
        });
    if let Some(Widget::Footnotes(section)) = page.blocks[i].widget.as_mut().map(Arc::make_mut) {
        section.notes.extend(notes);
    }
}

/// Markers and their note sections can fall on opposite sides of the cut.
/// A detached marker gets its own note in the receiving editor. A section
/// taken without its reference gets a local marker so cleanup keeps the text.
fn transfer_notes(fragment: &mut Page, source: &Page) -> Result<Notes> {
    let mut external = markers(&fragment.blocks);
    for i in (0..fragment.blocks.len()).rev() {
        let block = &fragment.blocks[i];
        let Some(Widget::Footnotes(section)) = block.widget.as_deref() else {
            continue;
        };
        let mut anchors = Block::of(BlockKind::Paragraph);
        anchors.depth = block.depth.saturating_add(1);
        for &id in section.notes.keys() {
            if !external.remove(&id) {
                anchors.text.append(RichText::with_marks(
                    "¹",
                    Marks {
                        footnote: Some(id),
                        ..Default::default()
                    },
                ));
            }
        }
        if !anchors.text.is_empty() {
            fragment.blocks.insert(i + 1, anchors);
        }
    }
    // Nested bodies have their own complete sets of footnotes.
    footnotes::remap(&mut fragment.blocks);
    if external.is_empty() {
        return Ok(Notes::new());
    }
    let notes = definitions(&source.blocks, &external);
    ensure!(
        notes.len() == external.len(),
        "A referenced footnote is missing."
    );
    let mut copies = Notes::new();
    let mut ids = BTreeMap::new();
    for (old, text) in notes {
        let new = new_id();
        ids.insert(old, new);
        copies.insert(new, text);
    }
    for run in fragment.blocks.iter_mut().flat_map(|b| &mut b.text.runs) {
        if let Some(id) = &mut run.marks.footnote
            && let Some(new) = ids.get(id)
        {
            *id = *new;
        }
    }
    Ok(copies)
}

// A layout panel already bounds a subtree and its footnote definitions.
// Only direct children of a map need a node-local editor body.
fn source_node(page: &Page, block: Id) -> Option<Id> {
    let map = page.mind_map.as_ref()?;
    edit::index(page, block).map(|_| map.owner(block))
}

// A drop or delayed file chooser can refer to an empty node's temporary
// paragraph, which isn't in the workspace yet.
pub(super) fn anchor_node(page: &Page, block: Id) -> Option<Id> {
    let map = page.mind_map.as_ref()?;
    map_node::owner(page, block).or_else(|| {
        map.nodes
            .iter()
            .find(|n| map_node::placeholder(page.id, n.id) == block)
            .map(|n| n.id)
    })
}

pub(crate) fn duplicate(page: &mut Page, block: Id) -> Result<Id> {
    if let Some(node) = source_node(page, block) {
        let mut draft = map_node::draft(page, node);
        let copy = duplicate_in_body(&mut draft, block)?;
        map_node::apply(page, node, draft);
        return Ok(copy);
    }
    duplicate_in_body(page, block)
}

fn duplicate_in_body(page: &mut Page, block: Id) -> Result<Id> {
    let (body, range) = subtree(page, block)?;
    let mut copy = Page::new("");
    copy.blocks = body.blocks[range.clone()].to_vec();
    let notes = transfer_notes(&mut copy, body)?;
    // Child placement is unique. A second link shouldn't create a second
    // owner for the page, even if the link is inside an inactive tab.
    copy.visit_blocks_mut(&mut |b| {
        if let BlockKind::ChildPage { page } = b.kind {
            b.kind = BlockKind::PageLink { page: Some(page) };
        }
    });
    crate::model::remap_blocks(&mut copy.blocks, None);
    let id = copy.blocks[0].id;
    body.blocks.splice(range.end..range.end, copy.blocks);
    add_notes(body, notes);
    footnotes::prepare(body);
    Ok(id)
}

/// A record also belongs to its database's enclosing page. Follow that
/// ownership edge when rejecting moves into a child or one of its descendants.
fn destination_ancestors(w: &Workspace, destination: Id) -> BTreeSet<Id> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![destination];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        pending.extend(w.parent(id));
        pending.extend(
            w.collections
                .values()
                .filter(|db| db.records.contains_key(&id))
                .filter_map(|db| db.parent),
        );
    }
    seen
}

pub(crate) fn move_to(
    workspace: &mut Workspace,
    owner: Id,
    block: Id,
    destination: Id,
) -> Result<()> {
    ensure!(owner != destination, "Choose a different page.");
    place(
        workspace,
        owner,
        block,
        destination,
        destination,
        Position::End,
    )
}

#[derive(Clone, Copy)]
pub(super) enum Position {
    Before(Id),
    // Unlike a sidebar drop, dropping below a block targets its map node.
    EndAfter(Id),
    End,
}

impl Position {
    fn resolve(self, page: &Page) -> Result<(usize, u8)> {
        match self {
            Self::End | Self::EndAfter(_) => Ok((page.blocks.len(), 0)),
            Self::Before(id) => {
                let at = edit::index(page, id).context("The insertion point was removed.")?;
                Ok((at, page.blocks[at].depth))
            }
        }
    }

    fn target_node(self, page: &Page, body: Id) -> Result<Option<Id>> {
        let Some(map) = page.mind_map.as_ref().filter(|_| body == page.id) else {
            return Ok(None);
        };
        let node = match self {
            Self::End => map.root,
            Self::Before(id) | Self::EndAfter(id) => {
                anchor_node(page, id).context("The destination node was removed.")?
            }
        };
        Ok(Some(node))
    }
}

fn body_depth(page: &Page, id: Id) -> Option<usize> {
    if page.id == id {
        return Some(0);
    }
    page.blocks
        .iter()
        .filter_map(|b| b.widget.as_ref())
        .flat_map(|w| w.panels())
        .find_map(|p| body_depth(p, id).map(|d| d + 1))
}

fn body_mut(page: &mut Page, id: Id) -> Option<&mut Page> {
    if page.locked || page.trashed {
        return None;
    }
    if page.id == id {
        return Some(page);
    }
    for b in &mut page.blocks {
        if let Some(w) = b.widget.as_mut()
            && let Some(i) = w.panels().iter().position(|p| body_depth(p, id).is_some())
        {
            return body_mut(&mut Arc::make_mut(w).panels_mut()[i], id);
        }
    }
    None
}

fn layout_depth(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .filter_map(|b| b.widget.as_ref())
        .flat_map(|w| w.panels())
        .map(|p| 1 + layout_depth(&p.blocks))
        .max()
        .unwrap_or(0)
}

/// Resolve stable IDs only after every pane has published its own page edits.
/// A layout panel is an editor body, not a top-level page or a sidebar parent.
pub(super) fn drop_block(w: &mut Workspace, block: Id, body: Id, at: Position) -> Result<()> {
    let owner = w
        .block_owner(block)
        .context("The dragged block is unavailable.")?;
    let destination = if w.pages.contains_key(&body) {
        body
    } else {
        w.pages
            .values()
            .find(|p| body_depth(p, body).is_some())
            .context("The destination was removed.")?
            .id
    };
    place(w, owner, block, destination, body, at)
}

fn place(
    workspace: &mut Workspace,
    owner: Id,
    block: Id,
    destination: Id,
    target_body: Id,
    at: Position,
) -> Result<()> {
    ensure!(
        !workspace.is_hidden(owner) && !workspace.is_hidden(destination),
        "Choose pages outside Trash."
    );
    let target = workspace
        .pages
        .get(&destination)
        .context("The destination page was removed.")?;
    ensure!(!target.locked, "Unlock the destination page first.");
    let nesting = body_depth(target, target_body).context("The destination was removed.")?;
    let to_node = at.target_node(target, target_body)?;

    // Validate one candidate before publishing any changes. An invalid child
    // placement must never leave the source with missing content.
    let mut next = workspace.clone();
    let page = next
        .pages
        .get_mut(&owner)
        .context("The source page was removed.")?;
    let from_node = source_node(page, block);
    let mut source = from_node.map(|node| map_node::draft(page, node));
    let (body, range) = subtree(source.as_mut().unwrap_or(page), block)?;
    let same = body.id == target_body && from_node == to_node;
    if same && (range.start..=range.end).contains(&at.resolve(body)?.0) {
        return Ok(());
    }
    ensure!(
        nesting + layout_depth(&body.blocks[range.clone()]) <= super::MAX_LAYOUT_DEPTH,
        "Move this layout to a less deeply nested section."
    );
    let mut fragment = Page::new("");
    fragment.blocks = body.blocks.drain(range).collect();
    ensure!(
        fragment
            .find_block(|b| b.kind
                == BlockKind::PageEmbed {
                    page: Some(destination)
                })
            .is_none(),
        "A page cannot be embedded in itself."
    );
    let notes = if same {
        Notes::new()
    } else {
        if body.blocks.is_empty() {
            body.blocks.push(Block::of(BlockKind::Paragraph));
        }
        let retained = definitions(&fragment.blocks, &markers(&body.blocks));
        let notes = transfer_notes(&mut fragment, body)?;
        add_notes(body, retained);
        footnotes::prepare(body);
        notes
    };
    if let Some((node, draft)) = from_node.zip(source) {
        map_node::apply(page, node, draft);
    }

    let mut children = Vec::new();
    fragment.visit_blocks(&mut |b| {
        if let BlockKind::ChildPage { page } = b.kind {
            children.push(page);
        }
    });
    if owner != destination && !children.is_empty() {
        let ancestors = destination_ancestors(&next, destination);
        for child in children {
            ensure!(
                !ancestors.contains(&child),
                "A child page cannot move inside itself."
            );
            ensure!(
                next.pages
                    .get(&child)
                    .is_some_and(|p| !p.locked && p.parent == Some(owner)),
                "A child page is locked or no longer belongs to this page."
            );
            ensure!(
                next.set_parent(child, Some(destination)),
                "The child page could not be moved."
            );
        }
    }

    let page = next
        .pages
        .get_mut(&destination)
        .context("The destination page was removed.")?;
    let mut receiving = to_node.map(|node| map_node::draft(page, node));
    let target = body_mut(receiving.as_mut().unwrap_or(page), target_body)
        .context("Cannot move into this section. It is locked or inside the moving block.")?;
    let (mut index, depth) = at.resolve(target)?;
    let from = fragment.blocks[0].depth;
    for b in &mut fragment.blocks {
        b.depth = depth
            .checked_add(b.depth.saturating_sub(from))
            .context("This move would indent a block too deeply.")?;
    }
    if !same
        && let [only] = target.blocks.as_slice()
        && only.kind == BlockKind::Paragraph
        && only.depth == 0
        && only.text.is_empty()
        && only.background.is_none()
    {
        target.blocks.clear();
        index = 0;
    }
    target.blocks.splice(index..index, fragment.blocks);
    add_notes(target, notes);
    footnotes::prepare(target);
    if let Some((node, draft)) = to_node.zip(receiving) {
        map_node::apply(page, node, draft);
    }
    next.validate()?;
    *workspace = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::Collection, model::Attachment, storage::Store};

    #[test]
    fn moving_and_copying_embeds_keep_node_boundaries_and_reject_self_embeds() -> Result<()> {
        let mut w = Workspace::default();
        let note = w.add_page("Notes", None);
        let mut page = Page::new_mind_map("Map");
        let map = page.id;
        let root = page.mind_map.as_ref().unwrap().root;
        let embed = Block::of(BlockKind::PageEmbed { page: Some(note) });
        let first = page.add_map_node(root, embed.clone()).unwrap();
        let mut next = Block::of(BlockKind::Paragraph);
        next.depth = 1;
        next.text = RichText::from_plain("Separate node");
        let second = page.add_map_node(root, next.clone()).unwrap();
        let copy = duplicate(&mut page, embed.id)?;
        assert_eq!(source_node(&page, copy), Some(first));
        assert_eq!(page.blocks.len(), 4);
        assert_eq!(page.find_block(|b| b.id == copy).unwrap().kind, embed.kind);
        w.pages.insert(map, page);
        let before = w.clone();
        assert!(move_to(&mut w, map, embed.id, note).is_err());
        assert_eq!(w, before);
        drop_block(&mut w, copy, map, Position::EndAfter(next.id))?;
        assert_eq!(source_node(&w.pages[&map], copy), Some(second));
        assert_eq!(source_node(&w.pages[&map], embed.id), Some(first));
        assert_eq!(map_node::draft(&w.pages[&map], second).blocks[0], next);
        let other = w.add_page("Other", None);
        move_to(&mut w, map, copy, other)?;
        assert_eq!(w.pages[&other].blocks[0].id, copy);
        assert!(
            !w.pages[&map]
                .mind_map
                .as_ref()
                .unwrap()
                .owners
                .contains_key(&copy)
        );
        drop_block(&mut w, copy, map, Position::Before(embed.id))?;
        assert_eq!(source_node(&w.pages[&map], copy), Some(first));
        w.validate()
    }

    #[test]
    fn dropping_folded_sections_preserves_depth_identity_style_and_children() -> Result<()> {
        let mut w = Workspace::default();
        let from = w.add_page("Draft", None);
        let to = w.add_page("Notes", None);
        let child = w.add_page("Chapter", Some(from));
        let mut heading = Block::of(BlockKind::Heading1);
        heading.folded = true;
        heading.background = Some(crate::model::TextColor::Blue);
        let placed = Block::of(BlockKind::ChildPage { page: child });
        let left = Block::of(BlockKind::Heading1);
        let mut anchor = Block::of(BlockKind::Paragraph);
        anchor.depth = 1;
        w.pages.get_mut(&from).unwrap().blocks =
            vec![heading.clone(), placed.clone(), left.clone()];
        w.pages.get_mut(&to).unwrap().blocks.push(anchor.clone());
        drop_block(&mut w, heading.id, to, Position::Before(anchor.id))?;
        assert_eq!(w.pages[&from].blocks, [left]);
        assert_eq!(w.parent(child), Some(to));
        let blocks = &w.pages[&to].blocks;
        assert_eq!(
            blocks.iter().map(|b| b.depth).collect::<Vec<_>>(),
            [0, 1, 1, 1]
        );
        assert_eq!(blocks[1].id, heading.id);
        assert_eq!(blocks[1].background, heading.background);
        assert!(blocks[1].folded);
        assert_eq!(blocks[2].id, placed.id);
        assert_eq!(blocks[3], anchor);
        w.validate()
    }

    #[test]
    fn same_page_reorder_and_drops_into_columns_are_atomic() -> Result<()> {
        let mut w = Workspace::default();
        let page = w.add_page("Draft", None);
        let first = w.pages[&page].blocks[0].id;
        let mut item = Block::of(BlockKind::Paragraph);
        item.text = RichText::from_plain("Body");
        let columns = Block::of(BlockKind::Widget(Kind::Columns));
        let panel = columns.widget.as_ref().unwrap().panels()[0].id;
        w.pages
            .get_mut(&page)
            .unwrap()
            .blocks
            .extend([item.clone(), columns.clone()]);
        drop_block(&mut w, item.id, page, Position::Before(first))?;
        assert_eq!(w.pages[&page].blocks[0], item);
        drop_block(&mut w, item.id, panel, Position::End)?;
        assert_eq!(w.pages[&page].blocks.len(), 2);
        assert_eq!(
            body_mut(w.pages.get_mut(&page).unwrap(), panel)
                .unwrap()
                .blocks,
            [item.clone()]
        );
        for (moving, target, position) in [
            (columns.id, panel, Position::End),
            (item.id, page, Position::Before(new_id())),
        ] {
            let before = w.clone();
            assert!(drop_block(&mut w, moving, target, position).is_err());
            assert_eq!(w, before);
        }
        drop_block(&mut w, item.id, page, Position::End)?;
        assert_eq!(w.pages[&page].blocks.last(), Some(&item));
        w.validate()
    }

    #[test]
    fn duplicate_includes_folded_descendants_and_new_panel_ids_but_keeps_targets() -> Result<()> {
        let mut w = Workspace::default();
        let parent = w.add_page("Notes", None);
        let child = w.add_page("Nested", Some(parent));
        let db = Collection::new("Projects");
        let view = db.views[0].id;
        w.collections.insert(db.id, db);
        let page = w.pages.get_mut(&parent).unwrap();
        let start = page.blocks[0].id;
        page.blocks[0].kind = BlockKind::Toggle { collapsed: true };
        let mut layout = Block::in_layout(vec![
            Block::of(BlockKind::ChildPage { page: child }),
            Block::of(BlockKind::DatabaseView { view }),
        ]);
        layout.depth = 1;
        let tail = Block::of(BlockKind::Paragraph);
        page.blocks.extend([layout, tail.clone()]);
        let copy = duplicate(page, start)?;
        assert_ne!(copy, start);
        assert_eq!(page.blocks.len(), 5);
        assert_eq!(page.blocks[2].id, copy);
        assert!(page.blocks[2].kind.is_collapsed());
        assert_eq!(page.blocks[3].depth, 1);
        assert_eq!(page.blocks[4], tail);
        let mut embeds = 0;
        page.visit_blocks(&mut |b| {
            if b.kind == (BlockKind::DatabaseView { view }) {
                embeds += 1;
            }
        });
        assert_eq!(embeds, 2);
        assert!(
            page.find_block(|b| b.kind == BlockKind::PageLink { page: Some(child) })
                .is_some()
        );
        assert_eq!(w.parent(child), Some(parent));
        w.validate()
    }

    #[test]
    fn nested_branch_reparents_children_and_keeps_file_bytes_after_reopen() -> Result<()> {
        let mut w = Workspace::default();
        let src = w.add_page("Source", None);
        let dst = w.add_page("Destination", None);
        let child = w.add_page("Child", Some(src));
        let mut group = Block::of(BlockKind::Toggle { collapsed: true });
        group.depth = 1;
        let id = group.id;
        let mut placement = Block::of(BlockKind::ChildPage { page: child });
        placement.depth = 2;
        let mut file = Block::of(BlockKind::File);
        file.depth = 3;
        file.attachment = Some(Arc::new(Attachment {
            name: "Leaf.txt".into(),
            bytes: (&b"kept"[..]).into(),
        }));
        w.pages.get_mut(&src).unwrap().blocks[0] = Block::in_layout(vec![
            Block::of(BlockKind::Paragraph),
            group,
            placement,
            file.clone(),
        ]);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("transfer.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        store.save(&empty, &w, None)?;
        let prior = w.clone();
        move_to(&mut w, src, id, dst)?;
        assert_eq!(w.parent(child), Some(dst));
        assert!(w.pages[&src].find_block(|b| b.id == id).is_none());
        let moved = &w.pages[&dst].blocks;
        assert_eq!(moved[0].id, id);
        assert_eq!(moved.iter().map(|b| b.depth).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(moved[2].attachment, file.attachment);
        store.save(&prior, &w, None)?;
        drop(store);
        assert_eq!(Store::open(&path)?.1, w);
        Ok(())
    }

    #[test]
    fn note_bodies_follow_detached_markers_and_copied_sections() -> Result<()> {
        let mut w = Workspace::default();
        let src = w.add_page("A", None);
        let dst = w.add_page("B", None);
        let page = w.pages.get_mut(&src).unwrap();
        let id = page.blocks[0].id;
        page.blocks[0].text = RichText::from_plain("Tea");
        footnotes::insert(page, 0, 3, None);
        let section = page.blocks[1].id;
        if let Some(Widget::Footnotes(notes)) = page.blocks[1].widget.as_mut().map(Arc::make_mut) {
            *notes.notes.values_mut().next().unwrap() = "Brew 3 minutes".into();
        }
        let copy = duplicate(page, id)?;
        let refs = footnotes::prepare(page);
        assert_eq!(refs.anchors.len(), 2);
        assert_ne!(refs.anchors[0].0, refs.anchors[1].0);
        move_to(&mut w, src, copy, dst)?;
        for owner in [src, dst] {
            let notes = footnotes::prepare(w.pages.get_mut(&owner).unwrap());
            assert_eq!(notes.bodies.len(), 1);
            assert_eq!(notes.bodies[&notes.anchors[0].0], "Brew 3 minutes");
            assert_eq!(w.pages[&owner].blocks[0].text.plain(), "Tea¹");
        }
        duplicate(w.pages.get_mut(&src).unwrap(), section)?;
        move_to(&mut w, src, section, dst)?;
        for owner in [src, dst] {
            let notes = footnotes::prepare(w.pages.get_mut(&owner).unwrap());
            assert_eq!(notes.bodies.len(), 2);
            assert!(notes.bodies.values().all(|text| text == "Brew 3 minutes"));
        }
        w.validate()
    }

    #[test]
    fn failed_moves_leave_all_placements_and_locked_pages_intact() {
        let mut w = Workspace::default();
        let src = w.add_page("A", None);
        let dst = w.add_page("B", None);
        let first = w.add_page("First", Some(src));
        let second = w.add_page("Second", Some(src));
        let mut db = Collection::new("Children");
        db.parent = Some(second);
        let record = db.add_record(&mut w.pages, "Record");
        w.collections.insert(db.id, db);
        let page = w.pages.get_mut(&src).unwrap();
        for child in [first, second] {
            let mut placement = Block::of(BlockKind::ChildPage { page: child });
            placement.depth = 1;
            page.blocks.push(placement);
        }
        let id = page.blocks[0].id;
        let before = w.clone();
        for target in [src, second, record, new_id()] {
            assert!(move_to(&mut w, src, id, target).is_err());
            assert_eq!(w, before);
        }
        for page in [src, dst, second] {
            w.pages.get_mut(&page).unwrap().locked = true;
            let locked = w.clone();
            assert!(move_to(&mut w, src, id, dst).is_err());
            if page == src {
                assert!(duplicate(w.pages.get_mut(&src).unwrap(), id).is_err());
            }
            assert_eq!(w, locked);
            w.pages.get_mut(&page).unwrap().locked = false;
        }
    }
}
