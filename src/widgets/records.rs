//! A live, transposed slice of a single database. Record order is independent
//! of view sorting. Missing IDs stay in the block so Restore revives a column.
use super::*;
use crate::{
    database::{Collection, Property, Value, computed::ComputedValues},
    database_ui, menu,
};
use egui::{Align, Button, Label, Layout, Rect, ScrollArea, Sense, UiBuilder};
use parchment_core::widgets::records::Comparison;

mod picker;
#[cfg(test)]
mod tests;

pub(crate) struct Matrix<'a> {
    pub db: &'a Collection,
    pub records: Vec<Id>,
    pub rows: Vec<Row<'a>>,
}

pub(crate) struct Row<'a> {
    pub field: &'a Property,
    pub values: Vec<String>,
    minimum: Option<usize>,
}

pub(crate) fn matrix<'a>(w: &'a Workspace, state: &Comparison) -> Option<Matrix<'a>> {
    let db = w
        .collections
        .get(&state.database?)
        .filter(|db| !w.is_hidden(db.id))?;
    let records: Vec<_> = state
        .records
        .iter()
        .copied()
        .filter(|id| db.records.contains_key(id) && w.pages.contains_key(id) && !w.is_hidden(*id))
        .collect();
    let visible = |p: &Property| !p.archived && !p.hidden_in_record;
    let mut computed = ComputedValues::default();
    if !records.is_empty()
        && db
            .properties
            .iter()
            .any(|p| visible(p) && p.kind.is_computed())
    {
        computed.populate(w, db, &w.hidden_pages(), records.iter().copied(), visible);
    }
    let mut rows = vec![];
    if !records.is_empty() {
        for field in db.properties.iter().filter(|p| visible(p)) {
            let values: Vec<_> = records
                .iter()
                .map(|&id| database_ui::record_value(w, db, &computed, id, field))
                .collect();
            if state.differences_only && values.len() > 1 && values.iter().all(|s| s == &values[0])
            {
                continue;
            }
            // A unique minimum is a visual comparison aid, not a rating.
            // Only use actual numeric fields, never digits parsed from text.
            let minimum = if values.len() > 1 && field.result_kind(&db.properties).is_numeric() {
                let numbers = records.iter().enumerate().filter_map(|(i, &id)| {
                    match computed.value(&db.records[&id], id, field.id)? {
                        Value::Number(n) => Some((i, *n)),
                        _ => None,
                    }
                });
                numbers
                    .clone()
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .and_then(|(index, n)| {
                        let mut others = numbers.filter(|(i, _)| *i != index).peekable();
                        (others.peek().is_some() && others.all(|(_, other)| other > n))
                            .then_some(index)
                    })
            } else {
                None
            };
            rows.push(Row {
                field,
                values,
                minimum,
            });
        }
    }
    Some(Matrix { db, records, rows })
}

pub(super) fn show(
    ui: &mut Ui,
    state: &mut Comparison,
    w: &Workspace,
    locked: bool,
) -> Option<Event> {
    let mut event = None;
    let mut choose = false;
    let database = state
        .database
        .and_then(|id| w.collections.get(&id))
        .filter(|db| !w.is_hidden(db.id));
    let width = ui.available_width();
    let stacked = width < 395.;
    let controls = |ui: &mut Ui, state: &mut Comparison| {
        if width >= 185. {
            theme::checkbox(ui, &mut state.differences_only).accessible_name("Differences only");
            if ui
                .add(
                    Label::new(RichText::new("Differences only").size(13.5))
                        .selectable(false)
                        .sense(Sense::click()),
                )
                .clicked()
            {
                state.differences_only = !state.differences_only;
            }
        } else if tool(
            ui,
            Icon::Glyph("list-filter"),
            "Differences only",
            state.differences_only,
            true,
        )
        .clicked()
        {
            state.differences_only = !state.differences_only;
        }
        tool(ui, Icon::Plus, "Choose records", false, true).clicked()
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(6., 4.);
        if width >= 177. {
            ui.add(
                theme::icon(ui, Kind::RecordComparison.icon(), 17.).tint(theme::palette().accent),
            );
        }
        ui.add(
            Label::new(
                RichText::new("Record comparison").font(theme::bold(if stacked {
                    14.
                } else {
                    15.
                })),
            )
            .truncate(),
        );
        if let Some(db) = database {
            let tools = if locked || stacked { 0. } else { 174. };
            if ui.available_width() > tools + 98. {
                ui.add_space(4.);
                ui.add(theme::icon(ui, Icon::Table, 15.).tint(theme::palette().muted));
                let width = (ui.available_width() - tools - 8.).clamp(48., 240.);
                let link = ui
                    .allocate_ui_with_layout(
                        vec2(width, 24.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(&db.name)
                                        .size(14.)
                                        .color(theme::palette().accent)
                                        .underline(),
                                )
                                .truncate()
                                .sense(Sense::click()),
                            )
                            .on_hover_text(&db.name)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                        },
                    )
                    .inner;
                if link.clicked() {
                    event = Some(Event::Database(db.id));
                }
            }
            if !locked && !stacked && !state.records.is_empty() {
                ui.add_space((ui.available_width() - tools).max(0.));
                choose = controls(ui, state);
            }
        }
    });
    if stacked && !locked && !state.records.is_empty() {
        choose = ui.horizontal(|ui| controls(ui, state)).inner;
    }
    if database.is_some() && !state.records.is_empty() {
        let top = ui.next_widget_position().y;
        ui.painter().hline(
            ui.max_rect().x_range(),
            top - 2.,
            (1., theme::palette().line),
        );
        ui.add_space(5.);
    }
    if let Some(matrix) = matrix(w, state) {
        if matrix.records.len() != state.records.len() {
            ui.weak("Some records are unavailable. Restore them or change the selection.");
        }
        if !matrix.records.is_empty() {
            event = table(ui, w, &matrix).or(event);
            if matrix.rows.is_empty() {
                ui.weak(if state.differences_only {
                    "No differences in visible properties."
                } else {
                    "No visible properties."
                });
            }
        } else if state.records.is_empty() {
            ui.weak("Select records to see their properties side by side.");
        }
    } else {
        ui.weak(if state.database.is_some() {
            "The source database is unavailable."
        } else {
            "Compare records from one database side by side."
        });
    }
    if !locked {
        if database.is_none() || state.records.is_empty() {
            choose |= ui.button("Choose records…").clicked();
        }
        picker::show(ui, state, w, choose);
    }
    event
}

fn table(ui: &mut Ui, w: &Workspace, matrix: &Matrix<'_>) -> Option<Event> {
    let mut action = None;
    let compact = ui.available_width() < 440.;
    let total = matrix.records.len();
    let count = if compact { total.min(2) } else { total };
    let mut start = 0;
    if compact && total > count {
        let id = ui.make_persistent_id("visible-records");
        start = ui
            .data(|d| d.get_temp::<usize>(id))
            .unwrap_or(0)
            .min(total - count);
        ui.horizontal(|ui| {
            if tool(ui, Icon::ChevronLeft, "Previous record", false, start > 0).clicked() {
                start -= 1;
            }
            ui.weak(format!("{}–{} / {total}", start + 1, start + count));
            if tool(
                ui,
                Icon::ChevronRight,
                "Next record",
                false,
                start + count < total,
            )
            .clicked()
            {
                start += 1;
            }
        });
        ui.data_mut(|d| d.insert_temp(id, start));
    }
    let records = &matrix.records[start..start + count];
    let key = if compact {
        0.
    } else {
        (ui.available_width() * 0.22).clamp(132., 166.)
    };
    let col = ((ui.available_width() - key) / count as f32).max(if compact { 95. } else { 146. });
    let width = key + col * count as f32;
    let pictures = records.iter().any(|id| w.pages[id].cover.is_some());
    let height = if pictures {
        ((col - 18.) * 0.55).clamp(78., 124.) + 46.
    } else {
        38.
    };
    ScrollArea::horizontal()
        .min_scrolled_width(0.)
        .id_salt("record-matrix")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let (header, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let label = |ui: &mut Ui, rect: Rect| {
                ui.new_child(
                    UiBuilder::new()
                        .max_rect(rect.shrink2(vec2(9., 0.)))
                        .layout(Layout::left_to_right(Align::Center)),
                )
            };
            let cell = |row: Rect, i: usize| {
                Rect::from_min_size(
                    row.min + vec2(key + i as f32 * col, 0.),
                    vec2(col, row.height()),
                )
            };
            let title = Rect::from_min_size(header.min, vec2(key, 36.));
            if !compact {
                label(ui, title).weak("Property");
            }
            for (i, &id) in records.iter().enumerate() {
                let page = &w.pages[&id];
                let area = cell(header, i);
                if let Some(cover) = &page.cover
                    && ui.is_rect_visible(area)
                {
                    let photo = Rect::from_min_max(
                        area.min + vec2(9., 8.),
                        area.right_bottom() - vec2(9., 38.),
                    );
                    database_ui::thumbnail_with_corners(ui, page.id, cover, photo, 7.into());
                }
                let name = page.display_title();
                let line =
                    Rect::from_min_max(area.left_bottom() - vec2(0., 38.), area.right_bottom());
                let mut slot = label(ui, line);
                slot.spacing_mut().item_spacing.x = 4.;
                slot.set_width((slot.available_width() - 19.).max(1.));
                let link = slot.add(
                    Label::new(
                        RichText::new(name)
                            .font(theme::bold(if compact { 14. } else { 15. }))
                            .color(theme::palette().accent),
                    )
                    .truncate()
                    .selectable(false),
                );
                theme::icon(&slot, Icon::Glyph("arrow-up-right"), 14.)
                    .tint(theme::palette().accent)
                    .paint_at(
                        &slot,
                        Rect::from_center_size(
                            link.rect.right_center() + vec2(10., 0.),
                            vec2(14., 14.),
                        ),
                    );
                let response = ui
                    .interact(
                        area,
                        ui.scope_id().with(("compare-record", id)),
                        Sense::click(),
                    )
                    .accessible_name(format!("Open {name}"))
                    .on_hover_text(name)
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if let Some(destination) = menu::page_shortcut(&response) {
                    action = Some(Event::PageShortcut {
                        page: id,
                        destination,
                        block: None,
                    });
                } else if response.clicked() {
                    action = Some(Event::Page(id));
                }
            }
            let stroke = Stroke::new(1., theme::palette().line);
            for row in &matrix.rows {
                let (mut rect, _) = ui.allocate_exact_size(
                    vec2(width, if compact { 59. } else { 36. }),
                    Sense::hover(),
                );
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                ui.painter().hline(rect.x_range(), rect.top(), stroke);
                let name = if compact {
                    let name = Rect::from_min_size(rect.min, vec2(width, 26.));
                    rect.min.y += 26.;
                    name
                } else {
                    Rect::from_min_size(rect.min, vec2(key, rect.height()))
                };
                let mut slot = label(ui, name);
                slot.spacing_mut().item_spacing.x = 6.;
                slot.add(
                    theme::icon(&slot, database_ui::property_icon(row.field), 15.)
                        .tint(theme::palette().muted),
                );
                slot.add(
                    Label::new(
                        RichText::new(&row.field.name)
                            .size(14.)
                            .color(theme::palette().nav_text),
                    )
                    .truncate(),
                )
                .on_hover_text(&row.field.name);
                for (i, value) in row.values[start..start + count].iter().enumerate() {
                    let area = cell(rect, i);
                    if !ui.is_rect_visible(area) {
                        continue;
                    }
                    let mut slot = label(ui, area);
                    slot.spacing_mut().item_spacing.x = 6.;
                    if let Some(Value::Select(id)) =
                        matrix.db.records[&records[i]].get(&row.field.id)
                    {
                        let choice = row.field.options.iter().find(|option| option.id == *id);
                        let (dot, _) = slot.allocate_exact_size(vec2(9., 9.), Sense::hover());
                        slot.painter().circle_filled(
                            dot.center(),
                            4.5,
                            database_ui::choice_colors(choice).0,
                        );
                    }
                    if row.minimum == Some(start + i) {
                        slot.add(
                            Label::new(
                                RichText::new(value)
                                    .font(theme::bold(14.))
                                    .color(theme::palette().success),
                            )
                            .truncate(),
                        )
                        .on_hover_text(format!("{value} · Lowest value"));
                    } else {
                        slot.add(Label::new(RichText::new(value).size(14.)).truncate())
                            .on_hover_text(value);
                    }
                }
            }
            for i in usize::from(compact)..count {
                ui.painter().vline(
                    cell(header, i).left(),
                    header.top()..=if compact {
                        header.bottom()
                    } else {
                        ui.min_rect().bottom()
                    },
                    stroke,
                );
            }
        });
    action
}

impl Matrix<'_> {
    pub(crate) fn cells<'a>(
        &'a self,
        workspace: &'a Workspace,
    ) -> impl Iterator<Item = Vec<&'a str>> {
        let heading = std::iter::once("Property")
            .chain(
                self.records
                    .iter()
                    .map(|id| workspace.pages[id].display_title()),
            )
            .collect();
        std::iter::once(heading).chain(self.rows.iter().map(|row| {
            std::iter::once(row.field.name.as_str())
                .chain(row.values.iter().map(String::as_str))
                .collect()
        }))
    }
}
