//! Keep the editable string (including escaped quotes and location IDs)
//! intact. Only the shaping of completed values differs from ordinary text.
use super::{Workspace, query, theme};
use eframe::egui::{
    self, FontId, Galley, Rect, Shape, Ui,
    text::{LayoutJob, TextFormat},
    text_edit::TextEditOutput,
};
use std::sync::Arc;

const SIZE: f32 = 17.;
const PAD: f32 = 6.;

struct Chip<'a> {
    // Character positions in the shaped, single-line display text.
    start: usize,
    colon: usize,
    end: usize,
    // Present only when the displayed label differs from the source.
    original: Option<&'a str>,
}

fn label<'a>(op: &'a query::Operator, w: &'a Workspace) -> &'a str {
    if op.name == "in"
        && !op.quoted
        && let Ok(id) = op.value.parse()
        && !w.is_hidden(id)
    {
        return w.item_name(id);
    }
    &op.value
}

fn layout(ui: &Ui, raw: &str, w: &Workspace, active: Option<usize>) -> (Arc<Galley>, Vec<Rect>) {
    let font = FontId::proportional(SIZE);
    let height = ui.fonts_mut(|f| f.row_height(&font)) + ui.spacing().extra_text_line_spacing;
    let format = TextFormat {
        line_height: Some(height),
        ..TextFormat::simple(font.clone(), theme::palette().ink)
    };
    let prefix = TextFormat {
        font_id: theme::bold(16.),
        ..format.clone()
    };
    let mut job = LayoutJob {
        break_on_newline: false,
        keep_trailing_whitespace: true,
        ..Default::default()
    };
    let mut chips = Vec::new();
    let mut before = 0;
    let mut count = 0;
    for op in query::operators(raw) {
        let plain = &raw[before..op.range.start];
        job.append(plain, 0., format.clone());
        count += plain.chars().count();
        let key = &raw[op.range.start..op.colon];
        job.append(key, PAD, prefix.clone());
        let start = count;
        count += key.chars().count();
        let mut chip = Chip {
            start,
            colon: count,
            end: count,
            original: None,
        };
        before = op.colon;
        if op.valid && active != Some(op.range.start) {
            let value = label(&op, w);
            let source = &raw[op.colon..op.range.end];
            job.append(value, 5., format.clone());
            count += value.chars().count();
            chip.end = count;
            chip.original = (value != source).then_some(source);
            before = op.range.end;
        }
        // An empty section advances the cursor even at end of input.
        job.append("", PAD, format.clone());
        chips.push(chip);
    }
    job.append(&raw[before..], 0., format);
    let mut galley = ui.fonts_mut(|f| f.layout_job(job));
    if chips.is_empty() {
        return (galley, Vec::new());
    }

    // TextEdit uses row glyphs for hit testing and selection. The mesh is
    // already shaped, so restoring raw caret stops leaves the label intact.
    let mut backgrounds = Vec::with_capacity(chips.len());
    let placed = Arc::make_mut(&mut galley);
    let row = Arc::make_mut(&mut placed.rows[0].row);
    let glyphs = std::mem::take(&mut row.glyphs);
    let mut offset = 0;
    for chip in chips {
        row.glyphs.extend_from_slice(&glyphs[offset..chip.start]);
        let first = row.glyphs.len();
        row.glyphs
            .extend_from_slice(&glyphs[chip.start..chip.colon]);
        let value = &glyphs[chip.colon..chip.end];
        if let Some(original) = chip.original
            && !value.is_empty()
        {
            let left = value[0].pos.x;
            let n = original.chars().count();
            let width = (value.last().unwrap().max_x() - left) / n as f32;
            for (i, chr) in original.chars().enumerate() {
                let mut cell = value[i * value.len() / n];
                cell.chr = chr;
                cell.pos.x = left + i as f32 * width;
                cell.advance_width = width;
                row.glyphs.push(cell);
            }
        } else {
            row.glyphs.extend_from_slice(value);
        }
        let head = &mut row.glyphs[first];
        head.pos.x -= PAD;
        head.advance_width += PAD;
        let left = head.pos.x;
        let tail = row.glyphs.last_mut().unwrap();
        tail.advance_width += PAD;
        backgrounds.push(Rect::from_x_y_ranges(
            left..=tail.max_x(),
            -2.0..=row.size.y + 2.0,
        ));
        offset = chip.end;
    }
    row.glyphs.extend_from_slice(&glyphs[offset..]);
    placed.job = Arc::new(LayoutJob::simple_singleline(
        raw.to_owned(),
        font,
        theme::palette().ink,
    ));
    (galley, backgrounds)
}

pub(super) fn field(
    ui: &mut Ui,
    query: &mut String,
    w: &Workspace,
    id: egui::Id,
    width: f32,
    active: Option<usize>,
) -> TextEditOutput {
    let slot = ui.painter().add(Shape::Noop);
    let mut tags = Vec::new();
    let main = id == super::entry();
    let mut output = theme::search_field_size(
        query,
        if main && theme::android(ui.ctx()) {
            "Search pages and actions…"
        } else if main {
            "Search workspace…"
        } else {
            "Text and filters"
        },
        SIZE,
    )
    .id(id)
    .frame(egui::Frame::NONE)
    .margin(egui::Margin::ZERO)
    .desired_width(width)
    .layouter(&mut |ui, text, _| {
        let (galley, backgrounds) = layout(ui, text.as_str(), w, active);
        tags = backgrounds;
        galley
    })
    .show(ui);
    output.response.response =
        output
            .response
            .response
            .accessible_name(if main && theme::android(ui.ctx()) {
                "Search pages and actions"
            } else if main {
                "Search pages, notes and properties"
            } else {
                "Saved search query"
            });
    if !tags.is_empty() && output.galley.text() == query.as_str() {
        let painter = ui.painter_at(output.text_clip_rect.expand2(egui::vec2(0., 3.)));
        let origin = output.galley_pos.to_vec2();
        painter.set(
            slot,
            Shape::Vec(
                tags.into_iter()
                    .map(|rect| {
                        Shape::rect_filled(
                            rect.translate(origin),
                            5,
                            theme::palette()
                                .control
                                .lerp_to_gamma(theme::palette().muted, 0.18),
                        )
                    })
                    .collect(),
            ),
        );
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::text::{CCursor, CCursorRange};

    #[test]
    fn active_chip_ends_at_colon_and_keeps_the_same_line_height() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let w = Workspace::default();
        ctx.run_ui(Default::default(), |ui| {
            let (plain, tags) = layout(ui, "fig", &w, None);
            assert!(tags.is_empty());
            let (partial, active) = layout(ui, "in:fig", &w, Some(0));
            let (full, committed) = layout(ui, "in:fig", &w, None);
            let (_, bare) = layout(ui, "in:", &w, None);
            assert_eq!(active, bare);
            assert_eq!(active[0].left(), 0.);
            assert!(active[0].right() <= partial.rows[0].glyphs[3].pos.x + 1.);
            assert!(committed[0].width() > active[0].width());
            assert_eq!(plain.size().y, partial.size().y);
            assert_eq!(plain.size().y, full.size().y);
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn grouped_filters_remain_chips_while_patterns_and_quoted_literals_stay_plain() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let raw = r#"(in:"Café (West)" OR type:task) AND /a (is:open|type:pdf)/i OR regex:"in:tea AND type:page" OR "on:today""#;
        ctx.run_ui(Default::default(), |ui| {
            let (galley, chips) = layout(ui, raw, &Workspace::default(), None);
            assert_eq!(chips.len(), 2);
            assert_eq!(galley.rows[0].text(), raw);
            let close = raw.find(") AND").unwrap();
            let end = CCursor::new(raw[..close].chars().count());
            assert!((galley.pos_from_cursor(end).left() - chips[1].right()).abs() < 1.);
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn decoded_labels_keep_every_source_character_and_selection_boundary() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut w = Workspace::default();
        let page = w.add_page("Café \"One\"", None);
        ctx.run_ui(Default::default(), |ui| {
            let label = r#"in:"Café \"One\"""#;
            let (_, quoted) = layout(ui, label, &w, None);
            let (_, resolved) = layout(ui, &format!("in:{page}"), &w, None);
            assert_eq!(quoted, resolved);
            let raw = format!("Δ {label} in:{page} type: task lemon");
            let (mut galley, rects) = layout(ui, &raw, &w, None);
            assert_eq!(galley.text(), raw);
            assert_eq!(galley.rows[0].text(), raw);
            assert_eq!(rects.len(), 3);
            for (op, rect) in query::operators(&raw).iter().zip(rects) {
                let start = CCursor::new(raw[..op.range.start].chars().count());
                let end = CCursor::new(raw[..op.range.end].chars().count());
                let hit = galley.cursor_from_pos(rect.center().to_vec2());
                assert!((start.index.0..end.index.0).contains(&hit.index.0));
                assert!((galley.pos_from_cursor(start).left() - rect.left()).abs() < 1.);
                assert!((galley.pos_from_cursor(end).left() - rect.right()).abs() < 1.);
                egui::text_selection::visuals::paint_text_selection(
                    &mut galley,
                    ui.visuals(),
                    &CCursorRange::two(start, end),
                    None,
                );
            }
        })
        .drop_without_applying_deltas();
    }
}
