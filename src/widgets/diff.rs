//! Text comparisons. Source editing is independent of the read-only, shared
//! scroll surface, so changed line numbers remain aligned in both modes.
use crate::theme::{self, Icon};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Sense, Ui, vec2};
use parchment_core::widgets::diff::State;
use similar::{DiffOp, DiffTag, TextDiff};
use std::{sync::Arc, time::Duration};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
struct Options {
    editing: bool,
    split: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Row {
    old: Option<usize>,
    new: Option<usize>,
    changed: bool,
}

const HEIGHT: f32 = 22.0;

fn expand(ops: &[DiffOp], split: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for op in ops {
        let (tag, old, new) = op.as_tag_tuple();
        let changed = tag != DiffTag::Equal;
        if split || !changed {
            rows.extend((0..old.len().max(new.len())).map(|i| Row {
                old: (i < old.len()).then_some(old.start + i),
                new: (i < new.len()).then_some(new.start + i),
                changed,
            }));
        } else {
            rows.extend(old.map(|i| Row {
                old: Some(i),
                new: None,
                changed,
            }));
            rows.extend(new.map(|i| Row {
                old: None,
                new: Some(i),
                changed,
            }));
        }
    }
    rows
}

// Never divide a combined character while highlighting a replacement.
fn changed_text<'a>(text: &'a str, other: &str) -> [&'a str; 3] {
    let prefix: usize = text
        .graphemes(true)
        .zip(other.graphemes(true))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum();
    let suffix: usize = text[prefix..]
        .graphemes(true)
        .rev()
        .zip(other[prefix..].graphemes(true).rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len())
        .sum();
    [
        &text[..prefix],
        &text[prefix..text.len() - suffix],
        &text[text.len() - suffix..],
    ]
}

fn source(ui: &mut Ui, name: &str, text: &mut String) {
    ui.label(
        RichText::new(name)
            .font(theme::bold(12.5))
            .color(theme::palette().muted),
    );
    egui::ScrollArea::vertical()
        .id_salt(name)
        .max_height(145.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let response = ui
                .add(
                    egui::TextEdit::multiline(text)
                        .id_salt(name)
                        .font(FontId::monospace(13.0))
                        .frame(
                            egui::Frame::new()
                                .fill(theme::palette().paper)
                                .corner_radius(6)
                                .inner_margin(egui::Margin::symmetric(9, 8)),
                        )
                        .hint_text(RichText::new("Type or paste…").font(FontId::monospace(13.0)))
                        .desired_rows(3)
                        .char_limit(65536)
                        .desired_width(f32::INFINITY),
                )
                .accessible_name(name);
            crate::editor::block_field(&response);
        });
}

fn cell(
    ui: &Ui,
    rect: Rect,
    index: Option<usize>,
    source: &[&str],
    added: bool,
    changed: bool,
    other: Option<&str>,
) {
    let paint = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let color = if added {
        theme::palette().success
    } else {
        theme::palette().danger
    };
    let bg = if changed && index.is_some() {
        color.linear_multiply(0.11)
    } else {
        theme::palette().paper
    };
    paint.rect_filled(rect, 0, bg);
    let Some(index) = index else {
        return;
    };
    let label = if changed {
        if added { "+" } else { "−" }
    } else {
        ""
    };
    let x = if source.len() > 999 { 42.0 } else { 27.0 };
    let middle = rect.left_center();
    paint.text(
        middle + vec2(x, 0.0),
        Align2::RIGHT_CENTER,
        index + 1,
        FontId::monospace(12.0),
        theme::palette().muted,
    );
    paint.text(
        middle + vec2(x + 10.0, 0.0),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(13.0),
        color,
    );
    let text = source[index].trim_end_matches(['\r', '\n']);
    let parts = if changed && let Some(other) = other {
        changed_text(text, other.trim_end_matches(['\r', '\n']))
    } else {
        [text, "", ""]
    };
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for (i, s) in parts.into_iter().enumerate() {
        if !s.is_empty() {
            let mut style = egui::TextFormat::simple(FontId::monospace(13.0), theme::palette().ink);
            if i == 1 {
                style.background = color.linear_multiply(0.26);
            }
            job.append(&s.replace('\t', "    "), 0.0, style);
        }
    }
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let left = middle + vec2(x + 21.0, -galley.size().y * 0.5);
    paint.galley(left, galley, theme::palette().ink);
}

pub(super) trait DiffUi {
    fn show(&mut self, ui: &mut Ui);
}

impl DiffUi for State {
    fn show(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("diff-state");
        let wide = ui.available_width() >= 410.0;
        let empty = self.before.is_empty() && self.after.is_empty();
        let mut options = ui.data(|d| d.get_temp(id)).unwrap_or(Options {
            editing: empty,
            split: wide,
        });
        options.editing |= empty;
        super::tools(ui, |ui| {
            for (split, icon, label) in [
                (false, Icon::Glyph("rows-2"), "Inline"),
                (true, Icon::Columns2, "Side by side"),
            ] {
                let selected = options.split == split;
                let response = if wide {
                    let color = if selected {
                        theme::palette().accent
                    } else {
                        theme::palette().nav_text
                    };
                    ui.add(
                        egui::Button::new((
                            theme::icon(ui, icon, 15.0).tint(color),
                            RichText::new(label).size(13.0).color(color),
                        ))
                        .selected(selected)
                        .frame_when_inactive(selected),
                    )
                } else {
                    super::tool(ui, icon, label, selected, true)
                };
                if response.clicked() {
                    options.split = split;
                }
            }
            ui.separator();
            let edit_action = if options.editing {
                "Hide inputs"
            } else {
                "Edit inputs"
            };
            if super::tool(ui, Icon::Pencil, edit_action, options.editing, !empty).clicked() {
                options.editing = !options.editing;
            }
            if super::tool(
                ui,
                Icon::Glyph("arrow-left-right"),
                "Swap original and updated text",
                false,
                !empty,
            )
            .clicked()
            {
                std::mem::swap(&mut self.before, &mut self.after);
            }
        });
        ui.data_mut(|d| d.insert_temp(id, options));
        if options.editing {
            if wide {
                ui.columns(2, |cols| {
                    source(&mut cols[0], "Original text", &mut self.before);
                    source(&mut cols[1], "Updated text", &mut self.after);
                });
            } else {
                source(ui, "Original text", &mut self.before);
                source(ui, "Updated text", &mut self.after);
            }
        }
        if self.before.is_empty() && self.after.is_empty() {
            return;
        }
        comparison(ui, &self.before, &self.after, options.split, 308.0);
    }
}

pub(crate) fn comparison(ui: &mut Ui, before: &str, after: &str, split: bool, height: f32) {
    let id = ui.make_persistent_id("text-changes");
    let old: Vec<_> = before.split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    type Cache = egui::cache::FramePublisher<egui::Id, Arc<Vec<DiffOp>>>;
    let key = id.with((before, after));
    let ops = ui
        .memory_mut(|m| m.caches.cache::<Cache>().get(&key).cloned())
        .unwrap_or_else(|| {
            let diff = TextDiff::configure()
                .timeout(Duration::from_millis(25))
                .diff_slices(&old, &new);
            Arc::new(diff.ops().to_vec())
        });
    ui.memory_mut(|m| m.caches.cache::<Cache>().set(key, ops.clone()));
    let rows = expand(&ops, split);
    let added = rows.iter().filter(|r| r.changed && r.new.is_some()).count();
    let removed = rows.iter().filter(|r| r.changed && r.old.is_some()).count();
    if added + removed == 0 {
        ui.weak("No changes");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("+{added} added"))
                .size(12.5)
                .color(theme::palette().success),
        );
        ui.label(
            RichText::new(format!("−{removed} removed"))
                .size(12.5)
                .color(theme::palette().danger),
        );
        if !before.is_empty()
            && !after.is_empty()
            && before.ends_with('\n') != after.ends_with('\n')
        {
            ui.label(
                RichText::new("Final newline changed")
                    .size(12.5)
                    .color(theme::palette().muted),
            );
        }
    });
    let columns = if split { 2.0 } else { 1.0 };
    let longest = old
        .iter()
        .chain(&new)
        .map(|line| {
            line.chars()
                .map(|c| match c {
                    '\t' => 4,
                    '\n' | '\r' => 0,
                    _ if c.is_ascii() => 1,
                    _ => 2,
                })
                .sum::<usize>()
        })
        .max()
        .unwrap_or_default();
    let width = ui
        .available_width()
        .max(columns * (longest as f32 * 8.0 + 68.0));
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both()
            .id_salt(("changes", split))
            .max_height(height)
            .min_scrolled_width(1.0)
            .auto_shrink([false, true])
            .show_rows(ui, HEIGHT, rows.len(), |ui, range| {
                for i in range {
                    let row = rows[i];
                    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
                    if split {
                        let mut left = rect;
                        left.max.x = rect.center().x - 0.5;
                        let mut right = rect;
                        right.min.x = rect.center().x + 0.5;
                        cell(
                            ui,
                            left,
                            row.old,
                            &old,
                            false,
                            row.changed,
                            row.new.map(|i| new[i]),
                        );
                        cell(
                            ui,
                            right,
                            row.new,
                            &new,
                            true,
                            row.changed,
                            row.old.map(|i| old[i]),
                        );
                    } else if row.new.is_some() {
                        cell(ui, rect, row.new, &new, true, row.changed, None);
                    } else {
                        cell(ui, rect, row.old, &old, false, row.changed, None);
                    }
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unequal_replacements_leave_a_gap_only_in_split_view() {
        let diff = TextDiff::from_lines("a\nb\nc\n", "a\nx\ny\nc\n");
        let split = expand(diff.ops(), true);
        assert_eq!(split.len(), 4);
        assert_eq!(
            split[1],
            Row {
                old: Some(1),
                new: Some(1),
                changed: true
            }
        );
        assert_eq!(
            split[2],
            Row {
                old: None,
                new: Some(2),
                changed: true
            }
        );
        assert_eq!(
            split[3],
            Row {
                old: Some(2),
                new: Some(3),
                changed: false
            }
        );
        let inline = expand(diff.ops(), false);
        assert_eq!(inline.len(), 5);
        assert_eq!(inline[1].new, None);
        assert_eq!(inline[2].old, None);
    }

    #[test]
    fn replacement_highlights_use_grapheme_boundaries() {
        assert_eq!(changed_text("a👩‍💻x", "a👨‍💻x"), ["a", "👩‍💻", "x"]);
        assert_eq!(changed_text("café", "cafe"), ["caf", "é", ""]);
        assert_eq!(changed_text("abc", "abc!"), ["abc", "", ""]);
    }
}
