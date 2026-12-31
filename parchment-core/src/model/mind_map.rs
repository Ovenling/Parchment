use super::*;

/// Node IDs are local to a page. Offsets are relative to the automatic layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapNode {
    pub id: Id,
    pub parent: Option<Id>,
    pub x: i32,
    pub y: i32,
    /// Custom width and height in map units. Omit for automatic sizing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[u16; 2]>,
}

impl MapNode {
    pub const MIN_SIZE: [u16; 2] = [144, 60];
    pub const MAX_SIZE: [u16; 2] = [720, 720];

    pub fn clamp_size([width, height]: [u16; 2]) -> [u16; 2] {
        [
            width.clamp(Self::MIN_SIZE[0], Self::MAX_SIZE[0]),
            height.clamp(Self::MIN_SIZE[1], Self::MAX_SIZE[1]),
        ]
    }
}

/// Blocks remain in Page::blocks, including their original order, IDs, and media.
/// Only non-root assignments need storing. A block appended by another editor
/// therefore remains visible even when that editor has no concept of a map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MindMap {
    pub root: Id,
    pub nodes: Vec<MapNode>,
    pub owners: BTreeMap<Id, Id>,
}

impl Default for MindMap {
    fn default() -> Self {
        let root = new_id();
        Self {
            root,
            nodes: vec![MapNode {
                id: root,
                parent: None,
                x: 0,
                y: 0,
                size: None,
            }],
            owners: BTreeMap::new(),
        }
    }
}

impl MindMap {
    pub fn owner(&self, block: Id) -> Id {
        self.owners.get(&block).copied().unwrap_or(self.root)
    }

    pub fn reparent(&mut self, node: Id, parent: Id) -> bool {
        if node == self.root || node == parent {
            return false;
        }
        let parents: BTreeMap<_, _> = self.nodes.iter().map(|n| (n.id, n.parent)).collect();
        let mut cursor = parent;
        let mut seen = BTreeSet::from([node]);
        while cursor != self.root {
            if !seen.insert(cursor) {
                return false;
            }
            let Some(Some(next)) = parents.get(&cursor) else {
                return false;
            };
            cursor = *next;
        }
        let Some(moved) = self.nodes.iter_mut().find(|n| n.id == node) else {
            return false;
        };
        if moved.parent == Some(parent) {
            return false;
        }
        moved.parent = Some(parent);
        // The previous offset was relative to another branch's layout.
        moved.x = 0;
        moved.y = 0;
        true
    }

    pub(super) fn validate(&self, blocks: &[Block]) -> Result<()> {
        let mut parents = BTreeMap::new();
        for node in &self.nodes {
            ensure!(
                node.size
                    .is_none_or(|size| MapNode::clamp_size(size) == size),
                "Invalid mind map node size"
            );
            ensure!(
                parents.insert(node.id, node.parent).is_none(),
                "Duplicate mind map node"
            );
        }
        ensure!(
            parents.get(&self.root) == Some(&None),
            "Invalid mind map root"
        );
        // Check each path to the root once, without recursing into untrusted data.
        let mut checked = BTreeSet::from([self.root]);
        let mut path = BTreeSet::new();
        for mut id in parents.keys().copied() {
            while !checked.contains(&id) {
                ensure!(path.insert(id), "Mind map contains a cycle");
                let Some(Some(parent)) = parents.get(&id) else {
                    anyhow::bail!("Mind map node has no path to its root");
                };
                id = *parent;
            }
            checked.extend(path.iter().copied());
            path.clear();
        }
        let ids: BTreeSet<_> = blocks.iter().map(|b| b.id).collect();
        ensure!(
            self.owners
                .iter()
                .all(|(block, node)| ids.contains(block) && parents.contains_key(node)),
            "Invalid mind map block assignment"
        );
        Ok(())
    }
}

impl Page {
    pub fn new_mind_map(title: impl Into<String>) -> Self {
        Self {
            mind_map: Some(MindMap::default()),
            ..Self::new(title)
        }
    }

    pub fn add_map_node(&mut self, parent: Id, block: Block) -> Option<Id> {
        let map = self.mind_map.as_mut()?;
        if !map.nodes.iter().any(|node| node.id == parent)
            || self.blocks.iter().any(|b| b.id == block.id)
        {
            return None;
        }
        let id = new_id();
        map.nodes.push(MapNode {
            id,
            parent: Some(parent),
            x: 0,
            y: 0,
            size: None,
        });
        map.owners.insert(block.id, id);
        self.blocks.push(block);
        Some(id)
    }

    /// Remove just this node's content. Its children stay in the map.
    pub fn remove_map_node(&mut self, node: Id) -> bool {
        let Some(map) = self.mind_map.as_mut() else {
            return false;
        };
        if node == map.root {
            return false;
        }
        let Some(parent) = map
            .nodes
            .iter()
            .find(|n| n.id == node)
            .and_then(|n| n.parent)
        else {
            return false;
        };
        map.nodes.retain(|n| n.id != node);
        for child in &mut map.nodes {
            if child.parent == Some(node) {
                child.parent = Some(parent);
            }
        }
        let removed: Vec<_> = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| (map.owner(block.id) == node).then_some(index))
            .collect();
        for index in removed.into_iter().rev() {
            self.remove_block(index);
        }
        true
    }

    /// Bulk edits can remove blocks without calling remove_block.
    pub fn prune_map_owners(&mut self) {
        if let Some(map) = &mut self.mind_map {
            let ids: BTreeSet<_> = self.blocks.iter().map(|b| b.id).collect();
            map.owners.retain(|block, _| ids.contains(block));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_refuse_cycles_and_removing_a_node_promotes_its_children() -> Result<()> {
        let mut page = Page::new_mind_map("Plan");
        let root = page.mind_map.as_ref().unwrap().root;
        let first = page
            .add_map_node(root, Block::of(BlockKind::Bullet))
            .unwrap();
        let extra = Block::of(BlockKind::Heading3);
        page.mind_map
            .as_mut()
            .unwrap()
            .owners
            .insert(extra.id, first);
        page.blocks.push(extra);
        let mut leaf = Block::of(BlockKind::Checklist { checked: true });
        leaf.depth = 1;
        let last = page.add_map_node(root, leaf.clone()).unwrap();
        let map = page.mind_map.as_mut().unwrap();
        map.nodes[2].size = Some([352, 108]);
        map.nodes[2].x = 25;
        map.nodes[2].y = -42;
        assert!(!map.reparent(last, root));
        assert_eq!((map.nodes[2].x, map.nodes[2].y), (25, -42));
        assert!(map.reparent(last, first));
        assert_eq!((map.nodes[2].x, map.nodes[2].y), (0, 0));
        assert_eq!(map.nodes[2].size, Some([352, 108]));
        assert!(!map.reparent(first, last));
        assert!(!map.reparent(last, new_id()));
        assert!(!map.reparent(root, last));
        assert!(!page.remove_map_node(root));
        assert!(page.remove_map_node(first));
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.blocks[1], leaf);
        page.blocks.push(Block::of(BlockKind::Quote));
        let map = page.mind_map.as_ref().unwrap();
        assert_eq!(map.owner(page.blocks[2].id), root);
        assert_eq!(map.owner(leaf.id), last);
        assert_eq!(map.nodes[1].parent, Some(root));
        assert_eq!(map.owners.len(), 1);
        map.validate(&page.blocks)?;
        page.blocks.remove(1);
        page.prune_map_owners();
        assert!(page.mind_map.unwrap().owners.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_roots_cycles_and_orphan_assignments_fail_validation() {
        let mut page = Page::new_mind_map("Ideas");
        let root = page.mind_map.as_ref().unwrap().root;
        let first = page
            .add_map_node(root, Block::of(BlockKind::Quote))
            .unwrap();
        let last = page
            .add_map_node(first, Block::of(BlockKind::Paragraph))
            .unwrap();
        let map = page.mind_map.as_mut().unwrap();
        map.nodes[1].parent = Some(last);
        assert!(map.validate(&page.blocks).is_err());
        map.nodes[1].parent = None;
        assert!(map.validate(&page.blocks).is_err());
        map.nodes[1].parent = Some(root);
        map.owners.insert(page.blocks[1].id, new_id());
        assert!(map.validate(&page.blocks).is_err());
        map.owners.insert(page.blocks[1].id, first);
        map.owners.insert(new_id(), first);
        assert!(map.validate(&page.blocks).is_err());
    }

    #[test]
    fn copies_templates_imports_and_trash_keep_embeds_and_membership_consistent() -> Result<()> {
        let mut workspace = Workspace::default();
        let page = Page::new_mind_map("Project");
        let id = page.id;
        let root = page.mind_map.as_ref().unwrap().root;
        workspace.pages.insert(id, page);
        let child = workspace.add_page("Source", Some(id));
        let selected = Block::of(BlockKind::Quote);
        let selected_id = selected.id;
        workspace.pages.get_mut(&child).unwrap().blocks = vec![Block::in_layout(vec![selected])];
        let mut embed = Block::of(BlockKind::PageEmbed { page: Some(child) });
        embed.embedded_blocks.push(selected_id);
        let node = workspace
            .pages
            .get_mut(&id)
            .unwrap()
            .add_map_node(root, embed.clone())
            .unwrap();
        assert_eq!(workspace.page_links(), vec![(id, embed.id, child)]);
        let template = workspace.save_template(id, "Blueprint", true)?;
        let copied = workspace.duplicate(id, true)?;
        let made = workspace.use_template(template, None)?;
        let source_id = new_id();
        workspace.library.workspace_id = Some(source_id);
        let mut destination = Workspace::default();
        destination.merge_from(&workspace, source_id)?;
        let check = |w: &Workspace, copy: Id| {
            let p = &w.pages[&copy];
            let b = &p.blocks[1];
            let BlockKind::PageEmbed { page: Some(target) } = b.kind else {
                panic!("missing embed")
            };
            assert_ne!(b.id, embed.id);
            assert_ne!(target, child);
            assert_eq!(w.parent(target), Some(copy));
            assert_eq!(p.mind_map.as_ref().unwrap().owner(b.id), node);
            let selection = w.pages[&target].selected_blocks(&b.embedded_blocks);
            assert_eq!(selection.len(), 1);
            assert_eq!(selection[0].kind, BlockKind::Quote);
            assert_ne!(selection[0].id, selected_id);
        };
        check(&workspace, copied);
        check(&workspace, made);
        for page in destination.pages.values().filter(|p| p.mind_map.is_some()) {
            check(&destination, page.id);
        }
        workspace.pages.get_mut(&child).unwrap().trashed = true;
        assert!(
            !workspace
                .page_links()
                .iter()
                .any(|(_, _, target)| *target == child)
        );
        workspace.restore_item(child);
        assert_eq!(
            workspace.pages[&id].blocks[1].embedded_blocks,
            [selected_id]
        );
        workspace.pages.get_mut(&child).unwrap().trashed = true;
        workspace.delete_forever(None)?;
        assert_eq!(
            workspace.pages[&id].blocks[1].kind,
            BlockKind::PageEmbed { page: None }
        );
        assert!(workspace.pages[&id].blocks[1].embedded_blocks.is_empty());
        workspace.validate()
    }
}
