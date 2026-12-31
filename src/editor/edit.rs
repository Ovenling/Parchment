use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::*;

pub(super) fn editable(kind: BlockKind) -> bool {
    !matches!(
        kind,
        BlockKind::Divider
            | BlockKind::Widget(_)
            | BlockKind::Image { .. }
            | BlockKind::File
            | BlockKind::TableOfContents
            | BlockKind::DatabaseView { .. }
            | BlockKind::PageLink { .. }
            | BlockKind::PageEmbed { .. }
            | BlockKind::ChildPage { .. }
    )
}

pub(super) fn plain_text(kind: BlockKind) -> bool {
    matches!(kind, BlockKind::Code { .. } | BlockKind::Bookmark)
}

pub(super) fn clipboard_text(blocks: &[Block]) -> String {
    blocks
        .iter()
        .map(|block| {
            if let BlockKind::PageEmbed { page: Some(id) } = block.kind {
                return crate::markdown_io::embed_url(id, &block.embedded_blocks);
            }
            let caption = block.text.plain();
            if let Some(widget) = &block.widget {
                let text = crate::widgets::block_text(block);
                return if text.trim().is_empty() {
                    widget.kind().label().to_owned()
                } else {
                    text
                };
            }
            match &block.attachment {
                Some(file) if caption.is_empty() => file.name.clone(),
                Some(file) => format!("{} — {caption}", file.name),
                None => caption,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn has_folded_children(blocks: &[Block], i: usize) -> bool {
    blocks[i].is_collapsed() && subtree_end(blocks, i) > i + 1
}

/// Traverse only the expanded outline. Use the same sequence for rendering,
/// keyboard navigation and selection operations.
pub(super) fn visible(blocks: &[Block]) -> impl Iterator<Item = usize> {
    let mut next = 0;
    std::iter::from_fn(move || {
        let block = blocks.get(next)?;
        let i = next;
        next = if block.is_collapsed() {
            subtree_end(blocks, i)
        } else {
            i + 1
        };
        Some(i)
    })
}

pub(super) fn expand_ancestors(page: &mut Page, i: usize) {
    // Unfold only regular sections containing the target. Inline outlines
    // are defined by heading level, independently of indentation.
    for j in 0..i {
        if page.blocks[j].folded
            && page.blocks[j].kind.regular_heading()
            && subtree_end(&page.blocks, j) > i
        {
            page.blocks[j].folded = false;
        }
    }
    let mut depth = page.blocks[i].depth;
    for ancestor in page.blocks[..i].iter_mut().rev() {
        if depth == 0 {
            break;
        }
        if ancestor.depth < depth {
            if let Some(collapsed) = ancestor.kind.collapsed_mut() {
                *collapsed = false;
            }
            depth = ancestor.depth;
        }
    }
}

pub(super) fn list(kind: BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Checklist { .. } | BlockKind::Numbered | BlockKind::Bullet
    )
}

pub(super) fn index(page: &Page, id: Id) -> Option<usize> {
    page.blocks.iter().position(|block| block.id == id)
}

pub(super) fn bounds(
    page: &Page,
    selection: Selection,
) -> Option<((usize, usize), (usize, usize))> {
    let resolve = |point: Point| {
        let i = index(page, point.block)?;
        editable(page.blocks[i].kind).then(|| (i, point.offset.min(page.blocks[i].text.len())))
    };
    let a = resolve(selection.anchor)?;
    let b = resolve(selection.focus)?;
    Some(if a <= b { (a, b) } else { (b, a) })
}

pub(super) fn selected_range(
    start: (usize, usize),
    end: (usize, usize),
    i: usize,
    len: usize,
) -> Range<usize> {
    if !(start.0..=end.0).contains(&i) {
        return 0..0;
    }
    (if start.0 == i { start.1 } else { 0 })..(if end.0 == i { end.1 } else { len })
}

/// Return a scalar offset at a user-perceived character or word boundary.
pub(super) fn step(text: &str, at: usize, forward: bool, word: bool) -> usize {
    let mut ends = vec![0];
    let mut offset = 0;
    if word {
        for segment in text.split_word_bounds() {
            offset += segment.chars().count();
            if !segment.trim().is_empty() {
                ends.push(offset)
            }
        }
        ends.push(offset);
    } else {
        for segment in text.graphemes(true) {
            offset += segment.chars().count();
            ends.push(offset);
        }
    }
    if forward {
        ends.into_iter().find(|n| *n > at).unwrap_or(offset)
    } else {
        ends.into_iter().rev().find(|n| *n < at).unwrap_or(0)
    }
}

pub(super) fn snap(text: &str, at: usize) -> usize {
    if at == 0 {
        return 0;
    }
    step(text, at - 1, true, false)
}

pub(super) fn subtree_end(blocks: &[Block], at: usize) -> usize {
    let depth = blocks[at].depth;
    if blocks[at].folded && blocks[at].kind.regular_heading() {
        let level = blocks[at].kind.heading_level().unwrap() as u8;
        return (at + 1..blocks.len())
            .find(|&i| {
                let next = &blocks[i];
                next.depth < depth
                    || (next.depth == depth
                        && next.kind.heading_level().is_some_and(|l| l as u8 <= level))
            })
            .unwrap_or(blocks.len());
    }
    at + 1
        + blocks[at + 1..]
            .iter()
            .take_while(|block| block.depth > depth)
            .count()
}

impl Editor {
    pub(super) fn toggle(&mut self, page: &mut Page, i: usize) {
        let block = &mut page.blocks[i];
        if let Some(collapsed) = if block.kind.regular_heading() {
            Some(&mut block.folded)
        } else {
            block.kind.collapsed_mut()
        } {
            *collapsed = !*collapsed;
            let block = &page.blocks[i];
            self.set_point(block.id, block.text.len(), false);
            self.slash = None;
            self.request_focus = true;
        }
    }

    pub(super) fn add_task(&mut self, page: &mut Page, i: usize) {
        self.add_child_block(page, i, BlockKind::Checklist { checked: false });
    }

    pub(super) fn add_child_block(&mut self, page: &mut Page, i: usize, kind: BlockKind) {
        let next = subtree_end(&page.blocks, i);
        let mut item = Block::of(kind);
        item.depth = page.blocks[i].depth.saturating_add(1);
        self.insert_at(page, next, item);
    }

    pub(super) fn exit_block(&mut self, page: &mut Page, i: usize) {
        let next = subtree_end(&page.blocks, i);
        let depth = page.blocks[i].depth;
        if !page.blocks.get(next).is_some_and(|b| {
            b.depth == depth && b.kind == BlockKind::Paragraph && b.text.is_empty()
        }) {
            let mut line = Block::of(BlockKind::Paragraph);
            line.depth = depth;
            page.blocks.insert(next, line);
        }
        self.focus_block(page.blocks[next].id);
    }

    pub(super) fn can_format(&self, page: &Page) -> bool {
        self.selection
            .and_then(|s| bounds(page, s))
            .is_some_and(|((first, _), (last, _))| {
                let blocks = &page.blocks[first..=last];
                visible(blocks).any(|i| editable(blocks[i].kind) && !plain_text(blocks[i].kind))
            })
    }

    pub(super) fn selected_marks(&self, page: &Page) -> Marks {
        if self
            .selection
            .and_then(|s| bounds(page, s))
            .is_some_and(|((i, _), _)| plain_text(page.blocks[i].kind))
        {
            return Marks::default();
        }
        self.typing
            .clone()
            .or_else(|| {
                let (start @ (i, at), end) = bounds(page, self.selection?)?;
                // marks_at inherits from the previous character at a run
                // boundary. A range instead shows its first selected glyph.
                let offset = at + usize::from(start != end && at < page.blocks[i].text.len());
                Some(page.blocks[i].text.marks_at(offset))
            })
            .unwrap_or_default()
    }

    pub(super) fn set_point(&mut self, block: Id, offset: usize, extend: bool) {
        self.auto_after_footnotes = false;
        let focus = Point { block, offset };
        let anchor = self
            .selection
            .filter(|_| extend)
            .map_or(focus, |s| s.anchor);
        self.paste_offer = None;
        if self
            .bookmark_draft
            .as_ref()
            .is_some_and(|draft| draft.id != block)
        {
            self.bookmark_draft = None;
        }
        self.selection = Some(Selection {
            anchor,
            focus,
            scope: SelectionScope::Text,
        });
        self.typing = None;
        self.preedit.clear();
        self.reveal = true;
    }

    pub(super) fn erase_range(&mut self, page: &mut Page) -> Option<(usize, usize)> {
        if let Some(range) = self.selection?.block_range(page) {
            // Ownership lives on the child pages, independently of these links.
            let i = range.start;
            let mut empty = Block::of(BlockKind::Paragraph);
            empty.depth = page.blocks[i].depth;
            self.set_point(empty.id, 0, false);
            page.blocks.splice(range, [empty]);
            return Some((i, 0));
        }
        let ((first, from), (last, to)) = bounds(page, self.selection?)?;
        if first == last {
            if from != to {
                page.blocks[first]
                    .text
                    .replace(from..to, RichText::default());
            }
        } else {
            let tail = page.blocks[last]
                .text
                .slice(to..page.blocks[last].text.len());
            let head = &mut page.blocks[first].text;
            head.replace(from..head.len(), RichText::default());
            // A text selection may cross an embedded view or child page. Keep those
            // placements and the trailing text on the same sides of the embed.
            // A collapsed toggle also protects its hidden descendants. Don't
            // join across a code or bookmark boundary and lose the block type.
            let remove: Vec<_> = visible(&page.blocks[first..last])
                .skip(1)
                .map(|offset| first + offset)
                .filter(|&i| editable(page.blocks[i].kind) && !has_folded_children(&page.blocks, i))
                .collect();
            if remove.len() != last - first - 1
                || has_folded_children(&page.blocks, last)
                || plain_text(page.blocks[first].kind)
                || plain_text(page.blocks[last].kind)
            {
                page.blocks[last].text = tail;
                for i in remove.into_iter().rev() {
                    page.blocks.remove(i);
                }
            } else {
                page.blocks[first].text.append(tail);
                page.blocks.drain(first + 1..=last);
            }
        }
        self.set_point(page.blocks[first].id, from, false);
        Some((first, from))
    }

    pub(super) fn insert_text(&mut self, page: &mut Page, text: &str) {
        let marks = self.selected_marks(page);
        if let Some((i, at)) = self.erase_range(page) {
            let input = RichText::with_marks(text, marks.clone());
            let pos = at + input.len();
            page.blocks[i].text.replace(at..at, input);
            self.set_point(page.blocks[i].id, pos, false);
            self.typing = Some(marks);
        }
    }

    pub(super) fn split(&mut self, page: &mut Page) {
        let marks = self.selected_marks(page);
        let Some((i, at)) = self.erase_range(page) else {
            return;
        };
        // Enter on the last empty child leaves the section and its list marker.
        let block = &page.blocks[i];
        if block.depth > 0
            && block.text.is_empty()
            && page
                .blocks
                .get(i + 1)
                .is_none_or(|next| next.depth < block.depth)
            && (block.kind == BlockKind::Paragraph
                || list(block.kind)
                    && page.blocks[..i]
                        .iter()
                        .rev()
                        .find(|b| b.depth < block.depth)
                        .is_some_and(|parent| {
                            matches!(parent.kind, BlockKind::Callout { .. })
                                || parent.kind == BlockKind::Progress
                                    && matches!(block.kind, BlockKind::Checklist { .. })
                        }))
        {
            page.blocks[i].kind = BlockKind::Paragraph;
            page.blocks[i].reminder = None;
            page.blocks[i].depth -= 1;
            return;
        }
        let insertion = if block.progress.is_some() {
            subtree_end(&page.blocks, i)
        } else {
            i + 1
        };
        let block = &mut page.blocks[i];
        if list(block.kind) && block.text.is_empty() {
            if block.depth > 0 {
                block.depth -= 1;
            } else {
                block.kind = BlockKind::Paragraph;
                block.reminder = None;
            }
            return;
        }
        let kind = match block.kind {
            BlockKind::Checklist { .. } | BlockKind::Progress if block.progress.is_none() => {
                BlockKind::Checklist { checked: false }
            }
            BlockKind::Bullet | BlockKind::Numbered => block.kind,
            _ => BlockKind::Paragraph,
        };
        let mut next = Block::of(kind);
        next.depth = block.depth;
        block.folded = false;
        if kind == block.kind {
            next.background = block.background;
        }
        if let Some(collapsed) = block.kind.collapsed_mut() {
            *collapsed = false;
            next.depth = next.depth.saturating_add(1);
        } else if (block.kind == BlockKind::Progress && block.progress.is_none())
            || matches!(block.kind, BlockKind::Callout { .. })
        {
            next.depth = next.depth.saturating_add(1);
        }
        next.text = block.text.slice(at..block.text.len());
        block.text = block.text.slice(0..at);
        self.set_point(next.id, 0, false);
        self.typing = Some(marks);
        page.blocks.insert(insertion, next);
    }

    pub(super) fn copy_blocks(&self, page: &Page) -> Vec<Block> {
        if let Some(range) = self.selection.and_then(|s| s.block_range(page)) {
            let mut copy = Page::new("");
            copy.blocks = page.blocks[range].to_vec();
            copy.visit_blocks_mut(&mut |block| {
                // Only the original placement owns the child, including
                // placements inside columns and inactive tabs.
                if let BlockKind::ChildPage { page } = block.kind {
                    block.kind = BlockKind::PageLink { page: Some(page) };
                }
            });
            return copy.blocks;
        }
        let Some((from, to)) = self.selection.and_then(|s| bounds(page, s)) else {
            return Vec::new();
        };
        if from == to {
            return Vec::new();
        }
        let blocks = &page.blocks[from.0..=to.0];
        visible(blocks)
            .map(|n| (n, &blocks[n]))
            .filter(|(_, b)| editable(b.kind))
            .map(|(n, b)| {
                let mut part = b.clone();
                part.text = b
                    .text
                    .slice(selected_range(from, to, from.0 + n, b.text.len()));
                part
            })
            .collect()
    }

    pub(super) fn paste(&mut self, page: &mut Page, text: &str) {
        let plain = text.replace("\r\n", "\n").replace('\r', "\n");
        let from_app = self.clip.as_ref().filter(|(preview, _)| *preview == plain);
        // A different tab has no local rich clipboard. Only an explicit
        // block selector pasted into a blank paragraph is a live embed.
        if from_app.is_none()
            && plain.starts_with("parchment://page/")
            && let Some(i) = self
                .selection
                .filter(|s| !s.structural())
                .and_then(|s| index(page, s.focus.block))
            && page.blocks[i].kind == BlockKind::Paragraph
            && page.blocks[i].text.is_empty()
            && let Some(embed) = crate::markdown_io::page_embed(plain.trim_end())
            && !embed.embedded_blocks.is_empty()
            && matches!(embed.kind,BlockKind::PageEmbed {page:Some(id)} if id!=page.id)
        {
            self.paste_blocks(page, vec![embed], true);
            return;
        }
        if let Some(((first, _), _)) = self
            .selection
            .filter(|s| !s.structural())
            .and_then(|s| bounds(page, s))
            && (plain_text(page.blocks[first].kind)
                || (page.blocks[first].kind == BlockKind::Quote && from_app.is_none()))
        {
            self.insert_text(page, &plain);
            return;
        }
        let marks = self.selected_marks(page);
        let parts = from_app.map(|(_, parts)| parts.clone()).unwrap_or_else(|| {
            plain
                .split('\n')
                .map(|line| {
                    let mut b = Block::of(BlockKind::Paragraph);
                    b.text = RichText::with_marks(line, marks.clone());
                    b
                })
                .collect()
        });
        let internal = from_app.is_some();
        self.paste_blocks(page, parts, internal);
    }

    pub(super) fn paste_blocks(&mut self, page: &mut Page, mut parts: Vec<Block>, internal: bool) {
        let Some((i, at)) = self.erase_range(page) else {
            return;
        };
        if internal && parts.iter().any(|b| !editable(b.kind) || b.is_collapsed()) {
            // Keep structural blocks intact, including leading/trailing embeds
            // and folded descendants. Leave a writable row for the caret.
            let mut blocks = parts;
            footnotes::remap(&mut blocks);
            crate::model::remap_blocks(&mut blocks, None);
            let len = blocks.len();
            if at > 0 {
                self.split(page);
            }
            let pos = i + usize::from(at > 0);
            // Copying an entire note into a new page should not add another
            // empty paragraph on each round trip.
            let replace_blank = page.blocks[pos].kind == BlockKind::Paragraph
                && page.blocks[pos].text.is_empty()
                && visible(&blocks).last() == Some(len - 1)
                && editable(blocks[len - 1].kind)
                && blocks[len - 1].kind != BlockKind::Bookmark;
            page.blocks
                .splice(pos..pos + usize::from(replace_blank), blocks);
            let end = &page.blocks[pos + len - usize::from(replace_blank)];
            self.set_point(
                end.id,
                if replace_blank { end.text.len() } else { 0 },
                false,
            );
            return;
        }
        if internal && parts.len() > 1 {
            crate::model::remap_blocks(&mut parts, Some(page.blocks[i].id));
        }
        let mut pieces = parts.into_iter();
        let Some(first) = pieces.next() else { return };
        let block = &mut page.blocks[i];
        let tail = block.text.slice(at..block.text.len());
        let copy_kind = internal && block.text.is_empty();
        if copy_kind {
            block.kind = first.kind;
            block.background = first.background;
            block.callout_icon = first.callout_icon;
            block.progress = first.progress;
            block.folded = first.folded;
            block.reminder = first.reminder;
            block.depth = first.depth;
            block.bookmark = first.bookmark;
        }
        block.text = block.text.slice(0..at);
        block.text.append(first.text);
        let mut end = i;
        let depth = block.depth;
        for mut item in pieces {
            if !internal {
                item.depth = depth;
            }
            end += 1;
            page.blocks.insert(end, item);
        }
        let last = &mut page.blocks[end];
        let cursor = last.text.len();
        if plain_text(last.kind) {
            last.text.append(RichText::from_plain(tail.plain()));
        } else {
            last.text.append(tail);
        }
        self.set_point(last.id, cursor, false);
    }

    pub(super) fn apply_marks(&mut self, page: &mut Page, mut apply: impl FnMut(&mut Marks)) {
        if page.locked {
            return;
        }
        let Some((start, end)) = self.selection.and_then(|s| bounds(page, s)) else {
            return;
        };
        if start == end {
            if plain_text(page.blocks[start.0].kind) {
                return;
            }
            let mut marks = self.selected_marks(page);
            apply(&mut marks);
            self.typing = Some(marks);
            return;
        }
        let range = &mut page.blocks[start.0..=end.0];
        for offset in visible(range).collect::<Vec<_>>() {
            let i = start.0 + offset;
            let block = &mut range[offset];
            if editable(block.kind) && !plain_text(block.kind) {
                block
                    .text
                    .format(selected_range(start, end, i, block.text.len()), &mut apply);
            }
        }
    }

    pub(super) fn indent(&mut self, page: &mut Page, i: usize, inward: bool) {
        let depth = page.blocks[i].depth;
        let delta = if inward && i > 0 && depth < 16 && page.blocks[i - 1].depth >= depth {
            1
        } else if !inward && depth > 0 {
            -1
        } else {
            return;
        };
        let end = subtree_end(&page.blocks, i);
        for block in &mut page.blocks[i..end] {
            block.depth = block.depth.saturating_add_signed(delta);
        }
        expand_ancestors(page, i);
    }

    pub(super) fn move_before(&mut self, page: &mut Page, src: usize, target: usize) {
        let end = subtree_end(&page.blocks, src);
        if (src..=end).contains(&target) {
            return;
        }
        let to_depth = page.blocks.get(target).map_or(0, |b| b.depth);
        let relative = i16::from(to_depth) - i16::from(page.blocks[src].depth);
        let mut items: Vec<_> = page.blocks.drain(src..end).collect();
        for b in &mut items {
            b.depth = (i16::from(b.depth) + relative).clamp(0, 255) as u8;
        }
        let dest = if target > src {
            target - items.len()
        } else {
            target
        };
        page.blocks.splice(dest..dest, items);
        self.reveal = true;
    }

    pub(super) fn shift_block(&mut self, page: &mut Page, i: usize, down: bool) {
        let depth = page.blocks[i].depth;
        if down {
            let next = subtree_end(&page.blocks, i);
            if next < page.blocks.len() && page.blocks[next].depth == depth {
                // Moving the next sibling up keeps depths intact even at a nesting boundary.
                self.move_before(page, next, i);
            }
        } else if let Some(prev) = (0..i).rev().find(|&n| page.blocks[n].depth <= depth)
            && page.blocks[prev].depth == depth
        {
            self.move_before(page, i, prev);
        }
    }

    pub fn insert_block(&mut self, page: &mut Page, kind: BlockKind) {
        if page.locked {
            return;
        }
        if let Some(target) = self.insertion_panel.take() {
            for block in &mut page.blocks {
                if let Some(state) = block.widget.as_mut().filter(|w| !w.panels().is_empty())
                    && let Some(panel) = Arc::make_mut(state)
                        .panels_mut()
                        .iter_mut()
                        .find(|p| p.id == target)
                {
                    self.panels
                        .entry(target)
                        .or_default()
                        .insert_block(panel, kind);
                    return;
                }
            }
        }
        let i = self.selection.and_then(|s| index(page, s.focus.block));
        let pos = i.map_or(page.blocks.len(), |i| subtree_end(&page.blocks, i));
        let mut block = Block::of(kind);
        if let Some(i) = i {
            block.depth = page.blocks[i].depth;
            if pos == i + 1 && editable(page.blocks[i].kind) && page.blocks[i].text.is_empty() {
                page.blocks.remove(i);
                self.insert_at(page, i, block);
                return;
            }
        }
        self.insert_at(page, pos, block);
    }

    pub(super) fn insert_at(&mut self, page: &mut Page, pos: usize, block: Block) {
        let id = block.id;
        let is_text = editable(block.kind);
        page.blocks.insert(pos, block);
        if is_text {
            self.focus_block(id);
        } else {
            let after = pos + 1;
            if page.blocks.get(after).is_none_or(|b| !editable(b.kind)) {
                let mut paragraph = Block::of(BlockKind::Paragraph);
                paragraph.depth = page.blocks[pos].depth;
                page.blocks.insert(after, paragraph);
            }
            self.focus_block(page.blocks[after].id);
            self.auto_after_footnotes = page.blocks[pos].kind == BlockKind::Widget(Kind::Footnotes);
            if matches!(
                page.blocks[pos].kind,
                BlockKind::Widget(Kind::Ai | Kind::Countdown | Kind::QuickLog | Kind::Json)
                    | BlockKind::PageLink { page: None }
                    | BlockKind::PageEmbed { page: None }
            ) {
                self.focus_widget = Some((id, Vec::new()));
                self.request_focus = false;
                self.reveal_media = Some(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_alarm_follows_block_paste_but_does_not_leak_into_other_block_types() {
        use crate::database::Schedule;
        let schedule = Schedule::parse("2026-12-15 08:30 · remind 15m")
            .unwrap()
            .schedule();
        let mut task = Block::of(BlockKind::Checklist { checked: false });
        task.reminder = schedule;
        task.text = RichText::from_plain("Call");
        let mut page = Page::new("Tasks");
        let mut editor = Editor::default();
        editor.focus_block(page.blocks[0].id);
        editor.paste_blocks(&mut page, vec![task], true);
        assert_eq!(page.blocks[0].reminder, schedule);
        editor.split(&mut page);
        assert_eq!(page.blocks[0].reminder, schedule);
        assert_eq!(page.blocks[1].reminder, None);
        editor.focus_block(page.blocks[0].id);
        editor.command(&mut page, 0);
        assert_eq!(page.blocks[0].kind, BlockKind::Paragraph);
        assert_eq!(page.blocks[0].reminder, None);
    }

    #[test]
    fn marks_survive_split_and_a_cross_block_clipboard_round_trip() {
        let mut page = Page::new("Draft");
        let mut editor = Editor::default();
        editor.focus_block(page.blocks[0].id);
        editor.insert_text(&mut page, "One ");
        editor.format(&mut page, Mark::Bold);
        editor.insert_text(&mut page, "ёж 🦔");
        editor.set_point(page.blocks[0].id, 6, false);
        editor.split(&mut page);
        editor.insert_text(&mut page, "!");
        assert_eq!(page.blocks[1].text.plain(), "! 🦔");
        assert!(page.blocks[1].text.runs[0].marks.bold);
        editor.set_point(page.blocks[0].id, 4, false);
        editor.set_point(page.blocks[1].id, 1, true);
        let parts = editor.copy_blocks(&page);
        editor.clip = Some(("ёж\n!".into(), parts));
        editor.erase_range(&mut page);
        assert_eq!(page.blocks[0].text.plain(), "One  🦔");
        editor.paste(&mut page, "ёж\n!");
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.blocks[0].text.plain(), "One ёж");
        assert_eq!(page.blocks[1].text.plain(), "! 🦔");
        assert!(page.blocks[0].text.runs[1].marks.bold);
    }

    #[test]
    fn deletion_uses_grapheme_boundaries_and_preserves_embed_ownership() {
        let mut page = Page::new("Research");
        let mut editor = Editor::default();
        let first = page.blocks[0].id;
        editor.focus_block(first);
        editor.insert_text(&mut page, "e\u{301}👩🏾‍💻");
        editor.key(&mut page, &[], Key::Backspace, Modifiers::NONE);
        assert_eq!(page.blocks[0].text.plain(), "e\u{301}");
        let child = Block::of(BlockKind::ChildPage {
            page: crate::model::new_id(),
        });
        let last = Block::of(BlockKind::Paragraph);
        let end = last.id;
        page.blocks.extend([child.clone(), last]);
        editor.focus_block(end);
        editor.insert_text(&mut page, "typed");
        editor.set_point(first, 0, false);
        editor.set_point(end, 2, true);
        editor.erase_range(&mut page);
        assert_eq!(page.blocks[1], child);
        assert_eq!(page.blocks[2].text.plain(), "ped");
    }
}
