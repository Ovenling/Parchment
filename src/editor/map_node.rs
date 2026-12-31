//! Node-local projections shared by the editor, map canvas, and delayed
//! operations. A transfer must never capture blocks from the next branch.
use crate::model::{Block, BlockKind, Id, Page};

pub(crate) fn owner(page: &Page, block: Id) -> Option<Id> {
    let map = page.mind_map.as_ref()?;
    let top = page.blocks.iter().find(|b| {
        b.id == block
            || b.widget.as_ref().is_some_and(|w| {
                w.panels()
                    .iter()
                    .any(|p| p.find_block(|child| child.id == block).is_some())
            })
    })?;
    Some(map.owner(top.id))
}

// Page copies retain their local node IDs. Empty editors need different
// placeholder block IDs in each copy, even before the first keystroke.
pub(crate) fn placeholder(page: Id, node: Id) -> Id {
    Id::from_u128(page.as_u128() ^ node.as_u128().rotate_left(37))
}

fn empty_block(page: Id, node: Id) -> Block {
    Block {
        id: placeholder(page, node),
        ..Block::of(BlockKind::Paragraph)
    }
}

/// Keep the outer ID so links, file jobs and interactive widgets address
/// the real page. The editor only sees this node's blocks.
pub(crate) fn draft(page: &Page, node: Id) -> Page {
    let map = page.mind_map.as_ref().expect("map editor needs a map");
    let mut blocks: Vec<_> = page
        .blocks
        .iter()
        .filter(|b| map.owner(b.id) == node)
        .cloned()
        .collect();
    if blocks.is_empty() {
        // An empty branch (e.g. after moving its last block) is still editable.
        // Give the placeholder a stable ID and persist it only after an edit.
        blocks.push(empty_block(page.id, node));
    }
    Page {
        id: page.id,
        title: page.title.clone(),
        icon: page.icon.clone(),
        blocks,
        position: page.position,
        parent: page.parent,
        locked: page.locked,
        trashed: page.trashed,
        wide: true,
        cover: None,
        mind_map: None,
    }
}

pub(crate) fn apply(page: &mut Page, node: Id, draft: Page) {
    if !page.locked {
        replace_node(page, node, draft);
    }
}

// Also used on an isolated display copy for temporary folds in locked pages.
pub(crate) fn replace_node(page: &mut Page, node: Id, draft: Page) {
    let Some(map) = page.mind_map.as_mut() else {
        return;
    };
    if !map.nodes.iter().any(|n| n.id == node) {
        return;
    }
    let mut original = page.blocks.iter().filter(|b| map.owner(b.id) == node);
    if original.clone().eq(&draft.blocks)
        || (original.next().is_none() && draft.blocks == [empty_block(page.id, node)])
    {
        return;
    }
    let pos = page
        .blocks
        .iter()
        .position(|b| map.owner(b.id) == node)
        .unwrap_or(page.blocks.len());
    page.blocks.retain(|b| map.owner(b.id) != node);
    map.owners.retain(|_, n| *n != node);
    if node != map.root {
        map.owners.extend(draft.blocks.iter().map(|b| (b.id, node)));
    }
    page.blocks.splice(pos..pos, draft.blocks);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::Collection,
        model::{Attachment, RichText, new_id},
        storage::Store,
        theme,
    };
    use std::sync::Arc;

    #[test]
    fn every_block_kind_survives_a_node_edit_and_reopen() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("map.sqlite3");
        let (mut store, before, _) = Store::open(&path)?;
        let mut w = before.clone();
        let mut map = Page::new_mind_map("Field notes");
        let root = map.mind_map.as_ref().unwrap().root;
        let reference = w.add_page("Reference", None);
        let child = w.add_page("Child", None);
        w.pages.get_mut(&child).unwrap().parent = Some(map.id);
        let db = Collection::new("Observations");
        let view = db.views[0].id;
        w.collections.insert(db.id, db);
        let node = map
            .add_map_node(root, Block::of(BlockKind::Heading1))
            .unwrap();
        let other = map
            .add_map_node(root, Block::of(BlockKind::Bullet))
            .unwrap();
        let neighbor = draft(&map, other);
        let mut doc = draft(&map, node);
        doc.blocks[0].text = RichText::from_plain("Study");
        let kinds = super::super::COMMANDS
            .iter()
            .filter_map(|(_, kind, _)| *kind)
            .chain([
                BlockKind::ChildPage { page: child },
                BlockKind::PageEmbed {
                    page: Some(reference),
                },
                BlockKind::PageLink {
                    page: Some(reference),
                },
                BlockKind::DatabaseView { view },
                BlockKind::File,
                BlockKind::Image { width: Some(80) },
            ]);
        for kind in kinds {
            let mut b = Block::of(kind);
            if matches!(kind, BlockKind::File | BlockKind::Image { .. }) {
                b.attachment = Some(Arc::new(Attachment {
                    name: "file.png".into(),
                    bytes: theme::WINDOW_ICON.into(),
                }));
            }
            doc.blocks.push(b);
        }
        let inner = Block::of(BlockKind::Code {
            language: crate::syntax::Language::Rust,
        });
        let inner_id = inner.id;
        doc.blocks.push(Block::in_layout(vec![inner]));
        apply(&mut map, node, doc.clone());
        let id = map.id;
        w.pages.insert(id, map);
        w.validate()?;
        store.save(&before, &w, Some(id))?;
        drop(store);
        let (_, loaded, _) = Store::open(&path)?;
        let page = &loaded.pages[&id];
        assert_eq!(draft(page, node), doc);
        assert_eq!(draft(page, other), neighbor);
        assert_eq!(owner(page, inner_id), Some(node));
        Ok(())
    }

    #[test]
    fn placeholder_is_stable_per_copy_and_never_persisted_by_viewing() {
        let mut page = Page::new_mind_map("Plan");
        let root = page.mind_map.as_ref().unwrap().root;
        let node = page
            .add_map_node(root, Block::of(BlockKind::Paragraph))
            .unwrap();
        page.remove_block(1);
        let before = page.clone();
        let doc = draft(&page, node);
        assert_eq!(doc, draft(&page, node));
        apply(&mut page, node, doc.clone());
        assert_eq!(page, before);
        let copy = Page {
            id: new_id(),
            ..page.clone()
        };
        assert_ne!(draft(&copy, node).blocks[0].id, doc.blocks[0].id);
        let mut changed = doc;
        changed.blocks[0].kind = BlockKind::Bullet;
        page.locked = true;
        apply(&mut page, node, changed);
        assert_eq!(page.blocks, before.blocks);
    }
}
