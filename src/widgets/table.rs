//! Small editable grids, independent of collection schemas. A merge only
//! changes the rendered spans; unmerging restores every cell's own value.
use crate::{
    editor::TextColorUi as _,
    menu,
    model::TextColor,
    theme::{self, Icon},
};
use eframe::egui::{
    Align2, Button, Color32, CursorIcon, FontId, Frame, Key, Label, Margin, PointerButton, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};
use parchment_core::widgets::table::{Align, Cell, State};

const HEIGHT: f32 = 34.0;
const MIN_WIDTH: f32 = 76.0;
const MAX_WIDTH: f32 = 900.0;

fn address(row: usize, column: usize) -> String {
    let mut number = column + 1;
    let mut text = String::new();
    while number != 0 {
        number -= 1;
        text.insert(0, (b'A' + (number % 26) as u8) as char);
        number /= 26;
    }
    format!("{text}{}", row + 1)
}

// Keep the stored RGB values stable across devices. Only substitute the known
// palette on light paper, leaving arbitrary imported colors intact.
const SWATCHES: [(&str, [u8; 3], TextColor); 5] = [
    ("Blue", [136, 175, 255], TextColor::Blue),
    ("Green", [110, 211, 158], TextColor::Green),
    ("Amber", [248, 193, 101], TextColor::Yellow),
    ("Rose", [252, 143, 161], TextColor::Red),
    ("Violet", [190, 156, 250], TextColor::Purple),
];

fn stored(rgb: [u8; 3], background: bool) -> [u8; 3] {
    if background {
        rgb.map(|c| c / 4 + 15)
    } else {
        rgb
    }
}

fn swatch(rgb: [u8; 3], background: bool) -> Color32 {
    if theme::light()
        && let Some((_, _, hue)) = SWATCHES
            .into_iter()
            .find(|(_, c, _)| stored(*c, background) == rgb)
    {
        return if background {
            hue.background()
        } else {
            hue.foreground()
        };
    }
    let [r, g, b] = rgb;
    Color32::from_rgb(r, g, b)
}

pub(super) trait TableUi {
    fn controls(&mut self, ui: &mut Ui, selected: &mut (usize, usize));
    fn show(&mut self, ui: &mut Ui);
}

impl TableUi for State {
    fn controls(&mut self, ui: &mut Ui, selected: &mut (usize, usize)) {
        let active = self.span(selected.0, selected.1);
        let (r, c) = (active.row, active.column);
        super::tools(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            ui.spacing_mut().button_padding.x = 4.;
            let trigger = |ui: &Ui, icon| {
                menu::trigger(
                    Button::image(theme::icon(ui, icon, 15.0).tint(theme::palette().nav_text))
                        .min_size(vec2(28., 28.))
                        .frame_when_inactive(false),
                )
            };
            // Extra spacing must fit before wrapping or it can push the toolbar
            // past the right edge when the final menu moves to a new line.
            let single_row = ui.available_width() >= 228.;
            if ui.available_width() >= 295. {
                let tag = address(r, c);
                ui.add_sized(
                    [48., 28.],
                    Label::new(
                        RichText::new(&tag)
                            .monospace()
                            .size(12.5)
                            .color(theme::palette().accent),
                    )
                    .truncate(),
                )
                .on_hover_text(format!("Selected cell {tag}"));
                ui.add_space(5.);
            }
            if super::tool(
                ui,
                Icon::Glyph("rows-2-plus-bottom"),
                "Add row",
                false,
                true,
            )
            .clicked()
            {
                self.rows.push(vec![Cell::default(); self.widths.len()]);
                *selected = (self.rows.len() - 1, c);
            }
            if super::tool(
                ui,
                Icon::Glyph("columns-2-plus-right"),
                "Add column",
                false,
                true,
            )
            .clicked()
            {
                self.widths.push(None);
                for row in &mut self.rows {
                    let mut cell = row.last().cloned().unwrap_or_default();
                    cell.text.clear();
                    row.push(cell);
                }
                *selected = (r, self.widths.len() - 1);
            }
            if single_row {
                ui.add_space(4.);
            }
            let cell = &mut self.rows[r][c];
            if super::tool(ui, Icon::Bold, "Bold cell", cell.bold, true).clicked() {
                cell.bold = !cell.bold;
            }
            let align_icon = match cell.align {
                Align::Left => "text-align-start",
                Align::Center => "text-align-center",
                Align::Right => "text-align-end",
            };
            trigger(ui, Icon::Glyph(align_icon))
                .ui(ui, |ui| {
                    for (align, text) in [
                        (Align::Left, "Left"),
                        (Align::Center, "Center"),
                        (Align::Right, "Right"),
                    ] {
                        if menu::choose(ui, &mut cell.align, align, text).clicked() {
                            ui.close();
                        }
                    }
                })
                .0
                .accessible_name("Cell alignment")
                .on_hover_text("Cell alignment");
            trigger(ui, Icon::Glyph("paint-bucket"))
                .ui(ui, |ui| {
                    menu::submenu(ui, Icon::Type, "Text color", |ui| {
                        colors(ui, &mut cell.color, false)
                    });
                    menu::submenu(ui, Icon::Shapes, "Cell background", |ui| {
                        colors(ui, &mut cell.tint, true)
                    });
                    if menu::action(ui, Icon::Eraser, "Clear formatting").clicked() {
                        let text = std::mem::take(&mut cell.text);
                        *cell = Cell {
                            text,
                            ..Cell::default()
                        };
                        ui.close();
                    }
                })
                .0
                .accessible_name("Colors and formatting")
                .on_hover_text("Colors and formatting");
            trigger(ui, Icon::Glyph("table-cells-merge"))
                .ui(ui, |ui| {
                    for (direction, right, icon) in [
                        ("Merge right", true, Icon::ArrowRight),
                        ("Merge down", false, Icon::ArrowDown),
                    ] {
                        let expanded = self.expand(active, right);
                        if menu::enabled_action(ui, expanded.is_some(), icon, direction).clicked() {
                            self.replace_span(active, expanded);
                            ui.close();
                        }
                    }
                    if menu::enabled_action(
                        ui,
                        active.rows > 1 || active.columns > 1,
                        Icon::Glyph("table-cells-split"),
                        "Unmerge",
                    )
                    .clicked()
                    {
                        self.replace_span(active, None);
                        ui.close();
                    }
                })
                .0
                .accessible_name("Merge or unmerge cells")
                .on_hover_text("Merge or unmerge cells");
            if single_row {
                ui.add_space(4.);
            }
            trigger(ui, Icon::Ellipsis)
                .ui(ui, |ui| {
                    if menu::action(ui, Icon::Reset, "Reset widths").clicked() {
                        self.widths.fill(None);
                        ui.close();
                    }
                    if menu::enabled_action(ui, self.rows.len() > 1, Icon::Trash2, "Delete row")
                        .clicked()
                    {
                        self.remove(r, false);
                        *selected = (r.min(self.rows.len() - 1), c);
                        ui.close();
                    }
                    if menu::enabled_action(
                        ui,
                        self.widths.len() > 1,
                        Icon::Trash2,
                        "Delete column",
                    )
                    .clicked()
                    {
                        self.remove(c, true);
                        *selected = (r, c.min(self.widths.len() - 1));
                        ui.close();
                    }
                })
                .0
                .accessible_name("Table options")
                .on_hover_text("Table options");
        });
    }

    fn show(&mut self, ui: &mut Ui) {
        let (rows, cols) = (self.rows.len(), self.widths.len());
        if rows == 0
            || cols == 0
            || self.rows.iter().any(|row| row.len() != cols)
            || self.merged.iter().any(|s| {
                s.rows == 0
                    || s.columns == 0
                    || s.row.saturating_add(s.rows) > rows
                    || s.column.saturating_add(s.columns) > cols
            })
        {
            ui.colored_label(
                theme::palette().danger,
                "This table has inconsistent cells.",
            );
            return;
        }
        let id = ui.make_persistent_id("simple-table");
        let mut selected = ui
            .data(|d| d.get_temp::<(usize, usize)>(id))
            .unwrap_or_default();
        selected.0 = selected.0.min(rows - 1);
        selected.1 = selected.1.min(cols - 1);
        self.controls(ui, &mut selected);
        let auto =
            ((ui.available_width() - 1.0) / self.widths.len() as f32).clamp(MIN_WIDTH, MAX_WIDTH);
        let mut offsets = vec![0.0];
        for (i, width) in self.widths.iter().enumerate() {
            let value = ui
                .data(|d| d.get_temp::<f32>(id.with(("drag-width", i))))
                .or_else(|| width.map(f32::from))
                .unwrap_or(auto);
            offsets.push(offsets[i] + value.clamp(MIN_WIDTH, MAX_WIDTH));
        }
        ScrollArea::horizontal()
            .id_salt(id.with("columns"))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let size = vec2(offsets[self.widths.len()], HEIGHT * self.rows.len() as f32);
                let (_, area) = ui.allocate_space(size);
                let mut outline = None;
                let mut dividers = Vec::new();
                let mut jump = None;
                for r in 0..self.rows.len() {
                    for c in 0..self.widths.len() {
                        let span = self.span(r, c);
                        if span.row != r || span.column != c {
                            continue;
                        }
                        let bounds = Rect::from_min_max(
                            area.min + vec2(offsets[c], r as f32 * HEIGHT),
                            area.min
                                + vec2(offsets[c + span.columns], (r + span.rows) as f32 * HEIGHT),
                        );
                        let cell = &mut self.rows[r][c];
                        ui.painter().rect(
                            bounds,
                            0,
                            cell.tint.map_or_else(
                                || {
                                    if selected == (r, c) {
                                        theme::palette()
                                            .paper
                                            .lerp_to_gamma(theme::palette().accent, 0.075)
                                    } else {
                                        theme::palette().paper
                                    }
                                },
                                |rgb| swatch(rgb, true),
                            ),
                            Stroke::new(0.5, theme::palette().line),
                            StrokeKind::Inside,
                        );
                        let align = match cell.align {
                            Align::Left => Align2::LEFT_CENTER,
                            Align::Center => Align2::CENTER_CENTER,
                            Align::Right => Align2::RIGHT_CENTER,
                        };
                        let font = if cell.bold {
                            theme::bold(14.0)
                        } else {
                            FontId::proportional(14.0)
                        };
                        let field_id = id.with(("cell", r, c));
                        let field = ui
                            .place(
                                bounds.shrink2(vec2(3.0, 1.0)),
                                TextEdit::singleline(&mut cell.text)
                                    .id(field_id)
                                    .font(font)
                                    .frame(Frame::NONE.inner_margin(Margin::symmetric(4, 2)))
                                    .text_color(cell.color.map_or_else(
                                        || theme::palette().ink,
                                        |rgb| swatch(rgb, false),
                                    ))
                                    .align(align)
                                    .desired_width(f32::INFINITY),
                            )
                            .accessible_name(format!("Row {}, column {}", r + 1, c + 1));
                        if field.has_focus() {
                            crate::editor::block_field(&field);
                            selected = (r, c);
                        }
                        if selected == (r, c) {
                            outline = Some(bounds);
                        }
                        if field.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter))
                            && r + span.rows < self.rows.len()
                        {
                            let next = self.span(r + span.rows, c);
                            jump = Some((next.row, next.column));
                        }
                        dividers.push((r, c + span.columns - 1, bounds));
                    }
                }
                if let Some((r, c)) = jump {
                    selected = (r, c);
                    ui.memory_mut(|m| m.request_focus(id.with(("cell", r, c))));
                }
                if let Some(rect) = outline {
                    ui.painter().rect_stroke(
                        rect,
                        3,
                        Stroke::new(1.25, theme::palette().accent),
                        StrokeKind::Inside,
                    );
                }
                for (r, c, bounds) in dividers {
                    let key = id.with(("drag-width", c));
                    let edge = Rect::from_center_size(
                        pos2(bounds.right() - 1.0, bounds.center().y),
                        vec2(7.0, bounds.height()),
                    );
                    let handle = ui
                        .interact(edge, id.with(("resize", r, c)), Sense::click_and_drag())
                        .on_hover_cursor(CursorIcon::ResizeHorizontal)
                        .on_hover_text("Drag to resize · Double-click to reset");
                    if handle.hovered() || handle.dragged() {
                        ui.painter().vline(
                            bounds.right() - 1.0,
                            area.y_range(),
                            Stroke::new(2.0, theme::palette().accent),
                        );
                    }
                    if handle.double_clicked() {
                        self.widths[c] = None;
                    } else if let Some(delta) = handle.total_drag_delta() {
                        let start = self.widths[c].map_or(auto, f32::from);
                        ui.data_mut(|d| {
                            d.insert_temp(key, (start + delta.x).clamp(MIN_WIDTH, MAX_WIDTH))
                        });
                        ui.ctx().request_repaint();
                    } else if handle.drag_stopped_by(PointerButton::Primary)
                        && let Some(width) = ui.data_mut(|d| d.remove_temp::<f32>(key))
                    {
                        self.widths[c] = Some(width.round() as u16);
                    }
                }
            });
        ui.data_mut(|d| d.insert_temp(id, selected));
    }
}

fn colors(ui: &mut Ui, current: &mut Option<[u8; 3]>, background: bool) {
    if menu::choose(ui, current, None, "Default").clicked() {
        ui.close();
    }
    for (name, rgb, _) in SWATCHES {
        let selected = stored(rgb, background);
        let dot = theme::icon(ui, Icon::CircleDot, 15.0).tint(swatch(rgb, false));
        if menu::option(ui, *current == Some(selected), (dot, name), name).clicked() {
            *current = Some(selected);
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_mode_displays_existing_swatches_without_rewriting_them() {
        let blue = [136, 175, 255];
        let tint = [49, 58, 78];
        assert_eq!(stored(blue, true), tint);
        theme::with_palette(theme::Theme::Linen.palette(), || {
            assert_eq!(swatch(blue, false), TextColor::Blue.foreground());
            assert_eq!(swatch(tint, true), TextColor::Blue.background());
            assert_eq!(swatch([5, 6, 7], true), Color32::from_rgb(5, 6, 7));
        });
        assert_eq!(swatch(tint, true), Color32::from_rgb(49, 58, 78));
    }

    #[test]
    fn cell_addresses_continue_past_z() {
        assert_eq!(address(0, 0), "A1");
        assert_eq!(address(2, 25), "Z3");
        assert_eq!(address(4, 26), "AA5");
        assert_eq!(address(9, 52), "BA10");
    }
}
