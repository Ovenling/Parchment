use std::collections::BTreeMap;

use chrono::{Datelike, Local, Months, NaiveDate};
use eframe::egui::{self, Align, Button, Label, RichText, ScrollArea, Stroke, Ui};

use crate::{
    database::{
        CalendarPeriod, Choice, ChoiceColor, Collection, Property, PropertyKind, Schedule, Value,
        View,
    },
    menu,
    model::{Id, Page, SharedMap},
    theme::{self, Icon},
};

use super::{ComputedValues, RecordSelection, ViewRows, tools, visible_properties};

struct Summary {
    values: String,
    full: String,
}

// Keep display order and formatting identical for list and calendar. Grid
// cells can show the shorter values while the tooltip names each property.
fn summary(
    db: &Collection,
    properties: &[&Property],
    id: Id,
    pages: &SharedMap<Page>,
    computed: &ComputedValues,
) -> Summary {
    let mut values = String::new();
    let mut full = String::new();
    for property in properties {
        let text = if let Some(error) = computed.error(id, property.id) {
            format!("Error ({error})")
        } else if let Some(value) = computed.value(&db.records[&id], id, property.id) {
            super::display_value(property, value, pages)
        } else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        if !values.is_empty() {
            values.push_str(" · ");
            full.push_str("  ·  ");
        }
        values.push_str(&text);
        full.push_str(&property.name);
        full.push_str(": ");
        full.push_str(&text);
    }
    Summary { values, full }
}

pub(super) fn list(
    ui: &mut Ui,
    view: &View,
    rows: super::WindowedRows<'_>,
    height: f32,
    record: &mut RecordSelection,
    geometry: &mut super::Geometry,
) {
    let row_height = if theme::touch(ui.ctx()) {
        super::TOUCH_TARGET
    } else {
        31.0
    };
    let db = &rows.workspace.collections[&rows.collection];
    let pages = &rows.workspace.pages;
    let header_top = ui.next_widget_position().y;
    if rows.ids.is_empty() {
        ui.weak("No records match this view.");
    } else if height >= row_height * 2.0 {
        ui.add(
            Label::new(
                RichText::new(tools::count_label(rows.ids.len()))
                    .size(13.0)
                    .color(theme::palette().muted),
            )
            .truncate(),
        );
    }
    let header_height = ui.next_widget_position().y - header_top;
    let mut add = false;
    let properties = visible_properties(db, view);
    let (groups, _) = geometry.grouped(ui, db, view, rows.ids);
    let mut create_in = None;
    let line_count = groups.map_or(rows.ids.len() + 1, |g| {
        g.lines.len() + usize::from(!g.sectioned())
    });
    ScrollArea::vertical()
        .scroll_source(super::scroll_source(ui))
        .id_salt("list")
        .max_height((height - header_height).max(row_height))
        .auto_shrink([false, true])
        .show_rows(ui, row_height, line_count, |ui, visible| {
            let ids = visible.clone().filter_map(|index| match groups {
                Some(g) => g.lines.get(index)?.map(|row| g.ids[row]),
                None => rows.ids.get(index).copied(),
            });
            rows.computed
                .populate(rows.workspace, db, rows.hidden, ids, |p| {
                    properties.iter().any(|field| field.id == p.id)
                        || view
                            .formatting
                            .iter()
                            .any(|rule| rule.condition.field == super::Field::Property(p.id))
                });
            for index in visible {
                let item = if let Some(g) = groups {
                    if index == g.lines.len() {
                        None
                    } else {
                        let Some(i) = g.lines[index] else {
                            if let Some(choice) =
                                g.header(ui, index, ui.available_width(), row_height)
                            {
                                create_in = Some(choice);
                            }
                            continue;
                        };
                        g.ids.get(i)
                    }
                } else {
                    rows.ids.get(index)
                };
                // The creation row scrolls with the list, including when filters hide all records.
                let Some(id) = item else {
                    let label = tools::NEW_RECORD;
                    let button = Button::new((
                        theme::icon(ui, Icon::Plus, 15.0).tint(theme::palette().accent),
                        RichText::new(label)
                            .size(14.5)
                            .color(theme::palette().accent),
                        egui::Atom::grow(),
                    ))
                    .frame_when_inactive(false)
                    .truncate();
                    add = ui
                        .add_sized([ui.available_width(), row_height], button)
                        .accessible_name(label)
                        .clicked();
                    continue;
                };
                let (bounds, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), row_height),
                    egui::Sense::hover(),
                );
                if let Some(tint) = super::formatting::color(
                    view,
                    &db.properties,
                    &pages[id],
                    &db.records[id],
                    rows.computed,
                    None,
                ) {
                    ui.painter().rect_filled(bounds, 6, tint);
                }
                let mut line = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(*id)
                        .max_rect(bounds)
                        .layout(egui::Layout::left_to_right(Align::Center)),
                );
                line.spacing_mut().item_spacing.x = 1.;
                if let Some(g) = groups {
                    g.prefix(&mut line, *id);
                }
                open_record(
                    &mut line,
                    &pages[id],
                    record,
                    row_height,
                    RecordLayout::List,
                    RecordDetails {
                        choice: None,
                        show_icon: !view.hide_page_icons,
                        summary: Some(summary(db, &properties, *id, pages, rows.computed)),
                    },
                );
            }
        });
    let db = rows
        .workspace
        .collections
        .get_mut(&rows.collection)
        .unwrap();
    let pages = &mut rows.workspace.pages;
    if add {
        record.open = Some(db.add_record_in_view(pages, view));
    } else if let (Some(groups), Some(choice)) = (groups, create_in) {
        record.open = Some(groups.create(db, pages, view, choice));
    }
}

// A calendar can show the same record on several dates. Keep the originating
// day in the drag to preserve the grabbed offset within a range or series.
#[derive(Clone, Copy)]
struct CalendarDrag {
    collection: Id,
    property: Id,
    record: Id,
    origin: Option<NaiveDate>,
}

#[derive(Default)]
struct Actions {
    add: Option<NaiveDate>,
    move_to: Option<(Id, Value)>,
    open_day: Option<NaiveDate>,
}

struct CalendarRecords<'a> {
    pages: &'a SharedMap<Page>,
    db: &'a Collection,
    color_by: Option<&'a Property>,
    show_icons: bool,
    properties: Vec<&'a Property>,
    computed: &'a ComputedValues,
    date: &'a Property,
    view: &'a View,
}

const ARCHIVED: &str = "Choose an active date property to schedule records.";

impl CalendarRecords<'_> {
    fn row_height(&self) -> f32 {
        if self.properties.is_empty() {
            28.0
        } else {
            42.0
        }
    }

    fn choice(&self, id: Id) -> Option<&Choice> {
        let property = self.color_by?;
        super::selected_choice(property, self.db.records.get(&id)?.get(&property.id))
    }

    fn issue(&self, date: NaiveDate) -> Option<&'static str> {
        if self.date.archived {
            Some(ARCHIVED)
        } else if !self.view.accepts_calendar_date(date) {
            Some("This date is excluded by the view's filters.")
        } else {
            None
        }
    }

    fn schedule(&self, id: Id) -> Option<Schedule> {
        self.db.records.get(&id)?.get(&self.date.id)?.schedule()
    }

    fn show(
        &self,
        ui: &mut Ui,
        id: Id,
        record: &mut RecordSelection,
        height: f32,
        layout: RecordLayout,
        day: Option<NaiveDate>,
    ) -> bool {
        let title = self.schedule(id).and_then(|s| {
            let day = day?;
            let start = s.latest(day)?;
            let time = if start == day {
                let time = s.time?.format("%H:%M");
                if !matches!(layout, RecordLayout::Grid)
                    && s.end == Some(s.start)
                    && let Some(end) = s.end_time
                {
                    format!("{time}–{}", end.format("%H:%M"))
                } else {
                    time.to_string()
                }
            } else {
                if matches!(layout, RecordLayout::Grid) {
                    "→"
                } else {
                    "Continues"
                }
                .to_owned()
            };
            Some(format!("{time}  {}", self.pages[&id].display_title()))
        });
        let response = record_button(
            ui,
            &self.pages[&id],
            record.current == Some(id),
            height,
            layout,
            RecordDetails {
                choice: self.choice(id),
                show_icon: self.show_icons,
                summary: Some(summary(
                    self.db,
                    &self.properties,
                    id,
                    self.pages,
                    self.computed,
                )),
            },
            title
                .as_deref()
                .unwrap_or_else(|| self.pages[&id].display_title()),
        );
        if !self.date.archived && response.drag_started_by(egui::PointerButton::Primary) {
            response.dnd_set_drag_payload(CalendarDrag {
                collection: self.db.id,
                property: self.date.id,
                record: id,
                origin: day,
            });
        }
        record.activate(&response, id)
    }

    fn rescheduled(&self, drag: &CalendarDrag, day: NaiveDate) -> Option<Value> {
        if self.date.archived || !self.db.records.contains_key(&drag.record) {
            return None;
        }
        let value = match (
            self.db.records[&drag.record].get(&self.date.id),
            drag.origin,
        ) {
            (None, None) => Value::Date(day),
            (Some(value), Some(from)) if from != day => {
                let start = value.date()?.checked_add_signed(day - from)?;
                value.moved_to(start)?
            }
            _ => return None,
        };
        self.view.accepts_calendar_value(&value).then_some(value)
    }

    fn drop_target(&self, ui: &Ui, rect: egui::Rect, day: NaiveDate, actions: &mut Actions) {
        if !ui.is_enabled() || !ui.rect_contains_pointer(rect) {
            return;
        }
        let Some(drag) = egui::DragAndDrop::payload::<CalendarDrag>(ui.ctx())
            .filter(|d| d.collection == self.db.id && d.property == self.date.id)
        else {
            return;
        };
        if drag.origin == Some(day) {
            return;
        }
        let Some(value) = self.rescheduled(&drag, day) else {
            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
            return;
        };
        ui.painter().rect(
            rect,
            5,
            theme::palette().accent.linear_multiply(0.12),
            Stroke::new(1.5, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
        if ui.input(|i| i.pointer.primary_released()) {
            egui::DragAndDrop::take_payload::<CalendarDrag>(ui.ctx());
            actions.move_to = Some((drag.record, value));
        }
    }
}

fn week_days(day: NaiveDate) -> impl Iterator<Item = NaiveDate> {
    let offset = day.weekday().num_days_from_monday() as i64;
    (0..7).filter_map(move |i| day.checked_add_signed(chrono::TimeDelta::days(i - offset)))
}

fn period_days(day: NaiveDate, period: CalendarPeriod) -> Vec<NaiveDate> {
    match period {
        CalendarPeriod::Month => (1..=31).filter_map(|d| day.with_day(d)).collect(),
        CalendarPeriod::Week => week_days(day).collect(),
        CalendarPeriod::Day => vec![day],
    }
}

fn period_name(day: NaiveDate, period: CalendarPeriod, short: bool) -> String {
    match period {
        CalendarPeriod::Month => day
            .format(if short { "%b %Y" } else { "%B %Y" })
            .to_string(),
        CalendarPeriod::Day => day
            .format(if short { "%b %-d" } else { "%a, %b %-d, %Y" })
            .to_string(),
        CalendarPeriod::Week => {
            let days = period_days(day, period);
            let last = *days.last().unwrap();
            if short {
                format!("Week {}", day.iso_week().week())
            } else {
                let end = if days[0].month() == last.month() {
                    "%-d, %Y"
                } else {
                    "%b %-d, %Y"
                };
                format!("{} – {}", days[0].format("%b %-d"), last.format(end))
            }
        }
    }
}

fn step_period(day: NaiveDate, period: CalendarPeriod, forward: bool) -> Option<NaiveDate> {
    match period {
        CalendarPeriod::Month if forward => day.checked_add_months(Months::new(1)),
        CalendarPeriod::Month => day.checked_sub_months(Months::new(1)),
        _ => {
            let count = if period == CalendarPeriod::Week { 7 } else { 1 };
            day.checked_add_signed(chrono::TimeDelta::days(if forward {
                count
            } else {
                -count
            }))
        }
    }
}

struct CalendarDays {
    days: Vec<NaiveDate>,
    scheduled: BTreeMap<NaiveDate, Vec<Id>>,
    unscheduled: Vec<Id>,
}

impl CalendarDays {
    fn new(
        records: &CalendarRecords<'_>,
        rows: &[Id],
        focus: NaiveDate,
        period: CalendarPeriod,
    ) -> Self {
        let days = period_days(focus, period);
        let mut scheduled = BTreeMap::<NaiveDate, Vec<Id>>::new();
        let mut unscheduled = Vec::new();
        for &id in rows {
            let Some(schedule) = records.schedule(id) else {
                unscheduled.push(id);
                continue;
            };
            if schedule.repeat == crate::database::Frequency::Once && schedule.end.is_none() {
                if days.contains(&schedule.start) {
                    scheduled.entry(schedule.start).or_default().push(id);
                }
                continue;
            }
            for &day in &days {
                if schedule.on(day) {
                    scheduled.entry(day).or_default().push(id);
                }
            }
        }
        for (&day, ids) in &mut scheduled {
            // Stable sort preserves the saved sort within each time slot.
            ids.sort_by_cached_key(|id| {
                records
                    .schedule(*id)
                    .filter(|s| s.latest(day) == Some(day))
                    .and_then(|s| s.time)
            });
        }
        Self {
            days,
            scheduled,
            unscheduled,
        }
    }
}

pub(super) fn calendar(
    ui: &mut Ui,
    view: &View,
    db: &mut Collection,
    pages: &mut SharedMap<Page>,
    rows: ViewRows<'_>,
    height: f32,
    record: &mut RecordSelection,
) {
    let Some(property) = view
        .calendar_by
        .and_then(|id| db.property(id))
        .filter(|p| p.kind == PropertyKind::Date)
    else {
        ui.weak("Choose a date property in View settings.");
        return;
    };
    let property_id = property.id;
    let today = Local::now().date_naive();
    let key = ui.make_persistent_id(("calendar-day", view.id));
    let mut focus = ui.data(|d| d.get_temp::<NaiveDate>(key)).unwrap_or(today);
    let mut period = view.period;
    let mut actions = Actions::default();
    let start = ui.next_widget_position().y;
    let short = ui.available_width() < 450.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (forward, icon, label) in [
            (false, Icon::ChevronLeft, "Previous"),
            (true, Icon::ChevronRight, "Next"),
        ] {
            let to = step_period(focus, period, forward);
            if month_arrow(ui, icon, label, to.is_some()).clicked()
                && let Some(day) = to
            {
                focus = day;
            }
        }
        if ui.button("Today").clicked() {
            focus = today;
        }
        let label = period_name(focus, period, short);
        // Reserve a consistent caption slot and wrap the period picker as
        // one unit. Changing dates never moves a button under the pointer.
        ui.add_sized(
            [if short { 84.0 } else { 160.0 }, 28.0],
            Label::new(RichText::new(&label).font(theme::bold(14.0)))
                .halign(Align::Min)
                .truncate(),
        )
        .on_hover_text(label);
        ui.allocate_ui_with_layout(
            egui::vec2(158.0, 28.0),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                for (mode, name) in [
                    (CalendarPeriod::Month, "Month"),
                    (CalendarPeriod::Week, "Week"),
                    (CalendarPeriod::Day, "Day"),
                ] {
                    let color = if mode == period {
                        theme::palette().accent
                    } else {
                        theme::palette().muted
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(name).size(13.5).color(color))
                                .selected(mode == period)
                                .frame_when_inactive(false),
                        )
                        .clicked()
                    {
                        period = mode;
                    }
                }
            },
        );
    });
    let records = CalendarRecords {
        pages,
        db,
        view,
        date: property,
        color_by: view.group_by.and_then(|id| db.property(id)),
        show_icons: !view.hide_page_icons,
        properties: visible_properties(db, view),
        computed: rows.computed,
    };
    if property.archived {
        ui.weak(ARCHIVED);
    }
    if period == CalendarPeriod::Day {
        day_strip(ui, &mut focus, &records, &mut actions);
    }
    let days = CalendarDays::new(&records, rows.ids, focus, period);
    let body_height = (height - (ui.next_widget_position().y - start)).max(68.0);
    if ui.available_width() < 570.0 || body_height < 120.0 || period == CalendarPeriod::Day {
        agenda(ui, &days, &records, body_height, record, &mut actions);
    } else {
        ScrollArea::vertical()
            .id_salt(("calendar", days.days[0], period == CalendarPeriod::Week))
            .max_height(body_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                period_grid(ui, today, &days, &records, record, &mut actions);
                if !days.unscheduled.is_empty() {
                    egui::CollapsingHeader::new(format!(
                        "Unscheduled ({})",
                        days.unscheduled.len()
                    ))
                    .id_salt("unscheduled-records")
                    .show(ui, |ui| {
                        ScrollArea::vertical()
                            .id_salt("unscheduled")
                            .max_height(184.0)
                            .show_rows(
                                ui,
                                records.row_height(),
                                days.unscheduled.len(),
                                |ui, visible| {
                                    for &id in &days.unscheduled[visible] {
                                        records.show(
                                            ui,
                                            id,
                                            record,
                                            records.row_height(),
                                            RecordLayout::Row,
                                            None,
                                        );
                                    }
                                },
                            );
                    });
                }
                auto_scroll(ui);
            });
    }

    if let Some(drag) = egui::DragAndDrop::payload::<CalendarDrag>(ui.ctx())
        && drag.collection == db.id
        && drag.property == property_id
        && let Some(pos) = ui.ctx().pointer_interact_pos()
    {
        let text = if records
            .schedule(drag.record)
            .is_some_and(|s| s.repeat != crate::database::Frequency::Once)
        {
            "Move entire series"
        } else {
            "Move record"
        };
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Tooltip, key));
        let label = painter.layout_no_wrap(
            text.to_owned(),
            theme::bold(13.0),
            theme::palette().on_primary,
        );
        let corner = pos + egui::vec2(14.0, 14.0);
        painter.rect_filled(
            egui::Rect::from_min_size(corner, label.size()).expand(6.0),
            5,
            theme::palette().primary,
        );
        painter.galley(corner, label, theme::palette().on_primary);
    }
    if let Some(day) = actions.open_day {
        focus = day;
        period = CalendarPeriod::Day;
    }
    if period != view.period
        && let Some(saved) = db.views.iter_mut().find(|v| v.id == view.id)
    {
        saved.period = period;
    }
    ui.data_mut(|d| d.insert_temp(key, focus));
    if let Some((id, value)) = actions.move_to
        && let Some(cells) = db.records.get_mut(&id)
    {
        cells.insert(property_id, value);
        ui.ctx().request_repaint();
    }
    if let Some(day) = actions.add {
        let page = db.add_record_in_view(pages, view);
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(property_id, Value::Date(day));
        record.open = Some(page);
    }
}

fn auto_scroll(ui: &Ui) {
    if egui::DragAndDrop::has_payload_of_type::<CalendarDrag>(ui.ctx())
        && let Some(pos) = ui
            .ctx()
            .pointer_interact_pos()
            .filter(|&p| ui.clip_rect().contains(p))
    {
        let clip = ui.clip_rect();
        let dir = if pos.y < clip.top() + 22.0 {
            1.0
        } else if pos.y > clip.bottom() - 22.0 {
            -1.0
        } else {
            return;
        };
        ui.scroll_with_delta(egui::vec2(
            0.0,
            dir * 350.0 * ui.input(|i| i.stable_dt.min(0.05)),
        ));
        ui.ctx().request_repaint();
    }
}

fn day_strip(
    ui: &mut Ui,
    focus: &mut NaiveDate,
    records: &CalendarRecords<'_>,
    actions: &mut Actions,
) {
    let dates: Vec<_> = week_days(*focus).collect();
    let gap = 3.0;
    let width = ((ui.available_width() + gap) / dates.len() as f32 - gap).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.spacing_mut().button_padding.x = 2.0;
        for date in dates {
            let format = if width < 58.0 { "%-d" } else { "%a %-d" };
            let response = ui
                .add_sized(
                    [width, 28.0],
                    Button::new(RichText::new(date.format(format).to_string()).size(13.0))
                        .selected(*focus == date)
                        .truncate(),
                )
                .on_hover_text(date.format("%A, %B %-d").to_string());
            if response.clicked() {
                *focus = date;
            }
            records.drop_target(ui, response.rect, date, actions);
        }
    });
}

fn month_arrow(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        Button::image(theme::icon(ui, icon, 15.0))
            .min_size(egui::vec2(28.0, 28.0))
            .frame_when_inactive(false),
    )
    .accessible_name(label)
    .on_hover_text(label)
}

fn period_grid(
    ui: &mut Ui,
    today: NaiveDate,
    dates: &CalendarDays,
    records: &CalendarRecords<'_>,
    record: &mut RecordSelection,
    actions: &mut Actions,
) {
    const GAP: f32 = 4.0;
    let week_view = dates.days.len() <= 7;
    let count = dates
        .scheduled
        .values()
        .map(Vec::len)
        .max()
        .unwrap_or_default();
    let has_properties = !records.properties.is_empty();
    let capacity = if week_view {
        count.clamp(4, 12)
    } else if has_properties {
        2
    } else {
        3
    };
    let day_height = 30.0 + (if has_properties { 37.0 } else { 21.0 }) * capacity as f32;
    let width = ((ui.available_width() - 6.0 * GAP) / 7.0).floor();
    let offset = dates.days[0].weekday().num_days_from_monday() as usize;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for label in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
            ui.add_sized(
                [width, 19.0],
                Label::new(
                    RichText::new(label)
                        .size(13.0)
                        .color(theme::palette().muted),
                ),
            );
        }
    });
    for week in 0..(offset + dates.days.len()).div_ceil(7) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for day in 0..7 {
                let date = (week * 7 + day)
                    .checked_sub(offset)
                    .and_then(|index| dates.days.get(index).copied());
                ui.allocate_ui_with_layout(
                    egui::vec2(width, day_height),
                    egui::Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.set_min_height(day_height);
                        if let Some(date) = date {
                            let border = if date == today {
                                theme::palette().accent
                            } else {
                                theme::palette().line
                            };
                            let cell = egui::Frame::new()
                                .fill(theme::palette().surface)
                                .stroke(Stroke::new(1.0, border))
                                .corner_radius(5)
                                .inner_margin(egui::Margin::symmetric(3, 2));
                            let margin = cell.total_margin().sum();
                            let response = cell
                                .show(ui, |ui| {
                                    ui.set_width(width - margin.x);
                                    ui.set_min_height(day_height - margin.y);
                                    ui.push_id(date, |ui| {
                                        let entries = dates
                                            .scheduled
                                            .get(&date)
                                            .map_or(&[][..], Vec::as_slice);
                                        day_contents(
                                            ui, date, entries, records, record, capacity, actions,
                                        );
                                    });
                                })
                                .response;
                            records.drop_target(ui, response.rect, date, actions);
                        }
                    },
                );
            }
        });
    }
}

fn day_heading(
    ui: &mut Ui,
    date: NaiveDate,
    grid: bool,
    height: f32,
    records: &CalendarRecords<'_>,
    actions: &mut Actions,
) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_height(height);
            let format = if grid { "%-d" } else { "%A, %B %-d" };
            let color = if date == Local::now().date_naive() {
                theme::palette().accent
            } else {
                theme::palette().nav_text
            };
            let label = RichText::new(date.format(format).to_string())
                .font(theme::bold(13.0))
                .color(color);
            let heading = Button::new(label).frame_when_inactive(false).truncate();
            if ui
                .add_sized([(ui.available_width() - 33.0).max(20.0), height], heading)
                .on_hover_text("Open day")
                .clicked()
            {
                actions.open_day = Some(date);
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let button =
                    Button::image(theme::icon(ui, Icon::Plus, 13.0).tint(theme::palette().muted))
                        .small()
                        .min_size(egui::vec2(24.0, 21.0))
                        .frame_when_inactive(false);
                let issue = records.issue(date);
                let label = format!("Add record on {}", date.format("%A, %B %-d, %Y"));
                let response = ui
                    .add_enabled(issue.is_none(), button)
                    .accessible_name(&label);
                if let Some(issue) = issue {
                    response.on_disabled_hover_text(issue);
                } else if response.on_hover_text(label).clicked() {
                    actions.add = Some(date);
                }
            });
        },
    );
}

fn day_contents(
    ui: &mut Ui,
    date: NaiveDate,
    entries: &[Id],
    records: &CalendarRecords<'_>,
    record: &mut RecordSelection,
    capacity: usize,
    actions: &mut Actions,
) {
    ui.spacing_mut().item_spacing.y = 1.0;
    ui.spacing_mut().item_spacing.x = 2.0;
    ui.spacing_mut().interact_size.y = 20.0;
    ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
    day_heading(ui, date, true, 22.0, records, actions);
    let row_height = if records.properties.is_empty() {
        20.0
    } else {
        36.0
    };
    let visible = if entries.len() > capacity {
        capacity - 1
    } else {
        entries.len()
    };
    for &id in &entries[..visible] {
        records.show(ui, id, record, row_height, RecordLayout::Grid, Some(date));
    }
    if entries.len() > visible {
        let more = &entries[visible..];
        let button = Button::new(RichText::new(format!("+{} more", more.len())).small())
            .small()
            .truncate();
        menu::trigger(button)
            .ui(ui, |ui| {
                menu::prepare(ui);
                ui.set_width(238.0);
                let row_height = records.row_height().max(ui.spacing().interact_size.y);
                ScrollArea::vertical().max_height(226.0).show_rows(
                    ui,
                    row_height,
                    more.len(),
                    |ui, visible| {
                        for &id in &more[visible] {
                            if records.show(
                                ui,
                                id,
                                record,
                                row_height,
                                RecordLayout::Row,
                                Some(date),
                            ) {
                                ui.close();
                            }
                        }
                    },
                );
            })
            .0
            .accessible_name(format!(
                "{} more records on {}",
                more.len(),
                date.format("%B %-d")
            ));
    }
}

enum AgendaRow {
    Date(NaiveDate),
    Unscheduled,
    Record(Option<NaiveDate>, Id),
}

fn agenda(
    ui: &mut Ui,
    days: &CalendarDays,
    records: &CalendarRecords<'_>,
    height: f32,
    record: &mut RecordSelection,
    actions: &mut Actions,
) {
    let row_height = if theme::touch(ui.ctx()) {
        records.row_height().max(super::TOUCH_TARGET)
    } else {
        records.row_height()
    };
    let mut rows = Vec::new();
    for &date in &days.days {
        rows.push(AgendaRow::Date(date));
        if let Some(entries) = days.scheduled.get(&date) {
            rows.extend(entries.iter().map(|&id| AgendaRow::Record(Some(date), id)));
        }
    }
    if !days.unscheduled.is_empty() {
        rows.push(AgendaRow::Unscheduled);
        rows.extend(
            days.unscheduled
                .iter()
                .map(|&id| AgendaRow::Record(None, id)),
        );
    }
    ScrollArea::vertical()
        .scroll_source(super::scroll_source(ui))
        .id_salt(("calendar-agenda", days.days[0], days.days.len()))
        .max_height(height.max(row_height))
        .auto_shrink([false, true])
        .show_rows(ui, row_height, rows.len(), |ui, visible| {
            for i in visible {
                let rect = egui::Rect::from_min_size(
                    ui.next_widget_position(),
                    egui::vec2(ui.available_width(), row_height),
                );
                let day = ui
                    .push_id(i, |ui| match rows[i] {
                        AgendaRow::Date(date) => {
                            day_heading(ui, date, false, row_height, records, actions);
                            Some(date)
                        }
                        AgendaRow::Unscheduled => {
                            ui.add_sized(
                                [ui.available_width(), row_height],
                                Label::new(
                                    RichText::new(format!(
                                        "Unscheduled ({})",
                                        days.unscheduled.len()
                                    ))
                                    .font(theme::bold(13.5))
                                    .color(theme::palette().muted),
                                )
                                .truncate(),
                            );
                            None
                        }
                        AgendaRow::Record(day, id) => {
                            records.show(ui, id, record, row_height, RecordLayout::Row, day);
                            day
                        }
                    })
                    .inner;
                if let Some(day) = day {
                    records.drop_target(ui, rect, day, actions);
                }
            }
            auto_scroll(ui);
        });
}

#[derive(Clone, Copy)]
enum RecordLayout {
    List,
    Row,
    Grid,
}

struct RecordDetails<'a> {
    choice: Option<&'a Choice>,
    show_icon: bool,
    summary: Option<Summary>,
}

fn open_record(
    ui: &mut Ui,
    page: &Page,
    record: &mut RecordSelection,
    height: f32,
    layout: RecordLayout,
    details: RecordDetails<'_>,
) -> bool {
    let response = record_button(
        ui,
        page,
        record.current == Some(page.id),
        height,
        layout,
        details,
        page.display_title(),
    );
    record.activate(&response, page.id)
}

fn record_button(
    ui: &mut Ui,
    page: &Page,
    selected: bool,
    height: f32,
    layout: RecordLayout,
    details: RecordDetails<'_>,
    title: &str,
) -> egui::Response {
    let grid = matches!(layout, RecordLayout::Grid);
    let inline = matches!(layout, RecordLayout::List);
    let summary = details.summary.filter(|s| !s.full.is_empty());
    let description = if let Some(summary) = &summary {
        format!("{title}\n{}", summary.full)
    } else if let Some(choice) = details.choice {
        format!("{title} · {}", choice.name)
    } else {
        title.to_owned()
    };
    let color = details
        .choice
        .filter(|c| c.effective_color() != ChoiceColor::Neutral)
        .map(|c| super::choice_colors(Some(c)));
    ui.push_id(page.id, |ui| {
        // Reserve one hit target for both text lines. The same rectangle is
        // used for hover, keyboard focus, selection and the status stripe.
        let button =
            Button::new(())
                .selected(selected)
                .sense(if inline || !super::can_arrange(ui) {
                    egui::Sense::click()
                } else {
                    egui::Sense::click_and_drag()
                });
        let button = if let Some((_, tint)) = color {
            let button = button.fill(tint);
            if selected {
                button.stroke(Stroke::new(1.0, theme::palette().accent))
            } else {
                button
            }
        } else if selected {
            button.fill(theme::palette().tint)
        } else if grid {
            button.fill(theme::palette().control)
        } else {
            button.frame_when_inactive(false)
        };
        let response = ui
            .add_sized([ui.available_width().max(15.0), height], button)
            .accessible_name(format!("Open {description}"))
            .on_hover_text(description)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let rect = response
            .rect
            .shrink2(egui::vec2(if grid { 4.0 } else { 7.0 }, 4.0));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let gap = if grid { 3.0 } else { 6.0 };
        let mut x = rect.left();
        if let Some((dot, _)) = color {
            let stripe = egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height()));
            ui.painter().rect_filled(stripe, 1.5, dot);
            x += 3.0 + gap;
        }
        let center = rect.center().y;
        let title_y = if summary.is_some() && !inline {
            center - 7.5
        } else {
            center
        };
        if details.show_icon {
            let size = if grid { 13.0 } else { 15.0 };
            let icon = crate::page_icons::image(
                ui,
                page.icon.as_deref(),
                Icon::FileText,
                size,
                theme::palette().muted,
            );
            icon.paint_at(
                ui,
                egui::Rect::from_center_size(
                    egui::pos2(x + size * 0.5, title_y),
                    egui::Vec2::splat(size),
                ),
            );
            x += size + gap;
        }
        let line = |text: &str, size, color, x, y, width: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.replace(['\n', '\r'], " "),
                egui::FontId::proportional(size),
                color,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let pos = egui::pos2(x, y - galley.size().y * 0.5);
            let right = x + galley.size().x;
            ui.painter().galley(pos, galley, color);
            right
        };
        let width = rect.right() - x;
        let title_width = if inline && summary.is_some() {
            width * 0.55
        } else {
            width
        };
        let right = line(
            title,
            if grid { 12.5 } else { 14.5 },
            theme::palette().ink,
            x,
            title_y,
            title_width,
        );
        if let Some(summary) = summary {
            let x = if inline { right + 14.0 } else { x };
            line(
                if grid { &summary.values } else { &summary.full },
                if grid {
                    11.5
                } else if inline {
                    13.5
                } else {
                    12.5
                },
                theme::palette().muted,
                x,
                if inline { center } else { center + 8.0 },
                rect.right() - x,
            );
        }
        response
    })
    .inner
}

#[test]
fn week_expands_date_ranges_and_repeats_then_orders_by_local_time() {
    let mut db = Collection::new("Meetings");
    let mut pages = SharedMap::default();
    let field = db.add_property("When", PropertyKind::Date);
    let [late, early, recurring, missing] =
        ["Late", "Early", "Series", "Inbox"].map(|name| db.add_record(&mut pages, name));
    let monday = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
    let tuesday = monday.succ_opt().unwrap();
    for (id, source) in [
        (late, "2026-06-01 14:00"),
        (early, "2026-06-01 08:15"),
        (
            recurring,
            "2026-05-31 19:00 → 2026-06-01 01:00 · Weekly · until 2026-06-30",
        ),
    ] {
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(field, Schedule::parse(source).unwrap());
    }
    let view = &db.views[0];
    let records = CalendarRecords {
        db: &db,
        pages: &pages,
        view,
        date: db.property(field).unwrap(),
        show_icons: true,
        color_by: None,
        properties: vec![],
        computed: &ComputedValues::default(),
    };
    let week = CalendarDays::new(
        &records,
        &[late, early, recurring, missing],
        tuesday,
        CalendarPeriod::Week,
    );
    assert_eq!(week.days[0], monday);
    assert_eq!(week.scheduled[&monday], [recurring, early, late]);
    assert_eq!(week.scheduled[&week.days[6]], [recurring]);
    assert_eq!(week.unscheduled, [missing]);
    let drag = CalendarDrag {
        collection: db.id,
        property: field,
        record: recurring,
        origin: Some(monday),
    };
    let moved = records.rescheduled(&drag, tuesday);
    assert_eq!(
        moved,
        Schedule::parse("2026-06-01 19:00 → 2026-06-02 01:00 · Weekly · until 2026-07-01")
    );
    let mut blocked = view.clone();
    blocked.filters.push(crate::database::Filter {
        field: crate::database::Field::Property(field),
        op: crate::database::Operator::Is,
        value: Some(Value::Date(tuesday)),
    });
    let filtered = CalendarRecords {
        view: &blocked,
        ..records
    };
    assert_eq!(filtered.rescheduled(&drag, tuesday), None);
}

#[test]
fn calendar_drags_preserve_click_target_and_move_only_on_release() {
    use egui::{Event, PointerButton, RawInput};
    for (period, width, target) in [
        (CalendarPeriod::Month, 970.0, "2"),
        (CalendarPeriod::Week, 970.0, "2"),
        (CalendarPeriod::Day, 970.0, "Tue 2"),
        (CalendarPeriod::Week, 280.0, "Tuesday, June 2"),
    ] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut db = Collection::new("Meetings");
        let mut pages = SharedMap::default();
        let field = db.add_property("When", PropertyKind::Date);
        let row = db.add_record(&mut pages, "Shift");
        db.views[0].period = period;
        db.views[0].layout = crate::database::Layout::Calendar;
        let monday = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(field, Value::Date(monday));
        let mut frame = |events| {
            let mut record = RecordSelection::default();
            let output = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    let view = db.views[0].clone();
                    let key = ui.make_persistent_id(("calendar-day", view.id));
                    ui.data_mut(|d| d.insert_temp(key, monday));
                    calendar(
                        ui,
                        &view,
                        &mut db,
                        &mut pages,
                        ViewRows {
                            ids: &[row],
                            computed: &ComputedValues::default(),
                        },
                        690.0,
                        &mut record,
                    );
                    assert!(
                        ui.min_rect().width() <= width + 1.0,
                        "{period:?} expanded to {:?}",
                        ui.min_rect()
                    );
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
            (
                labels,
                record.open,
                db.records[&row][&field].date(),
                db.views[0].period,
            )
        };
        let labels = frame(vec![]).0;
        let from = labels["Shift"];
        let to = labels[target];
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        };
        frame(vec![Event::PointerMoved(from), button(from, true)]);
        assert_eq!(frame(vec![Event::PointerMoved(to)]).2, Some(monday));
        let (_, opened, date, _) = frame(vec![button(to, false)]);
        assert_eq!(opened, None);
        assert_eq!(date, monday.succ_opt(), "{period:?} at {width}");
        let day = labels["Day"];
        frame(vec![Event::PointerMoved(day), button(day, true)]);
        assert_eq!(frame(vec![button(day, false)]).3, CalendarPeriod::Day);
    }
}

#[test]
fn calendar_uses_the_chosen_select_field_and_leaves_unset_records_neutral() {
    let mut db = Collection::new("Projects");
    let mut pages = SharedMap::default();
    let id = db.add_record(&mut pages, "Desk");
    let empty = db.add_record(&mut pages, "Shopping");
    let field = db.add_property("Priority", PropertyKind::Select);
    let mut choice = Choice::new("Today");
    let option_id = choice.id;
    choice.color = Some(ChoiceColor::Purple);
    db.properties.last_mut().unwrap().options.push(choice);
    db.records
        .get_mut(&id)
        .unwrap()
        .insert(field, Value::Select(option_id));
    let date = db.add_property("Due", PropertyKind::Date);
    let records = CalendarRecords {
        db: &db,
        date: db.property(date).unwrap(),
        view: &db.views[0],
        pages: &pages,
        color_by: db.property(field),
        show_icons: true,
        properties: Vec::new(),
        computed: &ComputedValues::default(),
    };
    assert_eq!(
        records.choice(id).unwrap().effective_color(),
        ChoiceColor::Purple
    );
    assert!(records.choice(empty).is_none());
    assert!(
        CalendarRecords {
            color_by: None,
            ..records
        }
        .choice(id)
        .is_none()
    );
}

#[test]
fn page_icon_visibility_is_independent_of_record_color_and_layout() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let page = Page::new("Planning");
    let done = Choice::new("Done");
    for (layout, height) in [(RecordLayout::Grid, 20.0), (RecordLayout::Row, 26.0)] {
        for choice in [None, Some(&done)] {
            for show in [true, false] {
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.set_width(96.0);
                    let mut selection = RecordSelection::default();
                    open_record(
                        ui,
                        &page,
                        &mut selection,
                        height,
                        layout,
                        RecordDetails {
                            choice,
                            show_icon: show,
                            summary: None,
                        },
                    );
                });
                // Only the page icon uses a texture outside the font atlas.
                let painted = output
                    .shapes
                    .iter()
                    .any(|shape| shape.shape.texture_id() != egui::TextureId::default());
                output.drop_without_applying_deltas();
                assert_eq!(painted, show);
            }
        }
    }
}

#[test]
fn calendar_summary_respects_visibility_order_and_currency() {
    let mut db = Collection::new("Projects");
    let mut pages = SharedMap::default();
    let page = db.add_record(&mut pages, "Print storage");
    let budget = db.add_property("Budget", PropertyKind::Number);
    db.properties.last_mut().unwrap().currency = Some("€".into());
    let note = db.add_property("Note", PropertyKind::Text);
    db.records.get_mut(&page).unwrap().extend([
        (budget, Value::Number(45.0)),
        (note, Value::Text("Paper".into())),
    ]);
    let mut view = db.views[0].clone();
    view.layout = crate::database::Layout::Calendar;
    let text = |v: &View| {
        summary(
            &db,
            &visible_properties(&db, v),
            page,
            &pages,
            &ComputedValues::default(),
        )
    };
    view.columns = vec![note, budget];
    assert_eq!(text(&view).full, "Note: Paper  ·  Budget: €45");
    view.columns.swap(0, 1);
    assert_eq!(text(&view).values, "€45 · Paper");
    view.hide_column(budget);
    assert_eq!(text(&view).full, "Note: Paper");
}
