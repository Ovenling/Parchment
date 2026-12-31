use super::*;
use crate::widgets::Event as WidgetEvent;
use std::collections::BTreeMap;

/// The original and pasted sections can live on the same page.
pub(super) fn remap(blocks: &mut [Block]) {
    let mut ids = BTreeMap::new();
    for b in blocks.iter_mut() {
        if let Some(w) = &mut b.widget {
            match Arc::make_mut(w) {
                Widget::Footnotes(s) => {
                    for (old, body) in std::mem::take(&mut s.notes) {
                        let new = crate::model::new_id();
                        ids.insert(old, new);
                        s.notes.insert(new, body);
                    }
                }
                w => {
                    for panel in w.panels_mut() {
                        remap(&mut panel.blocks);
                    }
                }
            }
        }
    }
    if !ids.is_empty() {
        for run in blocks.iter_mut().flat_map(|b| &mut b.text.runs) {
            if let Some(id) = &mut run.marks.footnote
                && let Some(new) = ids.get(id)
            {
                *id = *new;
            }
        }
    }
}

pub(super) struct Notes {
    pub bodies: BTreeMap<Id, String>,
    pub anchors: Vec<(Id, Id)>,
}

pub(super) fn prepare(page: &mut Page) -> Notes {
    let mut notes = BTreeMap::new();
    let mut anchors = Vec::new();
    for b in &page.blocks {
        if let Some(Widget::Footnotes(s)) = b.widget.as_deref() {
            notes.extend(s.notes.clone());
        }
    }
    if notes.is_empty() {
        return Notes {
            bodies: notes,
            anchors,
        };
    }
    let mut numbers = BTreeMap::new();
    for b in &mut page.blocks {
        for run in &mut b.text.runs {
            if let Some(id) = run.marks.footnote
                && notes.contains_key(&id)
            {
                let number = *numbers.entry(id).or_insert_with(|| {
                    anchors.push((id, b.id));
                    anchors.len()
                });
                run.text = number
                    .to_string()
                    .bytes()
                    .map(|c| {
                        ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'][(c - b'0') as usize]
                    })
                    .collect();
            }
        }
    }
    if numbers.len() != notes.len() {
        for b in &mut page.blocks {
            if b.kind == BlockKind::Widget(Kind::Footnotes)
                && let Some(Widget::Footnotes(s)) = b.widget.as_mut().map(Arc::make_mut)
            {
                s.notes.retain(|id, _| numbers.contains_key(id));
            }
        }
        notes.retain(|id, _| numbers.contains_key(id));
    }
    Notes {
        bodies: notes,
        anchors,
    }
}

pub(super) fn preview(
    response: &egui::Response,
    galley: &Galley,
    pos: egui::Vec2,
    text: &RichText,
    notes: &BTreeMap<Id, String>,
) {
    let index = galley.cursor_from_pos(pos).index.0;
    let mut offset = 0;
    for run in &text.runs {
        let end = offset + run.text.chars().count();
        if let Some(id) = run.marks.footnote
            && (offset..=end).contains(&index)
            && let Some(note) = notes.get(&id)
        {
            let left = galley.pos_from_cursor(CCursor::new(offset));
            let right = galley.pos_from_cursor(CCursor::new(end));
            if left.union(right).expand(3.0).contains(pos.to_pos2()) {
                response.clone().on_hover_text(if note.is_empty() {
                    "Empty footnote"
                } else {
                    note
                });
            }
        }
        offset = end;
    }
}

/// Return the caret offset after the new, renumbered marker.
pub(super) fn insert(page: &mut Page, i: usize, at: usize, section: Option<Id>) -> usize {
    let target = page
        .blocks
        .iter()
        .position(|b| {
            b.kind == BlockKind::Widget(Kind::Footnotes) && section.is_none_or(|id| b.id == id)
        })
        .unwrap_or_else(|| {
            page.blocks
                .push(Block::of(BlockKind::Widget(Kind::Footnotes)));
            page.blocks.len() - 1
        });
    let id = crate::model::new_id();
    if let Some(Widget::Footnotes(s)) = page.blocks[target].widget.as_mut().map(Arc::make_mut) {
        s.notes.insert(id, String::new());
    }
    let marker = RichText::with_marks(
        "¹",
        Marks {
            footnote: Some(id),
            ..Marks::default()
        },
    );
    let text = &mut page.blocks[i].text;
    // A reference like ¹² is one run. Never split it into two references.
    let mut end = 0;
    let mut at = at;
    for run in &text.runs {
        let start = end;
        end += run.text.chars().count();
        if at < end {
            if start < at && run.marks.footnote.is_some() {
                at = end;
            }
            break;
        }
    }
    text.replace(at..at, marker);
    prepare(page);
    let mut after = 0;
    for run in &page.blocks[i].text.runs {
        after += run.text.chars().count();
        if run.marks.footnote == Some(id) {
            break;
        }
    }
    after
}

impl Editor {
    pub(super) fn add_footnote(&mut self, page: &mut Page, section: Option<Id>) -> bool {
        if page.locked {
            return false;
        }
        // A click on the list takes focus away from the page, but the
        // editor still owns the last selection in this page or layout panel.
        let caret = self
            .selection
            .filter(|s| !s.structural() && (section.is_none() || !self.auto_after_footnotes))
            .and_then(|s| bounds(page, s))
            .map(|(_, end)| end)
            .filter(|&(i, _)| {
                !plain_text(page.blocks[i].kind) && edit::visible(&page.blocks).any(|n| n == i)
            });
        let (i, at) = if let Some(caret) = caret {
            caret
        } else if let Some(target) = section.and_then(|id| index(page, id)) {
            let previous = edit::visible(&page.blocks[..target])
                .filter(|&i| editable(page.blocks[i].kind) && !plain_text(page.blocks[i].kind))
                .last();
            let i = previous.unwrap_or_else(|| {
                let mut paragraph = Block::of(BlockKind::Paragraph);
                paragraph.depth = page.blocks[target].depth;
                page.blocks.insert(target, paragraph);
                target
            });
            (i, page.blocks[i].text.len())
        } else {
            return false;
        };
        let after = insert(page, i, at, section);
        self.set_point(page.blocks[i].id, after, false);
        // Keep the list in view when adding from it on a long page.
        self.reveal = section.is_none();
        true
    }

    pub(super) fn footnote_event(&mut self, page: &mut Page, id: Id, event: &WidgetEvent) -> bool {
        if !matches!(event, WidgetEvent::AddNote | WidgetEvent::RemoveNote(_))
            || index(page, id).is_none()
        {
            return false;
        }
        match event {
            WidgetEvent::AddNote => self.add_footnote(page, Some(id)),
            WidgetEvent::RemoveNote(note) if !page.locked => {
                for b in &mut page.blocks {
                    b.text.runs.retain(|run| run.marks.footnote != Some(*note));
                }
                prepare(page);
                true
            }
            _ => false,
        }
    }
}

#[test]
fn footnote_selection_uses_its_end_and_the_clicked_section() {
    let mut page = Page::new("");
    page.blocks[0].text = RichText::from_plain("First");
    insert(&mut page, 0, 5, None);
    let mut paragraph = Block::of(BlockKind::Paragraph);
    let block = paragraph.id;
    paragraph.text = RichText::from_plain("Tea and coffee");
    page.blocks.push(paragraph);
    let list = Block::of(BlockKind::Widget(Kind::Footnotes));
    let section = list.id;
    page.blocks.push(list);

    let mut editor = Editor::default();
    editor.set_point(block, 3, false);
    editor.set_point(block, 0, true);
    assert!(editor.footnote_event(&mut page, section, &WidgetEvent::AddNote));
    assert_eq!(page.blocks[2].text.plain(), "Tea² and coffee");
    let note = prepare(&mut page).anchors[1].0;
    assert!(matches!(page.blocks[3].widget.as_deref(),
        Some(Widget::Footnotes(s)) if s.notes.contains_key(&note)));
}

#[test]
fn footnote_caret_stays_after_the_whole_number() {
    let mut page = Page::new("");
    page.blocks[0].text = RichText::from_plain("Tea time");
    let block = page.blocks[0].id;
    let mut editor = Editor::default();
    editor.set_point(block, 3, false);
    for _ in 0..10 {
        assert!(editor.add_footnote(&mut page, None));
    }
    assert_eq!(editor.selection.unwrap().focus.offset, 14);
    editor.set_point(block, 13, false);
    assert!(editor.add_footnote(&mut page, None));
    assert_eq!(page.blocks[0].text.plain(), "Tea¹²³⁴⁵⁶⁷⁸⁹¹⁰¹¹ time");
    assert_eq!(editor.selection.unwrap().focus.offset, 16);
}

#[test]
fn ordered_markers_survive_edits_and_renumber_on_removal() {
    let mut page = Page::new("");
    page.blocks[0].text = RichText::from_plain("Tea");
    insert(&mut page, 0, 3, None);
    insert(&mut page, 0, 0, None);
    assert_eq!(page.blocks[0].text.plain(), "¹Tea²");
    assert!(page.blocks[0].text.marks_at(1).footnote.is_none());
    let id = page.blocks[0].text.runs[0].marks.footnote.unwrap();
    let section = page.blocks[1].id;
    assert!(Editor::default().footnote_event(&mut page, section, &WidgetEvent::RemoveNote(id)));
    assert_eq!(page.blocks[0].text.plain(), "Tea¹");
}
