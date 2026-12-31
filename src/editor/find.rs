//! One search session per page editor. Nested tabs and columns share its
//! immutable hits, even though each panel has a separate editor and galley.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::*;
use crate::dialog;

#[derive(Default)]
pub(super) struct Find {
    query: String,
    replacement: String,
    match_case: bool,
    replacing: bool,
    opening: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    block: Id,
    start: usize,
    end: usize,
}

#[derive(Default)]
struct Matches {
    signature: u64,
    hits: Vec<Hit>,
    // Hits are in reading order, so every field occupies a contiguous range.
    by_field: HashMap<Id, Range<usize>>,
}

#[derive(Clone, Default)]
pub(super) struct Highlights {
    matches: Arc<Matches>,
    current: usize,
    scroll: bool,
}

fn searchable_text(kind: BlockKind) -> bool {
    // Bookmark URLs have their own commit/refresh flow. Never silently
    // rewrite them, inline link targets, or generated footnote numbers.
    (editable(kind) && kind != BlockKind::Bookmark)
        || matches!(kind, BlockKind::Image { .. } | BlockKind::File)
}

impl Find {
    // While the bar is open, normal document edits and undo can both change
    // the text. Avoid flattening and case folding the entire page per frame.
    fn signature(&self, page: &Page) -> u64 {
        let mut hash = DefaultHasher::new();
        self.query.hash(&mut hash);
        self.match_case.hash(&mut hash);
        page.id.hash(&mut hash);
        page.title.hash(&mut hash);
        page.visit_blocks(&mut |block| {
            if searchable_text(block.kind) {
                block.id.hash(&mut hash);
                for run in &block.text.runs {
                    run.text.hash(&mut hash);
                    run.marks.footnote.hash(&mut hash);
                }
            }
        });
        hash.finish()
    }

    fn scan(&self, page: &Page, marks: &mut Highlights, restart: bool) {
        if self.query.is_empty() {
            if !marks.matches.hits.is_empty() {
                *marks = Highlights::default();
            }
            return;
        }
        let signature = self.signature(page);
        if !restart && marks.matches.signature == signature {
            return;
        }
        let mut found = Matches {
            signature,
            ..Default::default()
        };
        let pattern = FindPattern::new(&self.query, self.match_case, false);
        found.add(page.id, pattern.plain(&page.title));
        page.visit_blocks(&mut |block| {
            found.add(block.id, pattern.block(block));
        });
        marks.current = if restart {
            0
        } else {
            marks.current.min(found.hits.len().saturating_sub(1))
        };
        marks.matches = Arc::new(found);
        marks.scroll = restart;
    }

    fn replace(&self, page: &mut Page, marks: &mut Highlights, all: bool) {
        let Some(hit) = marks.active() else { return };
        if page.locked || self.signature(page) != marks.matches.signature {
            return;
        }
        let hits = |field| {
            if all {
                marks.matches.for_field(field)
            } else if hit.block == field {
                std::slice::from_ref(&hit)
            } else {
                &[]
            }
        };
        let title = hits(page.id);
        if !title.is_empty() {
            let mut text = RichText::from_plain(std::mem::take(&mut page.title));
            replace_text(
                &mut text,
                title.iter().map(|h| h.start..h.end),
                &self.replacement,
            );
            page.title = text.plain();
        }
        page.visit_blocks_mut(&mut |block| {
            let ranges = hits(block.id);
            if !ranges.is_empty() {
                replace_text(
                    &mut block.text,
                    ranges.iter().map(|h| h.start..h.end),
                    &self.replacement,
                );
            }
        });
        let current = marks.current;
        self.scan(page, marks, true);
        if !all {
            // Advance past inserted text, even if it contains the query.
            let end = hit.start + self.replacement.chars().count();
            marks.current = marks
                .matches
                .hits
                .iter()
                .enumerate()
                .skip(current)
                .find(|(_, h)| h.block != hit.block || h.start >= end)
                .map_or(0, |(i, _)| i);
        }
    }
}

fn lowercase(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

impl Matches {
    fn for_field(&self, id: Id) -> &[Hit] {
        self.by_field
            .get(&id)
            .map_or(&[], |r| &self.hits[r.clone()])
    }

    fn add(&mut self, block: Id, ranges: Vec<Range<usize>>) {
        if ranges.is_empty() {
            return;
        }
        let first = self.hits.len();
        self.hits.extend(ranges.into_iter().map(|range| Hit {
            block,
            start: range.start,
            end: range.end,
        }));
        self.by_field.insert(block, first..self.hits.len());
    }
}

/// One literal matcher for both page and workspace replacements. Ranges
/// refer to characters in the source, including any protected footnotes.
pub(crate) struct FindPattern {
    needle: String,
    case: bool,
    whole: bool,
}

impl FindPattern {
    pub(crate) fn new(query: &str, case: bool, whole: bool) -> Self {
        Self {
            needle: if case {
                query.to_owned()
            } else {
                lowercase(query)
            },
            case,
            whole,
        }
    }

    pub(crate) fn plain(&self, text: &str) -> Vec<Range<usize>> {
        let mut hits = Vec::new();
        self.field(text, 0, &mut hits);
        hits
    }

    pub(crate) fn block(&self, block: &Block) -> Vec<Range<usize>> {
        if !searchable_text(block.kind) || block.text.is_empty() {
            return Vec::new();
        }
        if let [run] = &block.text.runs[..]
            && run.marks.footnote.is_none()
        {
            return self.plain(&run.text);
        }
        let mut hits = Vec::new();
        let mut text = String::new();
        let mut offset = 0;
        for run in &block.text.runs {
            if run.marks.footnote.is_some() {
                self.field(&text, offset, &mut hits);
                offset += text.chars().count() + run.text.chars().count();
                text.clear();
            } else {
                text.push_str(&run.text);
            }
        }
        self.field(&text, offset, &mut hits);
        hits
    }

    fn field(&self, text: &str, offset: usize, hits: &mut Vec<Range<usize>>) {
        if text.is_empty() || self.needle.is_empty() {
            return;
        }
        let case = self.case;
        let needle = self.needle.as_str();
        let first = hits.len();
        let mut push = |start, end| hits.push(offset + start..offset + end);
        if text.is_ascii() {
            let folded;
            let haystack = if case {
                text
            } else {
                folded = text.to_ascii_lowercase();
                &folded
            };
            for (start, word) in haystack.match_indices(needle) {
                push(start, start + word.len());
            }
        } else {
            // egui's cursor indices count original Unicode scalars. Lowercasing
            // can expand a scalar (e.g. İ), so map folded *bytes* to original
            // grapheme boundaries before accepting either endpoint.
            let mut boundaries = Vec::new();
            let mut haystack = String::with_capacity(text.len());
            let mut chars = 0;
            for grapheme in text.graphemes(true) {
                boundaries.push((haystack.len(), chars));
                if case {
                    haystack.push_str(grapheme);
                } else {
                    haystack.extend(grapheme.chars().flat_map(char::to_lowercase));
                }
                chars += grapheme.chars().count();
            }
            boundaries.push((haystack.len(), chars));
            let original = |byte| {
                boundaries
                    .binary_search_by_key(&byte, |&(pos, _)| pos)
                    .ok()
                    .map(|i| boundaries[i].1)
            };
            for (byte, word) in haystack.match_indices(needle) {
                if let (Some(start), Some(end)) = (original(byte), original(byte + word.len())) {
                    push(start, end);
                }
            }
        }
        if self.whole && first != hits.len() {
            let mut boundaries = vec![offset];
            for word in text.split_word_bounds() {
                boundaries.push(boundaries.last().unwrap() + word.chars().count());
            }
            hits.retain(|range| {
                range.start < offset
                    || (boundaries.binary_search(&range.start).is_ok()
                        && boundaries.binary_search(&range.end).is_ok())
            });
        }
    }
}

// Rewrite each run once. A replacement inherits the first matched character's
// marks, and every unmatched character keeps its exact formatting and link.
pub(crate) fn replace_text(
    text: &mut RichText,
    mut remaining: impl Iterator<Item = Range<usize>>,
    replacement: &str,
) {
    let mut result = RichText::default();
    let mut offset = 0;
    let mut next = remaining.next();
    let mut skip_until = 0;
    for run in std::mem::take(&mut text.runs) {
        let mut kept = String::new();
        for ch in run.text.chars() {
            if let Some(hit) = &next
                && offset == hit.start
            {
                kept.push_str(replacement);
                skip_until = hit.end;
                next = remaining.next();
            }
            if offset >= skip_until {
                kept.push(ch);
            }
            offset += 1;
        }
        result.append(RichText::with_marks(kept, run.marks));
    }
    *text = result;
}

impl Highlights {
    fn active(&self) -> Option<Hit> {
        self.matches.hits.get(self.current).copied()
    }

    fn step(&mut self, backwards: bool) {
        let n = self.matches.hits.len();
        if n > 0 {
            self.current = (self.current + if backwards { n - 1 } else { 1 }) % n;
            self.scroll = true;
        }
    }

    pub(super) fn revealing(&self, id: Id) -> bool {
        self.scroll && self.active().is_some_and(|hit| hit.block == id)
    }

    pub(super) fn paint_field(&self, ui: &Ui, id: Id, output: &egui::text_edit::TextEditOutput) {
        self.paint_clipped(
            ui,
            id,
            output.galley_pos,
            &output.galley,
            output.text_clip_rect,
        );
    }

    pub(super) fn paint(&self, ui: &Ui, id: Id, origin: egui::Pos2, galley: &Galley) {
        self.paint_clipped(ui, id, origin, galley, ui.clip_rect());
    }

    fn paint_clipped(&self, ui: &Ui, id: Id, origin: egui::Pos2, galley: &Galley, clip: Rect) {
        let mut hits = self.matches.for_field(id);
        if hits.is_empty() {
            return;
        }
        let painter = ui.painter_at(clip);
        // Walk wrapped lines and hits in tandem. Looking up two cursors
        // from the first row per hit is quadratic in long code blocks.
        let active = self.active();
        let mut start = 0;
        for row in &galley.rows {
            let end = start + row.char_count_including_newline().0;
            while let Some(&hit) = hits.first().filter(|h| h.start < end) {
                let left = row.x_offset(CCursor::new(hit.start.saturating_sub(start)).index);
                let right = row.x_offset(CCursor::new(hit.end - start).index);
                let pos = origin + row.pos.to_vec2() + vec2(left, 0.0);
                let rect = Rect::from_min_size(pos, vec2((right - left).max(1.0), row.size.y));
                let selected = Some(hit) == active;
                painter.rect_filled(
                    rect,
                    2.0,
                    Color32::from_rgba_unmultiplied(255, 196, 73, if selected { 100 } else { 48 }),
                );
                if selected {
                    painter.hline(
                        rect.x_range(),
                        rect.bottom(),
                        Stroke::new(1.5, Color32::from_rgb(255, 203, 103)),
                    );
                    if self.scroll && hit.start >= start {
                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    }
                }
                if hit.end > end {
                    break;
                }
                hits = &hits[1..];
            }
            if hits.is_empty() {
                break;
            }
            start = end;
        }
    }
}

impl Editor {
    pub(crate) fn finding(&self) -> bool {
        self.find.is_some()
    }

    pub(crate) fn revealed_match(&self) -> Option<Id> {
        self.find_marks
            .active()
            .filter(|_| self.find_marks.scroll)
            .map(|hit| hit.block)
    }

    pub(crate) fn open_find(&mut self, replace: bool) {
        let find = self.find.get_or_insert_with(Find::default);
        find.opening = true;
        find.replacing = replace;
        self.cancel_pending_focus();
    }

    fn cancel_pending_focus(&mut self) {
        self.request_focus = false;
        self.reveal = false;
        self.reveal_media = None;
        self.slash = None;
        self.slash_scroll = false;
        self.link_query = None;
        self.inline_menu = None;
        self.palette = None;
        self.focus_widget = None;
        self.paste_offer = None;
        self.preedit.clear();
        self.dragging = false;
        for editor in self.panels.values_mut() {
            editor.cancel_pending_focus();
        }
    }

    pub(crate) fn close_find(&mut self) {
        self.find = None;
        self.find_marks = Highlights::default();
        for editor in self.panels.values_mut() {
            editor.close_find();
        }
    }

    pub(crate) fn paint_found_title(
        &self,
        ui: &Ui,
        page: Id,
        output: &egui::text_edit::TextEditOutput,
    ) {
        self.find_marks.paint_field(ui, page, output);
    }

    pub(crate) fn find_bar(&mut self, ui: &mut Ui, page: &mut Page) {
        let Some(mut find) = self.find.take() else {
            return;
        };
        if page.locked {
            find.replacing = false;
        }
        self.find_marks.scroll = false;
        let mut close = false;
        ui.push_id(("find", page.id), |ui| {
            egui::Frame::new()
                .fill(theme::palette().inspector)
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    close = find.toolbar(ui, page, &mut self.find_marks);
                });
        });
        if close {
            self.close_find();
            return;
        }
        if self.find_marks.scroll
            && let Some(hit) = self.find_marks.active()
            && hit.block != page.id
        {
            // Reuse normal outline/tab expansion, but let the highlight scroll
            // to the exact line. Never let a nested editor steal input focus.
            self.reveal_block(page, hit.block);
            self.cancel_pending_focus();
        }
        self.find = Some(find);
    }
}

fn control_size(ui: &Ui) -> f32 {
    if theme::touch(ui.ctx()) {
        dialog::TOUCH_SIZE
    } else {
        dialog::ICON_BUTTON_SIZE
    }
}

fn field(ui: &mut Ui, id: egui::Id, text: &mut String, label: &str, width: f32) -> egui::Response {
    let response = ui
        .add_sized(
            [width.max(44.0), control_size(ui)],
            theme::search_field(text, label)
                .id(id)
                .desired_width(width.max(44.0)),
        )
        .accessible_name(label);
    if response.has_focus() {
        picker::remember_local_undo(ui, &response);
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            )
        });
    }
    response
}

fn toggle(ui: &mut Ui, glyph: &'static str, label: &str, on: &mut bool) -> bool {
    let color = if *on {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    let button = egui::Button::image(theme::icon(ui, Icon::Glyph(glyph), 16.0).tint(color))
        .min_size(egui::Vec2::splat(control_size(ui)))
        .selected(*on)
        .frame_when_inactive(false);
    if ui
        .add(button)
        .accessible_name(label)
        .on_hover_text(label)
        .clicked()
    {
        *on = !*on;
        return true;
    }
    false
}

impl Find {
    fn toolbar(&mut self, ui: &mut Ui, page: &mut Page, marks: &mut Highlights) -> bool {
        let query = ui.make_persistent_id("query");
        let replacement = ui.make_persistent_id("replacement");
        let opening = std::mem::take(&mut self.opening);
        if opening {
            let mut state = egui::text_edit::TextEditState::default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(self.query.chars().count()),
            )));
            state.store(ui.ctx(), query);
            ui.memory_mut(|m| m.request_focus(query));
        }
        let focused = ui.memory(|m| m.focused());
        let in_replacement = self.replacing && focused == Some(replacement);
        let in_bar = in_replacement || focused == Some(query);
        let mut backwards = false;
        let mut forward = false;
        let mut replace = false;
        let mut replace_all = false;
        // egui may already have surrendered focus on Escape before the
        // newly opened field's focus filter was registered.
        let just_lost_focus = focused.is_none()
            && ui.memory(|m| m.had_focus_last_frame(query) || m.had_focus_last_frame(replacement));
        let mut close = (in_bar || just_lost_focus)
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if in_bar {
            ui.input_mut(|input| {
                backwards = input.consume_key(Modifiers::SHIFT, Key::Enter);
                if input.consume_key(Modifiers::NONE, Key::Enter) {
                    if in_replacement {
                        replace = true;
                    } else {
                        forward = true;
                    }
                }
            });
        }
        ui.spacing_mut().item_spacing = vec2(3.0, 4.0);
        let width = ui.available_width();
        let size = control_size(ui);
        if theme::touch(ui.ctx()) {
            ui.spacing_mut().interact_size.y = size;
        }
        let compact = width < 245. + 5. * size;
        let mut jump = |ui: &mut Ui, marks: &Highlights| {
            let count = marks.matches.hits.len();
            let label = if count == 0 {
                "No matches".to_owned()
            } else {
                format!("{} of {count}", marks.current + 1)
            };
            ui.add_sized(
                [88.0, 28.0],
                egui::Label::new(
                    egui::RichText::new(label)
                        .size(12.5)
                        .color(theme::palette().muted),
                )
                .truncate(),
            );
            backwards |= dialog::touch_icon_button(
                ui,
                Icon::ArrowUp,
                "Previous match (Shift+Enter)",
                count > 0,
            )
            .clicked();
            forward |=
                dialog::touch_icon_button(ui, Icon::ArrowDown, "Next match (Enter)", count > 0)
                    .clicked();
        };
        ui.horizontal(|ui| {
            let buttons = if page.locked { 2 } else { 3 } + if compact { 0 } else { 2 };
            let reserved = buttons as f32 * (size + 3.0) + if compact { 0.0 } else { 91.0 };
            let search = field(ui, query, &mut self.query, "Find in page", width - reserved);
            let case_changed = toggle(ui, "case-sensitive", "Match case", &mut self.match_case);
            if case_changed {
                search.request_focus();
            }
            let replace_hint =
                crate::shortcuts::hint(ui.ctx(), crate::shortcuts::Action::Replace, "Replace");
            if !page.locked && toggle(ui, "replace", &replace_hint, &mut self.replacing) {
                if self.replacing {
                    ui.memory_mut(|m| m.request_focus(replacement));
                } else {
                    search.request_focus();
                }
            }
            self.scan(page, marks, opening || search.changed() || case_changed);
            if !compact {
                jump(ui, marks);
            }
            close |= dialog::touch_icon_button(ui, Icon::X, "Close find (Esc)", true).clicked();
        });
        if compact {
            ui.horizontal(|ui| jump(ui, marks));
        }
        if self.replacing {
            ui.horizontal_wrapped(|ui| {
                field(
                    ui,
                    replacement,
                    &mut self.replacement,
                    "Replace with",
                    width - 175.0,
                );
                ui.add_enabled_ui(marks.active().is_some(), |ui| {
                    replace |= ui
                        .button("Replace")
                        .on_hover_text("Replace this match")
                        .clicked();
                    replace_all |= ui
                        .button("Replace all")
                        .on_hover_text("Replace every match on this page")
                        .clicked();
                });
            });
        }
        if close {
            ui.memory_mut(|m| {
                m.surrender_focus(query);
                m.surrender_focus(replacement);
            });
            ui.ctx().request_repaint();
        } else if (replace || replace_all) && self.replacing {
            self.replace(page, marks, replace_all);
            ui.memory_mut(|m| m.request_focus(replacement));
            ui.ctx().request_repaint();
        } else if forward || backwards {
            marks.step(backwards);
            if !in_replacement {
                ui.memory_mut(|m| m.request_focus(query));
            }
            ui.ctx().request_repaint();
        }
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(page: &Page, query: &str, replacement: &str) -> (Find, Highlights) {
        let find = Find {
            query: query.into(),
            replacement: replacement.into(),
            ..Default::default()
        };
        let mut marks = Highlights::default();
        find.scan(page, &mut marks, true);
        (find, marks)
    }

    #[test]
    fn case_expansion_preserves_graphemes_and_original_offsets() {
        let mut page = Page::new("İ абв 👩‍💻");
        page.blocks[0].text = RichText::from_plain("АБВ");
        let (mut find, mut marks) = search(&page, "абв", "д");
        assert_eq!(marks.matches.hits.len(), 2);
        assert_eq!(marks.active().unwrap().start, 2);
        find.match_case = true;
        find.scan(&page, &mut marks, true);
        assert_eq!(marks.matches.hits.len(), 1);
        find.replace(&mut page, &mut marks, true);
        assert_eq!(page.title, "İ д 👩‍💻");
        assert_eq!(page.blocks[0].text.plain(), "АБВ");
        assert!(search(&page, "👩", "").1.active().is_none());
        assert!(search(&page, "i", "").1.active().is_none());
    }

    #[test]
    fn cross_run_replacement_keeps_marks_and_protects_footnotes() {
        let mut page = Page::new("");
        let text = &mut page.blocks[0].text;
        let bold = Marks {
            bold: true,
            ..Default::default()
        };
        let link = Marks {
            link: Some(Link::Page(crate::model::new_id())),
            ..Default::default()
        };
        let note = Marks {
            footnote: Some(crate::model::new_id()),
            ..Default::default()
        };
        text.append(RichText::with_marks("one tw", bold.clone()));
        text.append(RichText::with_marks("o three", link.clone()));
        text.append(RichText::with_marks("two", note.clone()));
        text.append(RichText::from_plain("two"));
        let (find, mut marks) = search(&page, "two", "2");
        assert_eq!(marks.matches.hits.len(), 2);
        find.replace(&mut page, &mut marks, true);
        let text = &page.blocks[0].text;
        assert_eq!(text.plain(), "one 2 threetwo2");
        assert_eq!(text.runs[0].marks, bold);
        assert_eq!(text.runs[0].text, "one 2");
        assert_eq!(text.runs[1].marks, link);
        assert_eq!(text.runs[2].marks, note);
    }

    #[test]
    fn find_visits_folded_and_nested_blocks_and_respects_page_lock() {
        let mut page = Page::new("cat");
        let mut caption = Block::of(BlockKind::File);
        caption.text = RichText::from_plain("cat");
        let target = caption.id;
        page.blocks[0].kind = BlockKind::Toggle { collapsed: true };
        let mut layout = Block::in_layout(vec![caption]);
        layout.depth = 1;
        page.blocks.push(layout);
        let mut url = Block::of(BlockKind::Bookmark);
        url.text = RichText::from_plain("https://cat.example");
        page.blocks.push(url);
        page.locked = true;
        let (find, mut marks) = search(&page, "cat", "catcat");
        assert_eq!(marks.matches.hits.len(), 2);
        marks.step(true);
        assert_eq!(marks.active().unwrap().block, target);
        marks.step(false);
        let before = page.clone();
        find.replace(&mut page, &mut marks, true);
        assert_eq!(page, before);
        page.locked = false;
        find.replace(&mut page, &mut marks, false);
        assert_eq!(page.title, "catcat");
        assert_eq!(marks.active().unwrap().block, target);
        find.replace(&mut page, &mut marks, true);
        assert_eq!(page.title, "catcatcatcat");
        assert_eq!(
            page.find_block(|b| b.id == target).unwrap().text.plain(),
            "catcat"
        );
        assert_eq!(page.blocks[2].text.plain(), "https://cat.example");
    }

    #[test]
    fn stale_ranges_cannot_overwrite_edited_text() {
        let mut page = Page::new("test test");
        let (find, mut marks) = search(&page, "test", "");
        page.title = "new test".into();
        find.replace(&mut page, &mut marks, false);
        assert_eq!(page.title, "new test");
        find.scan(&page, &mut marks, false);
        find.replace(&mut page, &mut marks, false);
        assert_eq!(page.title, "new ");
        assert!(marks.active().is_none());
    }

    #[test]
    fn find_retains_keyboard_focus_while_revealing_a_folded_result() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let mut page = Page::new("match");
        page.blocks[0].kind = BlockKind::Toggle { collapsed: true };
        let mut child = Block::of(BlockKind::Paragraph);
        child.depth = 1;
        child.text = RichText::from_plain("matching");
        let target = child.id;
        page.blocks.push(child);
        editor.focus_block(page.blocks[0].id);
        editor.open_find(true);
        let frame = |editor: &mut Editor, page: &mut Page, event| {
            ctx.run_ui(
                egui::RawInput {
                    events: vec![event],
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(360.0);
                    editor.find_bar(ui, page);
                    editor.show(ui, page, &[], true, |_, _| {});
                },
            )
            .drop_without_applying_deltas();
        };
        let key = |key, modifiers| Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        };
        frame(&mut editor, &mut page, Event::Text("match".into()));
        assert_eq!(editor.find_marks.active().unwrap().block, page.id);
        frame(&mut editor, &mut page, key(Key::Enter, Modifiers::NONE));
        assert!(!page.blocks[0].kind.is_collapsed());
        assert_eq!(editor.find_marks.active().unwrap().block, target);
        assert!(uses_local_undo(&ctx));
        frame(&mut editor, &mut page, key(Key::Enter, Modifiers::SHIFT));
        assert_eq!(editor.find_marks.active().unwrap().block, page.id);
        frame(&mut editor, &mut page, key(Key::Escape, Modifiers::NONE));
        assert!(!editor.finding());
        assert!(editor.find_marks.active().is_none());
        assert_eq!(page.blocks[1].text.plain(), "matching");
    }
}
