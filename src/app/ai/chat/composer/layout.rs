use super::*;
use egui::{
    FontId, Galley,
    text::{LayoutJob, TextFormat, TextWrapping},
    text_edit::TextEditOutput,
};

const SIZE: f32 = 14.;
const INSET: f32 = 25.;

fn label(ui: &Ui, chip: &Chip, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(
        chip.title.clone(),
        FontId::proportional(13.),
        theme::palette().accent,
    );
    job.wrap = TextWrapping::truncate_at_width((width - INSET).max(1.));
    ui.fonts_mut(|f| f.layout_job(job))
}

// Shape a chip as one transparent, measured space with the ordinary line
// height. egui then wraps the entire mention, with just two caret stops.
// The rendered mesh stays unchanged when restoring the true editor text.
pub(super) fn layout(ui: &Ui, text: &str, tokens: &HashMap<char, Chip>, width: f32) -> Arc<Galley> {
    let font = FontId::proportional(SIZE);
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.keep_trailing_whitespace = true;
    let line_height = 20.;
    let format = TextFormat {
        line_height: Some(line_height),
        ..TextFormat::simple(font.clone(), theme::palette().ink)
    };
    let mut cursor = 0;
    for (i, c) in text.char_indices() {
        let Some(chip) = tokens.get(&c) else { continue };
        if i > cursor {
            job.append(&text[cursor..i], 0., format.clone());
        }
        let available = (width - 2.).clamp(20., 220.);
        let needed = (label(ui, chip, available).size().x + INSET).min(available);
        let unit = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(64.), ' '));
        job.append(
            " ",
            0.,
            TextFormat {
                font_id: FontId::monospace(needed * 64. / unit.max(1.)),
                color: egui::Color32::TRANSPARENT,
                ..format.clone()
            },
        );
        cursor = i + c.len_utf8();
    }
    if cursor == 0 || cursor < text.len() {
        job.append(&text[cursor..], 0., format);
    }
    let mut galley = ui.fonts_mut(|f| f.layout_job(job));
    if cursor > 0 {
        let placed = Arc::make_mut(&mut galley);
        placed.job = Arc::new(LayoutJob::simple(
            text.to_owned(),
            font,
            theme::palette().ink,
            width,
        ));
        let mut chars = text.chars().filter(|&c| c != '\n');
        for row in &mut placed.rows {
            for glyph in &mut Arc::make_mut(&mut row.row).glyphs {
                if let Some(chr) = chars.next()
                    && tokens.contains_key(&chr)
                {
                    glyph.chr = chr;
                }
            }
        }
    }
    galley
}

pub(super) fn field(
    ui: &mut Ui,
    raw: &mut String,
    tokens: &HashMap<char, Chip>,
    busy: bool,
) -> (TextEditOutput, Option<database::Editor>) {
    if busy {
        ui.disable();
    }
    let mut field = TextEdit::multiline(raw)
        .id(field_id())
        .font(FontId::proportional(SIZE))
        .desired_rows(2)
        .frame(Frame::NONE)
        .desired_width(f32::INFINITY)
        .hint_text("Ask about your notes…")
        .layouter(&mut |ui, text, width| layout(ui, text.as_str(), tokens, width))
        .show(ui);
    field.response.response = field
        .response
        .response
        .accessible_name("Message")
        .on_hover_text("@ to mention · Enter to send · Shift+Enter for a new line");
    if tokens.is_empty() {
        return (field, None);
    }
    let mut edit = None;
    let painter = ui.painter_at(field.text_clip_rect);
    let selection = field.cursor_range.map(|r| r.as_sorted_char_range());
    let mut index = 0;
    for row in &field.galley.rows {
        for glyph in &row.glyphs {
            let selected = selection
                .as_ref()
                .is_some_and(|range| range.start.0 <= index && index < range.end.0);
            index += 1;
            let Some(chip) = tokens.get(&glyph.chr) else {
                continue;
            };
            let start = field.galley_pos + row.pos.to_vec2() + vec2(glyph.pos.x, 0.);
            let rect = Rect::from_min_size(start, vec2(glyph.advance_width, row.size.y)).shrink(1.);
            if !painter.clip_rect().intersects(rect) {
                continue;
            }
            if !selected {
                painter.rect_filled(rect, 5, theme::palette().tint);
            }
            if !busy
                && field.response.hovered()
                && ui
                    .ctx()
                    .pointer_hover_pos()
                    .is_some_and(|pos| rect.contains(pos))
                && let Some(spec) = chip.database_spec()
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.rect_stroke(
                    rect,
                    5,
                    egui::Stroke::new(1., theme::palette().accent),
                    egui::StrokeKind::Inside,
                );
                if (field.response.clicked() || field.response.secondary_clicked())
                    && ui.input(|i| i.modifiers.is_none())
                {
                    edit = Some(database::Editor {
                        key: glyph.chr,
                        spec,
                        anchor: rect,
                    });
                }
            }
            let image = theme::icon(ui, chip.icon, 13.).tint(theme::palette().accent);
            image.paint_at(
                ui,
                Rect::from_center_size(rect.left_center() + vec2(10., 0.), vec2(13., 13.)),
            );
            let text = label(ui, chip, glyph.advance_width);
            let at = rect.left_center() + vec2(19., -text.size().y / 2.);
            painter
                .with_clip_rect(rect)
                .galley(at, text, theme::palette().accent);
        }
        index += usize::from(row.ends_with_newline);
    }
    (field, edit)
}
