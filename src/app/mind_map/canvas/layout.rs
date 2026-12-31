//! A tidy tree, with independent stacks on each side of the central topic.
//! Geometry is in map units. Panning and zooming never change saved offsets.
use std::collections::HashMap;

use eframe::egui::{Pos2, Rect, Vec2, vec2};

use super::cards::Card;
use crate::model::{Id, MapNode, MindMap, Page, Workspace};

const HORIZONTAL_GAP: f32 = 68.;
const GAP: f32 = 26.;

pub(super) struct Node<'a> {
    pub data: &'a MapNode,
    pub card: Card<'a>,
    pub parent: Option<usize>,
    pub branch: usize,
    pub rect: Rect,
    pub moving: bool,
    children: Vec<usize>,
    children_height: f32,
}

impl Node<'_> {
    fn span(&self) -> f32 {
        self.rect.height().max(self.children_height)
    }

    pub fn direction(&self) -> f32 {
        if self.branch == 0 || self.branch % 2 == 1 {
            1.
        } else {
            -1.
        }
    }
}

fn stack(sum: f32, height: f32) -> f32 {
    if sum == 0. {
        height
    } else {
        sum + GAP + height
    }
}

#[cfg(test)]
pub(super) fn arrange<'a>(
    page: &'a Page,
    map: &'a MindMap,
    workspace: &'a Workspace,
    drag: Option<(Id, Vec2)>,
    resize: Option<(Id, [u16; 2])>,
) -> Vec<Node<'a>> {
    arrange_with_previews(page, map, workspace, drag, resize, |_| None)
}

pub(super) fn arrange_with_previews<'a>(
    page: &'a Page,
    map: &'a MindMap,
    workspace: &'a Workspace,
    drag: Option<(Id, Vec2)>,
    resize: Option<(Id, [u16; 2])>,
    expanded: impl Fn(Id) -> Option<Id>,
) -> Vec<Node<'a>> {
    let index: HashMap<_, _> = map
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id, i))
        .collect();
    let root = index[&map.root];
    let mut nodes: Vec<_> = map
        .nodes
        .iter()
        .map(|data| Node {
            data,
            card: Card::default(),
            parent: data.parent.map(|p| index[&p]),
            branch: 0,
            rect: Rect::NOTHING,
            moving: false,
            children: vec![],
            children_height: 0.,
        })
        .collect();
    for block in &page.blocks {
        nodes[index[&map.owner(block.id)]]
            .card
            .push(block, workspace);
    }
    for i in 0..nodes.len() {
        if let Some(p) = nodes[i].parent {
            nodes[p].children.push(i);
        }
        let node = &mut nodes[i];
        node.card.finish(page, i == root);
        if let Some(target) = expanded(node.data.id) {
            node.card.expand(target, workspace);
        }
        let mut size = resize
            .filter(|(id, _)| *id == node.data.id)
            .map(|(_, size)| size)
            .or(node.data.size)
            .map_or_else(|| node.card.size(), |[w, h]| vec2(w as f32, h as f32));
        if node.card.is_expanded() {
            size = size.max(node.card.size());
        }
        node.rect = Rect::from_center_size(Pos2::ZERO, size);
    }

    // A parent may follow its children in storage after a move. Walking in
    // breadth-first order also avoids a recursion limit for deep branches.
    let mut order = vec![root];
    let mut cursor = 0;
    while cursor < order.len() {
        let i = order[cursor];
        order.extend_from_slice(&nodes[i].children);
        cursor += 1;
    }
    let mut sides = [0.; 2];
    for &i in order.iter().rev() {
        let mut sum = 0.;
        for (j, &child) in nodes[i].children.iter().enumerate() {
            let height = nodes[child].span();
            if i == root {
                sides[j % 2] = stack(sides[j % 2], height);
            } else {
                sum = stack(sum, height);
            }
        }
        nodes[i].children_height = sum;
    }
    for i in order {
        let node = &mut nodes[i];
        let mut delta = vec2(node.data.x as f32, node.data.y as f32);
        if let Some((id, offset)) = drag
            && id == node.data.id
        {
            node.moving = true;
            delta += offset;
        }
        node.rect = node.rect.translate(delta);
        let center = node.rect.center();
        let width = node.rect.width();
        let mut tops = if i == root {
            [-sides[0] / 2., -sides[1] / 2.]
        } else {
            [-node.children_height / 2.; 2]
        };
        for j in 0..nodes[i].children.len() {
            let child = nodes[i].children[j];
            let side = if i == root { j % 2 } else { 0 };
            nodes[child].branch = if i == root { j + 1 } else { nodes[i].branch };
            nodes[child].moving = nodes[i].moving;
            let child = &mut nodes[child];
            let spacing = HORIZONTAL_GAP + (width + child.rect.width()) * 0.5;
            let shift = vec2(spacing * child.direction(), tops[side] + child.span() / 2.);
            child.rect = Rect::from_center_size(center + shift, child.rect.size());
            tops[side] += child.span() + GAP;
        }
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, BlockKind};

    #[test]
    fn balanced_branches_move_together_even_after_reparenting() {
        let mut page = Page::new_mind_map("Garden");
        let root = page.mind_map.as_ref().unwrap().root;
        let mut child = |p| {
            page.add_map_node(p, Block::of(BlockKind::Paragraph))
                .unwrap()
        };
        let a = child(root);
        let leaf = child(a);
        let b = child(root);
        let c = child(root);
        for _ in 0..8 {
            child(c);
        }
        assert!(page.mind_map.as_mut().unwrap().reparent(leaf, b));
        let map = page.mind_map.as_ref().unwrap();
        let workspace = Workspace::default();
        let before = arrange(&page, map, &workspace, None, None);
        for (i, n) in before.iter().enumerate() {
            assert!(
                before[..i]
                    .iter()
                    .all(|other| !other.rect.intersects(n.rect))
            );
        }
        assert!(before[1].rect.left() > 0. && before[3].rect.right() < 0.);
        assert!(before[2].rect.right() < before[3].rect.left());
        let delta = vec2(-55., 101.);
        let after = arrange(&page, map, &workspace, Some((b, delta)), None);
        for (old, new) in before.iter().zip(after) {
            let moved = old.data.id == b || old.data.id == leaf;
            assert_eq!(new.moving, moved);
            assert_eq!(
                new.rect,
                if moved {
                    old.rect.translate(delta)
                } else {
                    old.rect
                }
            );
        }
    }
}
