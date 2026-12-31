use super::grid::{Grid, SELECT_WIDTH};
use super::*;
use egui::{CursorIcon, PointerButton, Rect, Sense, pos2, vec2};

const ADD_WIDTH: f32 = 36.0;
const SUMMARY_HEIGHT: f32 = 38.0;

#[derive(Clone, Copy)]
struct FocusedTableCell {
    widget: egui::Id,
    page: Id,
    field: Field,
    row: usize,
}

fn track_table_focus(
    ui: &Ui,
    page: Id,
    field: Field,
    row: usize,
    focused: &mut Option<FocusedTableCell>,
) {
    let widget = ui.make_persistent_id("cell-text");
    if ui.memory(|memory| memory.has_focus(widget)) {
        *focused = Some(FocusedTableCell {
            widget,
            page,
            field,
            row,
        });
    }
}

fn column_width(kind: PropertyKind, compact: bool) -> f32 {
    match kind {
        PropertyKind::Number | PropertyKind::Formula | PropertyKind::Rollup if compact => 56.0,
        PropertyKind::Select if compact => 118.0,
        PropertyKind::Number | PropertyKind::Formula | PropertyKind::Rollup => 92.0,
        PropertyKind::Checkbox => 88.0,
        PropertyKind::Date => 168.0,
        PropertyKind::Created | PropertyKind::Edited => 165.0,
        PropertyKind::AutoId => 86.0,
        PropertyKind::AiSummary => {
            if compact {
                168.
            } else {
                258.
            }
        }
        _ => 144.0,
    }
}

/// One retained query owns its filtered totals and complete row geometry.
/// The caller replaces this cache on edits, view changes or folded groups.
#[derive(Default)]
pub(super) struct Cache {
    heights: Option<(u64, wrapping::Rows)>,
    summaries: Option<Vec<Option<Summary>>>,
}

impl Cache {
    pub(super) fn invalidate(&mut self, db: &Collection, view: &View, fields: &BTreeSet<Id>) {
        if view.calculations.keys().any(|id| fields.contains(id)) {
            self.summaries = None;
        }
        if view
            .columns
            .iter()
            .any(|id| fields.contains(id) && db.property(*id).is_some_and(|p| p.wrap_text))
        {
            self.heights = None;
        }
    }
}

pub(super) fn table(
    ui: &mut Ui,
    view: &View,
    data: TableData<'_>,
    rows: &[Id],
    height: f32,
    record: &mut RecordSelection,
) -> Grid {
    let TableData {
        groups,
        cache,
        workspace,
        collection,
        computed,
        relation_targets,
        panel,
    } = data;
    let db = workspace.collections.get_mut(&collection).unwrap();
    let pages = &workspace.pages;
    let focus_key = ui.make_persistent_id("table-focus");
    let filtered = rows;
    let rows = groups.map_or(rows, |g| g.ids.as_slice());
    let visible = rows;
    let editing = ui
        .data(|data| data.get_temp::<FocusedTableCell>(focus_key))
        .filter(|previous| ui.memory(|memory| memory.has_focus(previous.widget)));
    let adjusted = if let Some(previous) = editing
        && groups.is_none()
        && db.records.contains_key(&previous.page)
        && pages.get(&previous.page).is_some_and(|page| !page.trashed)
        && rows.get(previous.row) != Some(&previous.page)
    {
        // Live changes to a filtered or sorted value must not move a focused editor.
        let mut adjusted = rows.to_vec();
        adjusted.retain(|id| *id != previous.page);
        adjusted.insert(previous.row.min(adjusted.len()), previous.page);
        Some(adjusted)
    } else {
        None
    };
    // A focused editor may still be visible after ceasing to match a filter.
    // Keep summaries consistent with the actual filtered count.
    let rows = adjusted.as_deref().unwrap_or(rows);
    let mut focused = None;
    let available = ui.available_width();
    let index = db.views.iter().position(|v| v.id == view.id).unwrap();
    let key = ui.make_persistent_id("columns");
    let mut columns = fit(view, &db.properties, available - SELECT_WIDTH);
    if let Some(preview) = resize(ui, key, &columns, &mut db.views[index]) {
        columns = fit(&preview, &db.properties, available - SELECT_WIDTH);
    }
    let mut grid = Grid::new(
        ui,
        visible,
        columns.iter().map(|c| c.field).collect(),
        editing.map(|edit| {
            let multiline = matches!(edit.field, Field::Property(id) if db.property(id)
                .is_some_and(|p| p.kind == PropertyKind::Text && p.wrap_text));
            (edit.page, edit.field, multiline)
        }),
    );
    let height_key = egui::epaint::util::hash((
        ui.ctx().pixels_per_point().to_bits(),
        egui::TextStyle::Body.resolve(ui.style()),
        adjusted.as_ref().and(editing).map(|e| (e.page, e.row)),
        columns
            .iter()
            .map(|c| c.width.to_bits())
            .collect::<Vec<_>>(),
    ));
    if cache
        .heights
        .as_ref()
        .is_none_or(|(key, _)| *key != height_key)
    {
        let heights = wrapping::Rows::measure(
            ui,
            db,
            rows,
            groups,
            columns.iter().filter_map(|c| {
                let i = c.property?;
                Some((&db.properties[i], c.width - 2. * c.inset()))
            }),
        );
        cache.heights = Some((height_key, heights));
    }
    let heights = &cache.heights.as_ref().unwrap().1;
    let summaries = cache.summaries.get_or_insert_with(|| {
        columns
            .iter()
            .map(|column| match column.property {
                Some(index) => {
                    let property = &db.properties[index];
                    view.calculations
                        .get(&property.id)
                        .map(|&metric| Summary::calculate(db, property, metric, filtered, computed))
                }
                None => view.title_calculation.map(|metric| {
                    let filled = filtered
                        .iter()
                        .filter(|id| !pages[id].title.trim().is_empty())
                        .count();
                    let count = if metric == Calculation::CountEmpty {
                        filtered.len() - filled
                    } else {
                        filled
                    };
                    Summary {
                        metric,
                        value: count.to_string(),
                        tooltip: format!("{} · {} {count}", title_label(view), metric.label()),
                    }
                }),
            })
            .collect()
    });
    let width = SELECT_WIDTH + columns.iter().map(|c| c.width).sum::<f32>() + ADD_WIDTH;
    let table_width = available.max(width);
    let overflow = width > available.ceil();
    let gutter = if overflow { 6.0 } else { 0.0 };
    let rows_height = height - gutter - SUMMARY_HEIGHT;

    let mut area = ScrollArea::new([overflow, false])
        .scroll_source(scroll_source(ui))
        .id_salt(("table-columns", overflow))
        .auto_shrink([false, true])
        .animated(false);
    // Reveal a freshly added column, even when its header starts offscreen.
    if overflow && panel.is_some_and(|p| p.reveal_column) {
        area = area.horizontal_scroll_offset(width - available);
    }
    let mut create_in = None;
    let mut add_child = None;
    area.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let (heading, _) =
            ui.allocate_exact_size(vec2(table_width, TABLE_HEADER_HEIGHT), Sense::hover());
        grid.selector(ui, heading, None, visible);
        let mut header = heading;
        header.min.x += SELECT_WIDTH;
        let db = workspace.collections.get_mut(&collection).unwrap();
        let drag = headers(
            ui,
            key,
            header,
            &columns,
            &db.properties,
            &mut db.views[index],
            panel,
        );
        table_rule(ui, heading.left_top(), table_width);
        table_rule(ui, heading.left_bottom(), table_width);
        let body = ScrollArea::vertical()
            .scroll_source(scroll_source(ui))
            .animated(!theme::touch(ui.ctx()))
            .id_salt("table-rows")
            .max_height(rows_height.max(ROW_HEIGHT))
            .min_scrolled_width(table_width);
        heights.show(ui, body, |ui, range| {
            // The inner vertical scroller would otherwise capture
            // horizontal swipes whenever the table has many rows.
            // Dispatch both axes to their respective scroll areas,
            // below the inline editors and the explicit range tool.
            if overflow && theme::touch(ui.ctx()) && !grid.selecting_cells() {
                let body = ui.max_rect().intersect(ui.clip_rect());
                if body.is_positive() {
                    let pan = ui.interact(body, key.with("pan-table"), Sense::drag());
                    if pan.dragged() {
                        ui.scroll_with_delta(pan.drag_delta());
                    }
                }
            }
            let origin = ui.next_widget_position() + vec2(SELECT_WIDTH, -heights.top(range.start));
            grid.body(
                ui,
                origin,
                rows,
                columns.iter().map(|c| c.width),
                groups,
                heights,
            );
            // The grid still sees all column widths for range selection,
            // keyboard navigation and scrolling. Only attach editors and
            // calculate display values inside the visible rectangle.
            let clip = ui.clip_rect();
            let mut x = origin.x;
            let mut painted = Vec::new();
            for c in &columns {
                if (x < clip.right() && x + c.width > clip.left())
                    || editing.is_some_and(|e| e.field == c.field)
                {
                    painted.push((x, c));
                }
                x += c.width;
            }
            let visible_ids = range.clone().filter_map(|line| {
                let row = match groups {
                    Some(g) => g.lines[line]?,
                    None => line,
                };
                Some(rows[row])
            });
            computed.populate(
                workspace,
                &workspace.collections[&collection],
                relation_targets.hidden_pages(),
                visible_ids,
                |p| {
                    let field = Field::Property(p.id);
                    painted.iter().any(|(_, c)| c.field == field)
                        || view
                            .formatting
                            .iter()
                            .any(|rule| rule.condition.field == field)
                },
            );
            let db = workspace.collections.get_mut(&collection).unwrap();
            let pages = &mut workspace.pages;
            for line in range {
                let row = if let Some(g) = groups {
                    let Some(row) = g.lines[line] else {
                        if let Some(choice) = g.header(ui, line, table_width, ROW_HEIGHT) {
                            create_in = Some(choice);
                        }
                        continue;
                    };
                    row
                } else {
                    line
                };
                let id = rows[row];
                let values = db.records.get_mut(&id).unwrap();
                let selected = record.current == Some(id);
                let (bounds, _) =
                    ui.allocate_exact_size(vec2(table_width, heights.height(line)), Sense::hover());
                let row_tint = super::formatting::color(
                    view,
                    &db.properties,
                    &pages[&id],
                    values,
                    computed,
                    None,
                );
                if selected || grid.row_selected(id) {
                    ui.painter().rect_filled(bounds, 0, theme::palette().tint);
                } else if let Some(tint) = row_tint {
                    ui.painter().rect_filled(bounds, 0, tint);
                } else if ui.rect_contains_pointer(bounds) {
                    ui.painter().rect_filled(bounds, 0, theme::palette().hover);
                }
                if selected {
                    let mut marker = bounds.shrink2(vec2(0.0, 1.0));
                    marker.set_width(3.0);
                    ui.painter()
                        .rect_filled(marker, 1.5, theme::palette().accent);
                }
                grid.selector(ui, bounds, Some(id), visible);
                for &(left, c) in &painted {
                    // Each editor gets a fixed slot and an ID independent of
                    // column order. Long values cannot widen later cells.
                    let slot = Rect::from_min_size(
                        pos2(left, bounds.top()),
                        vec2(c.width, bounds.height()),
                    );
                    if !selected
                        && !grid.row_selected(id)
                        && let Some(tint) = super::formatting::color(
                            view,
                            &db.properties,
                            &pages[&id],
                            values,
                            computed,
                            Some(c.field),
                        )
                    {
                        ui.painter().rect_filled(slot, 0, tint);
                    }
                    let content = slot.shrink2(vec2(c.inset(), 0.0));
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .scope_id(key.with((id, c.field)))
                            .max_rect(content)
                            .layout(egui::Layout::left_to_right(Align::Center)),
                    );
                    child.shrink_clip_rect(slot);
                    child.spacing_mut().item_spacing.x = 0.0;
                    if grid.selecting_cells() {
                        child.visuals_mut().disabled_alpha = 1.0;
                        child.disable();
                    }
                    if let Some(i) = c.property {
                        let p = &db.properties[i];
                        if let Some(trigger) = cell(
                            &mut child,
                            p,
                            values,
                            content.width(),
                            CellLayout::Row,
                            RecordCellContext {
                                collection,
                                current: id,
                                pages,
                                targets: relation_targets,
                                computed,
                            },
                        ) {
                            Dropdown::toggle(panel, SettingsPanel::Computed(p.id), &trigger, false);
                        }
                        track_table_focus(&child, id, c.field, row, &mut focused);
                    } else {
                        if let Some(g) = groups {
                            g.prefix(&mut child, id);
                        }
                        let response = record_name(
                            &mut child,
                            pages.get_mut(&id).unwrap(),
                            selected,
                            !view.hide_page_icons,
                        );
                        record.activate_with_menu(&response, id, |ui| {
                            if menu::action(ui, Icon::Glyph("corner-down-right"), "Add sub-item")
                                .clicked()
                            {
                                add_child = Some(id);
                                ui.close();
                            }
                        });
                    }
                }
                table_rule(ui, bounds.left_bottom(), table_width);
            }
            grid.paint_range(ui);
        });
        // Keep the last row above New record and inside the same horizontal
        // scroller as the header, including during a live column resize.
        let db = workspace.collections.get_mut(&collection).unwrap();
        let saved = &mut db.views[index];
        summary_row(
            ui,
            key,
            table_width,
            &columns,
            summaries,
            &db.properties,
            saved,
        );
        if overflow {
            ui.add_space(gutter);
        }
        if let Some(drag) = drag {
            drag.show(ui, header, &columns, saved);
        }
    });
    ui.data_mut(|data| {
        if let Some(focused) = focused {
            data.insert_temp(focus_key, focused);
        } else {
            data.remove::<FocusedTableCell>(focus_key);
        }
    });
    let db = workspace.collections.get_mut(&collection).unwrap();
    let pages = &mut workspace.pages;
    if let (Some(g), Some(choice)) = (groups, create_in) {
        record.open = Some(g.create(db, pages, view, choice));
    }
    if let Some(parent) = add_child {
        let child = db.add_record_in_view(pages, view);
        db.set_parent_record(child, Some(parent));
        ui.data_mut(|d| {
            d.insert_temp(ui.make_persistent_id(("sub-items", view.id, parent)), false)
        });
        record.open = Some(child);
    }
    grid
}

fn table_rule(ui: &Ui, start: egui::Pos2, width: f32) {
    ui.painter().line_segment(
        [start, start + egui::vec2(width, 0.0)],
        Stroke::new(1.0, theme::palette().line),
    );
}

fn record_name(ui: &mut Ui, page: &mut Page, selected: bool, show_icon: bool) -> egui::Response {
    if show_icon {
        crate::page_icons::button(
            ui,
            page,
            16.0,
            if selected {
                theme::palette().accent
            } else {
                theme::palette().muted
            },
        );
    }
    let title = page.display_title();
    let width = ui.available_width();
    let response = ui
        .add(
            Button::new((
                RichText::new(title).size(if width < 132.0 { 14.0 } else { 15.0 }),
                Atom::grow(),
            ))
            .frame(false)
            .min_size(vec2(width, 28.0))
            .truncate(),
        )
        .accessible_name(format!("Open {title}"))
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(title);
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.shrink(2.0),
            4.0,
            Stroke::new(1.0, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
    }
    response
}

struct Column {
    field: Field,
    result: PropertyKind,
    property: Option<usize>,
    width: f32,
}

impl Column {
    fn inset(&self) -> f32 {
        if self.width < 90. { 4. } else { 8. }
    }
}

struct Summary {
    metric: Calculation,
    value: String,
    tooltip: String,
}

impl Summary {
    fn calculate(
        db: &Collection,
        property: &Property,
        metric: Calculation,
        rows: &[Id],
        computed: &ComputedValues,
    ) -> Self {
        let result = db.calculate(property.id, metric, rows, computed);
        let value = match (metric, result) {
            (_, None) => "—".to_owned(),
            (Calculation::CountFilled | Calculation::CountEmpty, Some(value)) => value.to_string(),
            (_, Some(value)) => format_number(property, value),
        };
        let mut tooltip = format!("{} · {} {value}", property.name, metric.label());
        if result.is_none()
            && let Some(error) = rows
                .iter()
                .find_map(|&row| computed.error(row, property.id))
        {
            tooltip.push('\n');
            tooltip.push_str(error);
        }
        Self {
            metric,
            value,
            tooltip,
        }
    }

    fn compact_label(&self) -> &'static str {
        match self.metric {
            Calculation::CountFilled => "Filled",
            Calculation::CountEmpty => "Empty",
            Calculation::Sum => "Sum",
            Calculation::Average => "Avg",
            Calculation::Min => "Min",
            Calculation::Max => "Max",
        }
    }
}

fn summary_row(
    ui: &mut Ui,
    key: egui::Id,
    width: f32,
    columns: &[Column],
    summaries: &[Option<Summary>],
    properties: &[Property],
    view: &mut View,
) {
    let (row, _) = ui.allocate_exact_size(vec2(width, SUMMARY_HEIGHT), Sense::hover());
    ui.painter().rect_filled(row, 0, theme::palette().inspector);
    table_rule(ui, row.left_top(), width);
    table_rule(ui, row.left_bottom(), width);
    let mut x = row.left() + SELECT_WIDTH;
    for (column, summary) in columns.iter().zip(summaries) {
        let slot = Rect::from_min_size(pos2(x, row.top()), vec2(column.width, row.height()));
        x += column.width;
        let kind = column.result;
        let name = column
            .property
            .map_or_else(|| title_label(view), |i| &properties[i].name);
        let response = ui
            .interact(slot, key.with(("summary", column.field)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let summary = summary.as_ref();
        let description = summary.map_or_else(
            || format!("Choose a summary for {name}"),
            |s| s.tooltip.clone(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &description)
        });
        let popup = egui::Popup::menu(&response)
            .gap(4.0)
            .style(menu::style)
            .show(|ui| {
                menu::prepare(ui);
                menu::bounded(ui, |ui| {
                    let current = summary.map(|s| s.metric);
                    for metric in std::iter::once(None).chain(
                        Calculation::ALL
                            .into_iter()
                            .filter(|choice| choice.supports(kind))
                            .map(Some),
                    ) {
                        let label = metric.map_or("None", Calculation::label);
                        if menu::choice(ui, metric == current, label).clicked() {
                            match (column.field, metric) {
                                (Field::Title, _) => view.title_calculation = metric,
                                (Field::Property(id), Some(value)) => {
                                    view.calculations.insert(id, value);
                                }
                                (Field::Property(id), None) => {
                                    view.calculations.remove(&id);
                                }
                            }
                            ui.close();
                        }
                    }
                });
            });
        let active = popup.is_some();
        if active || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(
                slot.shrink(3.0),
                5,
                if active {
                    theme::palette().tint
                } else {
                    theme::palette().hover
                },
            );
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                slot.shrink(3.0),
                5,
                Stroke::new(1.0, theme::palette().accent),
                egui::StrokeKind::Inside,
            );
        }
        if !active {
            response.on_hover_text(description);
        }
        // An unset calculation has no visible text or glyph, but retains
        // the full cell hit area and the same keyboard focus behavior.
        let Some(s) = summary else {
            continue;
        };
        let right = kind.is_numeric();
        let inset = if slot.width() < 90.0 { 4.0 } else { 8.0 };
        let content = slot.shrink2(vec2(inset, 0.0));
        let caption = s.compact_label();
        if !summary_line(ui, content, right, caption, &s.value) {
            // A narrow column can stack its caption and value without growing the row.
            summary_line(ui, content.translate(vec2(0.0, -7.5)), right, caption, "");
            summary_line(ui, content.translate(vec2(0.0, 7.5)), right, "", &s.value);
        }
    }
}

/// Returns false without painting if a caption and value need separate lines.
fn summary_line(ui: &Ui, rect: Rect, right: bool, caption: &str, value: &str) -> bool {
    let arrow = !caption.is_empty();
    let gap = if arrow { 15.0 } else { 0.0 };
    let mut job = egui::text::LayoutJob {
        wrap: egui::text::TextWrapping::truncate_at_width((rect.width() - gap).max(1.0)),
        ..Default::default()
    };
    if arrow {
        let size = if rect.width() < 70.0 { 11.0 } else { 12.5 };
        job.append(
            caption,
            0.0,
            egui::text::TextFormat::simple(
                egui::FontId::proportional(size),
                theme::palette().muted,
            ),
        );
    }
    if !value.is_empty() {
        job.append(
            value,
            if arrow { 6.0 } else { 0.0 },
            egui::text::TextFormat::simple(bold(12.5), theme::palette().ink),
        );
    }
    let text = ui.painter().layout_job(job);
    if text.elided && arrow && !value.is_empty() {
        return false;
    }
    let x = if right {
        rect.right() - text.size().x - gap
    } else {
        rect.left()
    };
    let y = rect.center().y;
    if arrow {
        theme::icon(ui, Icon::ChevronDown, 12.0)
            .tint(theme::palette().muted)
            .paint_at(
                ui,
                Rect::from_center_size(pos2(x + text.size().x + 9.0, y), egui::Vec2::splat(12.0)),
            );
    }
    ui.painter()
        .galley(pos2(x, y - text.size().y * 0.5), text, theme::palette().ink);
    true
}

fn fit(view: &View, properties: &[Property], available: f32) -> Vec<Column> {
    let columns = layout(view, properties, available, false);
    if columns.iter().map(|c| c.width).sum::<f32>() + ADD_WIDTH > available.ceil() {
        layout(view, properties, available, true)
    } else {
        columns
    }
}

fn layout(view: &View, properties: &[Property], available: f32, compact: bool) -> Vec<Column> {
    let mut fields = Vec::new();
    let mut automatic = 0;
    let mut remaining = available - ADD_WIDTH;
    for field in view.table_fields() {
        let property = match field {
            Field::Title => None,
            Field::Property(id) => {
                let Some(property) = properties.iter().position(|p| p.id == id && !p.archived)
                else {
                    continue;
                };
                Some(property)
            }
        };
        let result = property.map_or(PropertyKind::Text, |i| {
            properties[i].result_kind(properties)
        });
        let width = view.column_width(field).unwrap_or_else(|| {
            if property.is_some() {
                automatic += 1;
                column_width(result, compact)
            } else {
                0.0
            }
        });
        remaining -= width;
        fields.push(Column {
            field,
            result,
            property,
            width,
        });
    }
    // Retain the responsive defaults until the first manual resize.
    if let Some(title) = fields.iter_mut().find(|c| c.width == 0.0) {
        let max = if automatic == 0 { f32::INFINITY } else { 286.0 };
        title.width = remaining.clamp(if compact { 148.0 } else { 180.0 }, max);
        remaining -= title.width;
    }
    if remaining > 0.0 && automatic > 0 {
        for field in &mut fields {
            if field.property.is_some() && view.column_width(field.field).is_none() {
                let extra = (remaining / automatic as f32).round();
                field.width += extra;
                remaining -= extra;
                automatic -= 1;
            }
        }
    }
    fields
}

fn resize(ui: &Ui, key: egui::Id, columns: &[Column], saved: &mut View) -> Option<View> {
    let ctx = ui.ctx();
    let pointer = ctx.pointer_interact_pos()?;
    let released = ui.input(|i| i.pointer.primary_released());
    let handle = if released {
        ctx.drag_stopped_id()?
    } else if ui.input(|i| i.pointer.primary_down()) {
        ctx.dragged_id()?
    } else {
        return None;
    };
    let index = columns
        .iter()
        .position(|c| key.with(("resize", c.field)) == handle)?;
    if ctx.drag_started_id() == Some(handle) {
        let origin = ui.input(|i| i.pointer.press_origin())?;
        ui.data_mut(|d| d.insert_temp(handle, origin.x));
    }
    let origin = ui.data(|d| d.get_temp::<f32>(handle))?;
    let column = &columns[index];
    let minimum = if column.field == Field::Title {
        88.0
    } else {
        56.0
    };
    let width = (column.width + pointer.x - origin)
        .round()
        .clamp(minimum, 4096.0);

    // Keep the dragged edge under the pointer. Unpinned columns to its
    // right can still use spare space before we need to scroll.
    let mut preview = saved.clone();
    for c in &columns[..index] {
        preview.set_column_width(c.field, c.width);
    }
    preview.set_column_width(column.field, width);
    if released {
        // Commit exactly once so one Undo restores the previous layout.
        saved.clone_from(&preview);
        ui.data_mut(|d| d.remove::<f32>(handle));
    }
    Some(preview)
}

fn headers(
    ui: &mut Ui,
    key: egui::Id,
    heading: Rect,
    columns: &[Column],
    properties: &[Property],
    view: &mut View,
    panel: &mut Option<Dropdown>,
) -> Option<Drag> {
    let mut left = heading.left();
    let mut drag = None;
    let arrange = can_arrange(ui);
    let grip = if !arrange {
        0.
    } else if theme::touch(ui.ctx()) {
        10.
    } else {
        4.
    };
    for column in columns {
        let field = column.field;
        let name = column
            .property
            .map_or_else(|| title_label(view), |i| properties[i].name.as_str());
        let label = if name.is_empty() { "Untitled" } else { name };
        let bounds = Rect::from_min_size(
            pos2(left, heading.top()),
            vec2(column.width, heading.height()),
        );
        left += column.width;
        let button = ui
            .interact(
                bounds.shrink2(vec2(grip, 0.0)),
                key.with(field),
                if arrange {
                    Sense::click_and_drag()
                } else {
                    Sense::click()
                },
            )
            .on_hover_cursor(if arrange {
                CursorIcon::Grab
            } else {
                CursorIcon::PointingHand
            })
            .on_hover_text(if arrange {
                format!("{label} · Click to edit or drag to move")
            } else {
                format!("Edit {label}")
            });
        button.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                ui.is_enabled(),
                format!("Edit column {label}"),
            )
        });
        let active = SettingsPanel::Column(field);
        if panel.is_some_and(|p| p.reveal_column && p.active == active) {
            *panel = Some(Dropdown::new(active, &button, false));
        }
        if button.clicked() || button.secondary_clicked() {
            Dropdown::toggle(panel, active, &button, false);
        }
        let moving = button.dragged_by(PointerButton::Primary);
        let editing = panel.is_some_and(|p| p.active == active);
        if moving || button.drag_stopped_by(PointerButton::Primary) {
            drag = Some(Drag::Move {
                field,
                released: !moving,
            });
        }
        if moving || editing || button.hovered() || button.has_focus() {
            ui.painter().rect_filled(
                bounds.shrink(3.0),
                5,
                if moving || editing {
                    theme::palette().tint
                } else {
                    theme::palette().hover
                },
            );
        }
        if button.has_focus() {
            ui.painter().rect_stroke(
                bounds.shrink(3.0),
                5,
                Stroke::new(1.0, theme::palette().accent),
                egui::StrokeKind::Inside,
            );
        }
        if ui.is_rect_visible(bounds) {
            let icon = column
                .property
                .map_or(Icon::FileText, |i| property_icon(&properties[i]));
            header_title(ui, column, bounds, label, moving || editing, icon);
        }

        if !arrange {
            ui.painter().vline(
                left,
                bounds.shrink(10.0).y_range(),
                Stroke::new(1.0, theme::palette().line),
            );
            continue;
        }
        let edge = ui
            .interact(
                Rect::from_center_size(bounds.right_center(), vec2(grip * 2.0, bounds.height())),
                key.with(("resize", field)),
                Sense::click_and_drag(),
            )
            .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal)
            .on_hover_text("Drag to resize · Double-click to reset all widths");
        if edge.double_clicked() {
            view.reset_column_widths();
        }
        if edge.dragged_by(PointerButton::Primary) {
            drag = Some(Drag::Resize(left));
        }
        let stroke = if edge.hovered() {
            Stroke::new(2.0, theme::palette().accent)
        } else {
            Stroke::new(1.0, theme::palette().line)
        };
        ui.painter()
            .vline(left, bounds.shrink(10.0).y_range(), stroke);
    }

    let rect = Rect::from_min_size(
        pos2(left, heading.top()),
        vec2(ADD_WIDTH, TABLE_HEADER_HEIGHT),
    );
    let add = ui
        .interact(rect.shrink(4.0), key.with("add"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Add column");
    add.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Add column")
    });
    let active = panel.is_some_and(|p| p.active == SettingsPanel::AddColumn);
    if add.hovered() || add.has_focus() || active {
        ui.painter().rect_filled(
            add.rect,
            5,
            if active {
                theme::palette().tint
            } else {
                theme::palette().hover
            },
        );
    }
    theme::icon(ui, Icon::Plus, 16.0)
        .tint(if active {
            theme::palette().accent
        } else {
            theme::palette().muted
        })
        .paint_at(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)));
    if add.clicked() {
        Dropdown::toggle(panel, SettingsPanel::AddColumn, &add, true);
    }
    drag
}

fn header_title(ui: &Ui, column: &Column, rect: Rect, label: &str, active: bool, icon: Icon) {
    let right = column.result.is_numeric();
    let small = rect.width() < 78.0;
    let glyph = if small { 0.0 } else { 22.0 };
    let inset = if small { 5.0 } else { 9.0 };
    let color = if active {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    let font = egui::FontId::proportional(if small { 13.0 } else { 14.0 });
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 2.0 * inset - glyph);
    let text = ui.painter().layout_job(job);
    let x = if right {
        rect.right() - text.size().x - inset
    } else {
        rect.left() + inset + glyph
    };
    if !small {
        let center = pos2(x - 14.0, rect.center().y);
        theme::icon(ui, icon, 16.0)
            .tint(color)
            .paint_at(ui, Rect::from_center_size(center, vec2(16.0, 16.0)));
    }
    let origin = pos2(x, rect.center().y - text.size().y * 0.5);
    ui.painter().galley(origin, text, color);
}

enum Drag {
    Resize(f32),
    Move { field: Field, released: bool },
}

impl Drag {
    fn show(self, ui: &Ui, header: Rect, columns: &[Column], saved: &mut View) {
        let bounds = ui.min_rect().intersect(ui.clip_rect());
        let x = match self {
            Self::Resize(x) => x,
            Self::Move { field, released } => {
                let Some(pointer) = ui.ctx().pointer_interact_pos() else {
                    return;
                };
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                if !bounds.expand(4.0).contains(pointer) {
                    return;
                }
                let mut x = header.left();
                let mut before = None;
                for column in columns {
                    if pointer.x < x + column.width * 0.5 {
                        before = Some(column.field);
                        break;
                    }
                    x += column.width;
                }
                if released {
                    saved.move_column(field, before);
                    ui.ctx().request_repaint();
                } else {
                    let speed = ui.input(|input| input.stable_dt.min(0.05)) * 420.0;
                    if pointer.x < bounds.left() + 24.0 && header.left() < bounds.left() {
                        ui.scroll_with_delta(vec2(speed, 0.0));
                    } else if pointer.x > bounds.right() - 24.0 && header.right() > bounds.right() {
                        ui.scroll_with_delta(vec2(-speed, 0.0));
                    }
                }
                x
            }
        };
        ui.painter().vline(
            x,
            bounds.y_range(),
            Stroke::new(2.0, theme::palette().accent),
        );
        ui.painter()
            .circle_filled(pos2(x, header.top() + 3.0), 3.0, theme::palette().accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, RawInput};

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn page_name_opens_record_and_icon_opens_picker_independently() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut page = Page::new("Reading list");
        let show_icon = std::cell::Cell::new(false);
        let mut frame = |events| {
            let mut opened = false;
            let output = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(288.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        opened = record_name(ui, &mut page, false, show_icon.get()).clicked();
                    });
                },
            );
            let cursor = output.platform_output.cursor_icon;
            output.drop_without_applying_deltas();
            (opened, cursor, egui::Popup::is_any_open(&ctx))
        };
        let title = pos2(80.0, 16.0);
        let icon = pos2(12.0, 16.0);
        // The title occupies the former icon slot in views with hidden icons.
        frame(vec![]);
        frame(vec![Event::PointerMoved(icon), button(icon, true)]);
        let (opened, _, picker) = frame(vec![button(icon, false)]);
        assert!(opened && !picker);
        show_icon.set(true);
        frame(vec![]);
        assert_eq!(
            frame(vec![Event::PointerMoved(title)]).1,
            CursorIcon::PointingHand
        );
        frame(vec![button(title, true)]);
        let (opened, _, picker) = frame(vec![button(title, false)]);
        assert!(opened && !picker);
        frame(vec![Event::PointerMoved(icon), button(icon, true)]);
        let (opened, _, picker) = frame(vec![button(icon, false)]);
        assert!(!opened && picker);
        frame(vec![Event::Text("panda".into())]);
        frame(vec![Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]);
        assert_eq!(page.icon.as_deref(), Some("🐼"));
        assert_eq!(page.title, "Reading list");
    }

    #[test]
    fn cached_offsets_follow_width_and_cell_edits_and_summary_stays_current() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut w = Workspace::default();
        let mut db = Collection::new("Notes");
        let id = db.id;
        let text = db.add_property("Description", PropertyKind::Text);
        db.properties.last_mut().unwrap().wrap_text = true;
        db.views[0].columns = vec![text];
        db.views[0]
            .calculations
            .insert(text, Calculation::CountFilled);
        let page = db.add_record(&mut w.pages, "Note");
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(text, Value::Text("Long sentence to wrap. ".repeat(18)));
        w.collections.insert(id, db);
        let mut pane = DatabaseUi::default();
        pane.invalidate_queries();
        let frame = |pane: &mut DatabaseUi, w: &mut Workspace, width| {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 780.))),
                    ..Default::default()
                },
                |ui| {
                    pane.show(ui, w, id, None, None);
                },
            )
            .drop_without_applying_deltas();
            let cache = &pane.queries.as_ref().unwrap()[0].geometry.table;
            let (key, rows) = cache.heights.as_ref().unwrap();
            let summary = cache
                .summaries
                .as_ref()
                .unwrap()
                .iter()
                .flatten()
                .next()
                .unwrap();
            (*key, rows.height(0), summary.value.clone())
        };
        let small = frame(&mut pane, &mut w, 540.);
        assert_eq!(small, frame(&mut pane, &mut w, 540.));
        let wide = frame(&mut pane, &mut w, 1220.);
        assert_ne!(small.0, wide.0);
        assert!(small.1 > wide.1);
        assert_eq!(wide.2, "1");
        let before = w.clone();
        w.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&page)
            .unwrap()
            .remove(&text);
        pane.refresh_rows(&w, &BTreeSet::from([(id, page)]), Some(&before));
        let empty = frame(&mut pane, &mut w, 1220.);
        assert_eq!(empty.1, ROW_HEIGHT);
        assert_eq!(empty.2, "0");
    }

    #[test]
    fn large_table_only_evaluates_display_formulas_in_the_viewport() {
        use crate::database::formula::Formula;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Large");
        let collection = db.id;
        let first = db.add_property("Visible", PropertyKind::Formula);
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("2", |_| unreachable!()).unwrap());
        for i in 0..20 {
            db.add_property(format!("Gap {i}"), PropertyKind::Text);
        }
        let last = db.add_property("Offscreen", PropertyKind::Formula);
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("[Visible]*3", |_| Ok(first)).unwrap());
        let rows: Vec<_> = (0..1000)
            .map(|i| db.add_record(&mut workspace.pages, i.to_string()))
            .collect();
        let view = db.views[0].clone();
        workspace.collections.insert(collection, db);
        let targets = RelationTargets::from_workspace(&workspace, collection);
        let mut computed = ComputedValues::for_view_query(
            &workspace,
            &workspace.collections[&collection],
            targets.hidden_pages(),
            &view,
            false,
        );
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(660., 330.))),
                ..Default::default()
            },
            |ui| {
                table(
                    ui,
                    &view,
                    TableData {
                        groups: None,
                        cache: &mut Cache::default(),
                        workspace: &mut workspace,
                        collection,
                        computed: &mut computed,
                        relation_targets: &targets,
                        panel: &mut None,
                    },
                    &rows,
                    252.,
                    &mut RecordSelection::default(),
                );
            },
        )
        .drop_without_applying_deltas();
        let db = &workspace.collections[&collection];
        let count = |field| {
            rows.iter()
                .filter(|&&row| computed.value(&db.records[&row], row, field).is_some())
                .count()
        };
        assert!((1..=10).contains(&count(first)));
        assert_eq!(count(last), 0);
        let mut summary = view;
        summary.calculations.insert(last, Calculation::Sum);
        let totals =
            ComputedValues::for_view_query(&workspace, db, targets.hidden_pages(), &summary, false);
        assert_eq!(
            db.calculate(last, Calculation::Sum, &rows, &totals),
            Some(6000.)
        );
    }

    #[test]
    fn summaries_follow_reordered_columns_above_new_record_and_edit_the_filtered_totals() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Projects");
        let collection = db.id;
        let status = db.properties[0].id;
        let cost = db.add_property("Cost", PropertyKind::Number);
        db.properties.last_mut().unwrap().currency = Some("€".into());
        let view = &mut db.views[0];
        view.move_column(Field::Property(cost), Some(Field::Title));
        view.set_column_width(Field::Property(cost), 146.0);
        let rows = [12., 18., 500.].map(|amount| {
            let id = db.add_record(&mut workspace.pages, "Demo");
            db.records
                .get_mut(&id)
                .unwrap()
                .insert(cost, Value::Number(amount));
            id
        });
        workspace.collections.insert(collection, db);
        let targets = RelationTargets::from_workspace(&workspace, collection);
        let mut computed = ComputedValues::default();
        let mut frame = |events| {
            let mut cells = [Rect::NOTHING; 3];
            let mut choice = None;
            let output = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(640.0);
                    let key = ui.make_persistent_id("columns");
                    table(
                        ui,
                        &workspace.collections[&collection].views[0].clone(),
                        TableData {
                            groups: None,
                            cache: &mut Cache::default(),
                            workspace: &mut workspace,
                            collection,
                            computed: &mut computed,
                            relation_targets: &targets,
                            panel: &mut None,
                        },
                        &rows[..2],
                        300.0,
                        &mut RecordSelection::default(),
                    );
                    tools::footer(ui, 2, |_| {});
                    cells = [Field::Property(cost), Field::Title, Field::Property(status)].map(
                        |field| {
                            let cell = ctx
                                .read_response(key.with(("summary", field)))
                                .unwrap()
                                .rect;
                            let edge = ctx.read_response(key.with(("resize", field))).unwrap().rect;
                            assert_eq!(cell.right(), edge.center().x);
                            assert_eq!(cell.top(), edge.bottom() + 2.0 * ROW_HEIGHT);
                            cell
                        },
                    );
                    choice = workspace.collections[&collection].views[0]
                        .calculations
                        .get(&cost)
                        .copied();
                },
            );
            let mut labels = BTreeMap::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    labels.insert(
                        text.galley.job.text.clone(),
                        text.pos + text.galley.size() * 0.5,
                    );
                }
            }
            output.drop_without_applying_deltas();
            (cells, labels, choice)
        };
        let ([number, title, select], labels, _) = frame(vec![]);
        assert_eq!(number.width(), 146.0);
        assert!(title.left() >= number.right() && title.right() <= select.left());
        assert!(!labels.values().any(|p| number.y_range().contains(p.y)));
        assert!(labels[tools::NEW_RECORD].y > number.bottom());
        let mut click = |pos| {
            frame(vec![Event::PointerMoved(pos), button(pos, true)]);
            frame(vec![button(pos, false)]);
            frame(vec![])
        };
        let (_, options, _) = click(number.center());
        let (_, result, chosen) = click(options["Sum"]);
        assert_eq!(chosen, Some(Calculation::Sum));
        assert!(result.keys().any(|text| text.contains("€30")));
        let (_, options, _) = click(number.center());
        let (_, cleared, chosen) = click(options["None"]);
        assert_eq!(chosen, None);
        assert!(!cleared.values().any(|p| number.y_range().contains(p.y)));
        let (_, options, _) = click(title.center());
        assert!(!options.contains_key("Sum"));
        let (_, names, _) = click(options["Count filled"]);
        assert!(names.iter().any(|(text, pos)| title.contains(*pos)
            && text.starts_with("Filled")
            && text.contains('2')));
        assert!(
            !names
                .iter()
                .any(|(text, pos)| title.contains(*pos) && text.contains("Count filled"))
        );
        let (_, options, _) = click(select.center());
        assert!(options.contains_key("Count filled") && options.contains_key("Count empty"));
        assert!(!options.contains_key("Sum"));
    }

    #[test]
    fn table_headers_resize_once_reorder_and_open_the_correct_editor() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Projects");
        let collection = db.id;
        let status = Field::Property(db.properties[0].id);
        let page = db.add_record(&mut workspace.pages, "Demo");
        workspace.collections.insert(collection, db);
        let targets = RelationTargets::from_workspace(&workspace, collection);
        let mut computed = ComputedValues::default();
        let mut panel = None;
        let mut frame = |events| {
            let mut geometry = None;
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(580.0);
                    let key = ui.make_persistent_id("columns");
                    table(
                        ui,
                        &workspace.collections[&collection].views[0].clone(),
                        TableData {
                            groups: None,
                            cache: &mut Cache::default(),
                            workspace: &mut workspace,
                            collection,
                            computed: &mut computed,
                            relation_targets: &targets,
                            panel: &mut panel,
                        },
                        &[page],
                        200.0,
                        &mut RecordSelection {
                            current: None,
                            ..Default::default()
                        },
                    );
                    geometry = Some((
                        ctx.read_response(key.with(("resize", Field::Title)))
                            .unwrap()
                            .rect
                            .center(),
                        ctx.read_response(key.with(status)).unwrap().rect.center(),
                        workspace.collections[&collection].views[0].clone(),
                        panel.map(|p| p.active),
                    ));
                },
            )
            .drop_without_applying_deltas();
            geometry.unwrap()
        };
        let (edge, _, before, _) = frame(vec![]);
        let end = edge + vec2(48.0, 0.0);
        frame(vec![Event::PointerMoved(edge), button(edge, true)]);
        let (preview, _, during, _) = frame(vec![Event::PointerMoved(end)]);
        assert_eq!(preview, end);
        assert_eq!(before, during);
        let (_, start, resized, panel) = frame(vec![button(end, false)]);
        assert_eq!(resized.column_width(Field::Title), Some(334.0));
        assert_eq!(resized.column_width(status), None);
        assert_eq!(panel, None);
        let drop = pos2(30.0, start.y);
        frame(vec![Event::PointerMoved(start), button(start, true)]);
        frame(vec![Event::PointerMoved(drop)]);
        let (_, _, moved, panel) = frame(vec![button(drop, false)]);
        assert_eq!(moved.table_fields(), [status, Field::Title]);
        assert_eq!(moved.column_width(Field::Title), Some(334.0));
        assert_eq!(panel, None);
        let (_, click, _, _) = frame(vec![]);
        frame(vec![Event::PointerMoved(click), button(click, true)]);
        assert_eq!(
            frame(vec![button(click, false)]).3,
            Some(SettingsPanel::Column(status))
        );
    }
}
