//! Categories use saved option order. Date buckets always follow time.
//! The same visible rows back the aggregate, drill-down and contextual add.
use super::*;
use crate::database::visual::{Chart, Visual};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Choice(Id),
    Day(NaiveDate),
    Empty,
    All,
}

struct Bucket {
    key: Key,
    label: String,
    color: Color32,
    rows: Vec<Id>,
    value: Option<f64>,
}

fn date_axis(p: &Property, db: &Collection) -> bool {
    matches!(
        p.result_kind(&db.properties),
        PropertyKind::Date | PropertyKind::Created | PropertyKind::Edited
    )
}

fn color(index: usize) -> Color32 {
    const PALETTE: [ChoiceColor; 7] = [
        ChoiceColor::Blue,
        ChoiceColor::Green,
        ChoiceColor::Orange,
        ChoiceColor::Purple,
        ChoiceColor::Lime,
        ChoiceColor::Pink,
        ChoiceColor::Red,
    ];
    choice_palette(PALETTE[index % PALETTE.len()]).0
}

struct Series<'a> {
    groups: Vec<Bucket>,
    measure: Option<&'a Property>,
    lo: f64,
    hi: f64,
    scale: f64,
    total: f64,
}

impl<'a> Series<'a> {
    fn new(
        db: &'a Collection,
        axis: Option<&Property>,
        measure: Option<(Id, Calculation)>,
        rows: ViewRows<'_>,
    ) -> Self {
        let measure = measure.and_then(|(id, op)| Some((db.property(id)?, op)));
        let bucket = |key, label, color, ids: Vec<Id>| {
            let value = match measure {
                Some((property, operation)) => {
                    db.calculate(property.id, operation, &ids, rows.computed)
                }
                None => Some(ids.len() as f64),
            };
            Bucket {
                key,
                label,
                color,
                rows: ids,
                value,
            }
        };
        let groups = match axis {
            Some(p) if date_axis(p, db) => {
                let mut days = BTreeMap::new();
                for &id in rows.ids {
                    let day = rows
                        .computed
                        .value(&db.records[&id], id, p.id)
                        .and_then(Value::date);
                    days.entry(day).or_insert_with(Vec::new).push(id);
                }
                let missing = days.remove(&None);
                let mut groups: Vec<_> = days
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, (day, ids))| {
                        let day = day?;
                        Some(bucket(
                            Key::Day(day),
                            day.format("%b %-d, %Y").to_string(),
                            color(i),
                            ids,
                        ))
                    })
                    .collect();
                if let Some(ids) = missing {
                    groups.push(bucket(
                        Key::Empty,
                        "Unscheduled".into(),
                        theme::palette().muted,
                        ids,
                    ));
                }
                groups
            }
            Some(p) => {
                let mut members = groups(db, p, rows.ids);
                let mut series: Vec<_> = p
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, choice)| {
                        let tint = match choice.effective_color() {
                            ChoiceColor::Neutral if choice.color.is_none() => color(i),
                            other => choice_palette(other).0,
                        };
                        bucket(
                            Key::Choice(choice.id),
                            choice.name.clone(),
                            tint,
                            members.remove(&Some(choice.id)).unwrap_or_default(),
                        )
                    })
                    .collect();
                if let Some(ids) = members.remove(&None) {
                    series.push(bucket(
                        Key::Empty,
                        "No value".into(),
                        theme::palette().muted,
                        ids,
                    ));
                }
                series
            }
            None => vec![bucket(
                Key::All,
                "All records".into(),
                theme::palette().accent,
                rows.ids.to_vec(),
            )],
        };
        // Scale before adding or subtracting extremes so large finite values
        // don't make the plot coordinates, or the percentage, overflow.
        let (low, high) = groups
            .iter()
            .filter_map(|b| b.value)
            .fold((0.0_f64, 0.0_f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        let scale = high.max(-low).max(f64::MIN_POSITIVE);
        let total = groups
            .iter()
            .filter_map(|b| b.value)
            .map(|v| v / scale)
            .sum::<f64>();
        let lo = low / scale;
        let hi = if low == high { 1.0 } else { high / scale };
        Self {
            groups,
            measure: measure.map(|(p, _)| p),
            lo,
            hi,
            scale,
            total,
        }
    }

    fn format(&self, n: f64) -> String {
        let amount = if n.abs() >= 1e9 || (n != 0.0 && n.abs() < 0.001) {
            format!("{n:.2e}")
        } else if n.fract() == 0.0 {
            format!("{n:.0}")
        } else {
            format!("{n:.2}")
        };
        match self.measure.and_then(|p| p.currency.as_deref()) {
            Some(currency) => format!("{currency}{amount}"),
            None => amount,
        }
    }

    fn ratio(&self, n: f64) -> f32 {
        ((n / self.scale - self.lo) / (self.hi - self.lo)) as f32
    }

    fn share(&self, b: &Bucket) -> Option<f32> {
        let value = b.value?;
        (self.lo >= 0.0 && self.total > 0.0).then(|| (value / self.scale / self.total) as f32)
    }

    fn description(&self, b: &Bucket) -> String {
        let mut label = format!("{} · {}", b.label, tools::count_label(b.rows.len()));
        if self.measure.is_some() {
            label.push_str(&format!(
                "\n{}",
                b.value
                    .map_or_else(|| "No numeric result".into(), |n| self.format(n))
            ));
        }
        if let Some(part) = self.share(b) {
            label.push_str(&format!(" ({:.1}%)", part * 100.0));
        }
        label
    }

    fn legend(&self, ui: &Ui, rect: Rect, b: &Bucket, expanded: bool, bars: bool) -> bool {
        let description = self.description(b);
        let response = ui
            .interact(rect, ui.make_persistent_id(("bar", b.key)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .accessible_name(format!(
                "{} {description}",
                if expanded { "Collapse" } else { "Show" }
            ))
            .on_hover_text(description);
        if response.hovered() || response.has_focus() || expanded {
            let (fill, stroke) = box_style(&response, expanded);
            ui.painter().rect(rect, 6, fill, stroke, StrokeKind::Inside);
        }
        let compact = rect.width() < 425.0;
        let mut content = rect.shrink2(vec2(9.0, 0.0));
        if compact && bars {
            content.max.y -= 11.0;
        }
        let center = content.left_center();
        let icon = if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        theme::icon(ui, icon, 14.0)
            .tint(theme::palette().muted)
            .paint_at(
                ui,
                Rect::from_center_size(center + vec2(6.0, 0.0), Vec2::splat(14.0)),
            );
        ui.painter()
            .circle_filled(center + vec2(25.0, 0.0), 4.0, b.color);
        let share = self.share(b).filter(|_| content.width() > 276.0);
        let mut value = content;
        if let Some(percent) = share {
            ui.painter().text(
                content.right_center(),
                Align2::RIGHT_CENTER,
                format!("{:.1}%", percent * 100.0),
                FontId::proportional(12.5),
                theme::palette().muted,
            );
            value.max.x -= 60.0;
        }
        let amount = b.value.map_or_else(|| "—".to_owned(), |v| self.format(v));
        let available = (value.width() * 0.42).clamp(24.0, 98.0);
        value.min.x = value.max.x - available;
        let mut job =
            egui::text::LayoutJob::simple_singleline(amount, bold(14.0), theme::palette().ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(available);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            value.right_center() - vec2(galley.size().x, galley.size().y * 0.5),
            galley,
            theme::palette().ink,
        );
        let mut name = content;
        name.min.x += 37.0;
        name.max.x = if compact || !bars {
            value.left() - 6.0
        } else {
            content.left() + (content.width() * 0.34).min(228.0)
        };
        text(
            ui,
            name,
            &b.label,
            FontId::proportional(14.0),
            theme::palette().ink,
        );
        if bars {
            let track = if compact {
                Rect::from_min_size(
                    pos2(content.left() + 3.0, rect.bottom() - 11.0),
                    vec2((content.width() - 6.0).max(1.0), 6.0),
                )
            } else {
                Rect::from_min_max(
                    pos2(name.right() + 12.0, center.y - 7.0),
                    pos2(value.left() - 6.0, center.y + 7.0),
                )
            };
            ui.painter().rect_filled(track, 4, theme::palette().line);
            let x = |n| track.left() + track.width() * self.ratio(n);
            let zero = x(0.0);
            if let Some(n) = b.value
                && n != 0.0
            {
                let mut mark = track;
                mark.min.x = zero.min(x(n));
                mark.max.x = zero.max(x(n));
                ui.painter().rect_filled(mark, 4, b.color);
            }
            if self.lo < 0.0 && self.hi > 0.0 {
                ui.painter().vline(
                    zero,
                    track.y_range(),
                    Stroke::new(1.0, theme::palette().muted),
                );
            }
        }
        response.clicked()
    }

    fn line(&self, ui: &mut Ui, rect: Rect, selected: Option<Key>) -> Option<usize> {
        let plot = Rect::from_min_max(
            rect.left_top() + vec2((rect.width() * 0.23).min(84.0), 15.0),
            rect.right_bottom() - vec2(18.0, 28.0),
        );
        let y = |n| plot.bottom() - self.ratio(n) * plot.height();
        let mut ticks = vec![0.0];
        if self.lo < 0.0 {
            ticks.push(self.lo);
        }
        if self.groups.iter().any(|b| b.value.is_some_and(|v| v > 0.0)) {
            ticks.push(self.hi);
        }
        for v in ticks {
            if v != 0.0 && (y(v * self.scale) - y(0.0)).abs() < 17.0 {
                continue;
            }
            let amount = v * self.scale;
            let py = y(amount);
            ui.painter().hline(
                plot.x_range(),
                py,
                Stroke::new(
                    1.0,
                    if v == 0.0 {
                        theme::palette().control_outline
                    } else {
                        theme::palette().line
                    },
                ),
            );
            let label = Rect::from_min_max(
                pos2(rect.left() + 4.0, py - 10.0),
                pos2(plot.left() - 6.0, py + 10.0),
            );
            small(ui, label, &self.format(amount));
        }
        let mut prev = None;
        let mut hit = None;
        let mut label_end = f32::NEG_INFINITY;
        let mut closest = f32::INFINITY;
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let mut days = self.groups.iter().filter_map(|b| match b.key {
            Key::Day(d) => Some(d),
            _ => None,
        });
        let first = days.next();
        let last = days.next_back();
        for (i, b) in self.groups.iter().enumerate() {
            // Real calendar spacing makes a missing week visible. Records
            // without a date stay in the legend, outside the time axis.
            let ratio = match (first, last, b.key) {
                (Some(_), _, Key::Empty) => continue,
                (Some(start), Some(end), Key::Day(day)) => {
                    (day - start).num_days() as f32 / (end - start).num_days() as f32
                }
                (None, _, _) if self.groups.len() > 1 => i as f32 / (self.groups.len() - 1) as f32,
                _ => 0.5,
            };
            let x = plot.left() + ratio * plot.width();
            let left = (x - 25.0).min(rect.right() - 61.0);
            if left >= label_end {
                let area = Rect::from_min_size(pos2(left, plot.bottom() + 4.0), vec2(60.0, 21.0));
                let label = match b.key {
                    Key::Day(day) => day.format("%b %-d").to_string(),
                    _ => b.label.clone(),
                };
                small(ui, area, &label);
                label_end = area.right() + 4.0;
            }
            let Some(value) = b.value else {
                prev = None;
                continue;
            };
            let point = pos2(x, y(value));
            if let Some(last) = prev {
                ui.painter()
                    .line_segment([last, point], Stroke::new(2.0, theme::palette().accent));
            }
            prev = Some(point);
            let radius = if selected == Some(b.key) { 5.5 } else { 3.8 };
            ui.painter().circle(
                point,
                radius,
                b.color,
                Stroke::new(1.2, theme::palette().paper),
            );
            if let Some(pos) = pointer
                && pos.distance(point) < closest
            {
                hit = Some(i);
                closest = pos.distance(point);
            }
        }
        hit.filter(|_| closest < 19.0)
    }

    fn pie(&self, ui: &Ui, rect: Rect, selected: Option<Key>) -> Option<usize> {
        let message = if self.lo < 0.0 {
            Some("Pie charts require non-negative values")
        } else if self.total == 0.0 {
            Some("No positive values to chart")
        } else {
            None
        };
        if let Some(message) = message {
            small(ui, rect.shrink(12.0), message);
            return None;
        }
        use std::f32::consts::{FRAC_PI_2, TAU};
        let center = rect.center();
        let radius = rect.size().min_elem() * 0.45;
        let angle = ui.input(|i| i.pointer.hover_pos()).and_then(|p| {
            let d = p - center;
            (d.length() <= radius + 3.0).then(|| (d.angle() + FRAC_PI_2).rem_euclid(TAU))
        });
        let mut start = 0.0;
        let mut hit = None;
        let mut mesh = egui::Mesh::default();
        for (i, b) in self.groups.iter().enumerate() {
            let Some(part) = self.share(b).filter(|&p| p > 0.0) else {
                continue;
            };
            let end = (start + TAU * part).min(TAU);
            let hover = angle.is_some_and(|a| a >= start && a < end);
            if hover {
                hit = Some(i);
            }
            let size = if hover || selected == Some(b.key) {
                radius + 3.0
            } else {
                radius
            };
            let segments = (part * 144.0).ceil().max(1.0) as usize;
            let first = mesh.vertices.len() as u32;
            mesh.colored_vertex(center, b.color);
            for j in 0..=segments {
                let theta = start + (end - start) * j as f32 / segments as f32 - FRAC_PI_2;
                mesh.colored_vertex(center + Vec2::angled(theta) * size, b.color);
                if j > 0 {
                    mesh.add_triangle(first, first + j as u32, first + j as u32 + 1);
                }
            }
            start = end;
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        hit
    }
}

fn options(
    ui: &mut Ui,
    db: &Collection,
    group: &mut Option<Id>,
    config: &mut Visual,
    count: usize,
) -> bool {
    let mut add = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let width = ui.available_width();
        for (chart, icon, label) in [
            (Chart::Bars, "chart-no-axes-column", "Bar chart"),
            (Chart::Line, "chart-line", "Line chart"),
            (Chart::Pie, "chart-pie", "Pie chart"),
        ] {
            let active = config.chart == chart;
            let button = Button::image(theme::icon(ui, Icon::Glyph(icon), 16.0).tint(if active {
                theme::palette().accent
            } else {
                theme::palette().muted
            }))
            .selected(active)
            .frame_when_inactive(false)
            .min_size(Vec2::splat(27.0));
            if ui
                .add(button)
                .accessible_name(label)
                .on_hover_text(label)
                .clicked()
            {
                config.chart = chart;
            }
        }
        let fields_width = if width >= 412.0 {
            ((width - 155.0) / 2.0).min(186.0)
        } else {
            (width - 16.0).clamp(84.0, 139.0)
        };
        let axis = config.axis_date.or(*group).and_then(|id| db.property(id));
        let label = axis.map_or("All records", |p| &p.name);
        menu::combo("chart-axis")
            .width(fields_width)
            .truncate()
            .selected_text((
                theme::icon(ui, axis.map_or(Icon::Layers, property_icon), 14.0)
                    .tint(theme::palette().muted),
                label,
            ))
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                crate::dialog::section(ui, "Group by");
                if menu::choice(ui, axis.is_none(), "All records").clicked() {
                    *group = None;
                    config.axis_date = None;
                }
                for p in db
                    .properties
                    .iter()
                    .filter(|p| !p.archived && (p.kind == PropertyKind::Select || date_axis(p, db)))
                {
                    let entry = (
                        theme::icon(ui, property_icon(p), 15.0).tint(theme::palette().muted),
                        p.name.as_str(),
                    );
                    if menu::option(ui, axis.is_some_and(|axis| axis.id == p.id), entry, &p.name)
                        .clicked()
                    {
                        if date_axis(p, db) {
                            config.axis_date = Some(p.id);
                        } else {
                            *group = Some(p.id);
                            config.axis_date = None;
                        }
                    }
                }
            })
            .response
            .accessible_name("Group by")
            .on_hover_text(format!("Group by {label}"));
        let title = config
            .measure
            .and_then(|(id, metric)| {
                db.property(id)
                    .map(|p| format!("{} · {}", metric.label(), p.name))
            })
            .unwrap_or_else(|| "Count records".into());
        let trigger = Button::new((
            theme::icon(ui, Icon::Glyph("sigma"), 15.0).tint(theme::palette().muted),
            title.as_str(),
            egui::Atom::grow(),
            theme::icon(ui, Icon::ChevronDown, 14.0).tint(theme::palette().muted),
        ))
        .min_size(vec2(fields_width, 27.0))
        .truncate();
        ui.allocate_ui_with_layout(
            vec2(fields_width, 27.0),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                menu::trigger(trigger)
                    .ui(ui, |ui| {
                        menu::prepare(ui);
                        crate::dialog::section(ui, "Measure");
                        if menu::choice(ui, config.measure.is_none(), "Count records").clicked() {
                            config.measure = None;
                            ui.close();
                        }
                        for p in db
                            .properties
                            .iter()
                            .filter(|p| !p.archived && p.result_kind(&db.properties).is_numeric())
                        {
                            menu::submenu(ui, property_icon(p), &p.name, |ui| {
                                for method in [
                                    Calculation::Sum,
                                    Calculation::Average,
                                    Calculation::Min,
                                    Calculation::Max,
                                ] {
                                    if menu::choose(
                                        ui,
                                        &mut config.measure,
                                        Some((p.id, method)),
                                        method.label(),
                                    )
                                    .clicked()
                                    {
                                        ui.close();
                                    }
                                }
                            });
                        }
                    })
                    .0
                    .accessible_name("Chart measure")
                    .on_hover_text(title);
            },
        );
        if ui.available_width() > 255.0 {
            ui.weak(tools::count_label(count));
            add = add_row(ui, tools::NEW_RECORD);
        } else {
            add = crate::dialog::icon_button(ui, Icon::Plus, tools::NEW_RECORD, true).clicked();
        }
    });
    add
}

enum Entry {
    Legend(usize),
    Record(Id),
    New(Key),
}

pub(in crate::database_ui) fn chart(
    ui: &mut Ui,
    view: &View,
    db: &mut Collection,
    pages: &mut SharedMap<Page>,
    rows: ViewRows<'_>,
    height: f32,
    record: &mut RecordSelection,
) {
    let top = ui.next_widget_position().y;
    let mut config = view.visual;
    let mut group = view.group_by.filter(|&id| {
        db.property(id)
            .is_some_and(|p| !p.archived && p.kind == PropertyKind::Select)
    });
    config.axis_date = config.axis_date.filter(|&id| {
        db.property(id)
            .is_some_and(|p| !p.archived && date_axis(p, db))
    });
    config.measure = config.measure.filter(|&(id, _)| {
        db.property(id)
            .is_some_and(|p| !p.archived && p.result_kind(&db.properties).is_numeric())
    });
    let before = (group, config);
    let add = options(ui, db, &mut group, &mut config, rows.ids.len());
    if before != (group, config)
        && let Some(saved) = db.views.iter_mut().find(|v| v.id == view.id)
    {
        saved.group_by = group;
        saved.visual = config;
    }
    let category = plot(
        ui,
        Records::new(db, pages, view, rows.computed),
        rows.ids,
        (group, config),
        height - (ui.next_widget_position().y - top),
        true,
        record,
    );
    if add || category.is_some() {
        let id = db.add_record_in_view(pages, view);
        if let Some(category) = category {
            let value = match category {
                Key::Choice(id) => Some(Value::Select(id)),
                Key::Day(day) => Some(Value::Date(day)),
                Key::Empty | Key::All => None,
            };
            if let Some(field) = config.axis_date.or(group)
                && category != Key::All
            {
                store_value(db.records.get_mut(&id).unwrap(), field, value);
            }
        }
        record.open = Some(id);
    }
}

/// Display the same chart and drill-down as the database, without editing
/// the underlying settings or offering to create records in a preview.
pub(crate) fn preview_chart(
    ui: &mut Ui,
    view: &View,
    db: &Collection,
    pages: &SharedMap<Page>,
    ids: &[Id],
    computed: &ComputedValues,
    height: f32,
) -> Option<Id> {
    let mut record = RecordSelection::default();
    plot(
        ui,
        Records::new(db, pages, view, computed),
        ids,
        (view.group_by, view.visual),
        height,
        false,
        &mut record,
    );
    record.open.or_else(|| record.page_open.map(|(id, _)| id))
}

fn plot(
    ui: &mut Ui,
    records: Records<'_>,
    ids: &[Id],
    (group, config): (Option<Id>, Visual),
    height: f32,
    allow_new: bool,
    record: &mut RecordSelection,
) -> Option<Key> {
    let top = ui.next_widget_position().y;
    let db = records.db;
    let rows = ViewRows {
        ids,
        computed: records.computed,
    };
    let axis = config.axis_date.or(group).and_then(|id| db.property(id));
    let field = axis.map_or(Id::nil(), |p| p.id);
    let series = Series::new(db, axis, config.measure, rows);
    let key = ui.make_persistent_id(("expanded-category", field));
    let mut expanded = ui
        .data(|data| data.get_temp::<Key>(key))
        .filter(|&k| series.groups.iter().any(|b| b.key == k));
    let mut reveal = None;
    if config.chart != Chart::Bars && !series.groups.is_empty() {
        let size = vec2(ui.available_width(), (height * 0.43).clamp(108.0, 246.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        ui.painter()
            .rect_filled(rect, 8, theme::palette().inspector);
        let hit = if config.chart == Chart::Line {
            series.line(ui, rect, expanded)
        } else {
            series.pie(ui, rect, expanded)
        };
        if let Some(index) = hit {
            let b = &series.groups[index];
            let response = response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(series.description(b));
            if response.clicked() {
                expanded = (expanded != Some(b.key)).then_some(b.key);
                reveal = Some(index);
            }
        }
    }
    let mut entries = Vec::new();
    let mut scroll = None;
    for (i, bucket) in series.groups.iter().enumerate() {
        if reveal == Some(i) {
            scroll = Some(entries.len());
        }
        entries.push(Entry::Legend(i));
        if expanded == Some(bucket.key) {
            entries.extend(bucket.rows.iter().copied().map(Entry::Record));
            if allow_new && axis.is_none_or(|p| !p.kind.is_read_only()) {
                entries.push(Entry::New(bucket.key));
            }
        }
    }
    let mut category = None;
    let body = (height - (ui.next_widget_position().y - top)).max(44.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut list = ScrollArea::vertical()
            .id_salt("chart")
            .max_height(body)
            .auto_shrink([false, true]);
        if let Some(i) = scroll {
            list = list.vertical_scroll_offset(i as f32 * 46.0);
        }
        list.show_rows(ui, 44.0, entries.len(), |ui, visible| {
            for i in visible {
                let (mut rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
                if let Entry::Legend(index) = entries[i] {
                    let b = &series.groups[index];
                    let open = expanded == Some(b.key);
                    if series.legend(ui, rect, b, open, config.chart == Chart::Bars) {
                        expanded = (!open).then_some(b.key);
                        ui.ctx().request_repaint();
                    }
                    continue;
                }
                ui.painter().vline(
                    rect.left() + 15.0,
                    rect.y_range(),
                    Stroke::new(1.0, theme::palette().line),
                );
                rect.min.x += 24.0;
                match entries[i] {
                    Entry::Record(id) => records.record_row(ui, rect, id, field, record),
                    Entry::New(k) => {
                        let response = ui
                            .interact(rect, key.with("new"), Sense::click())
                            .accessible_name(tools::NEW_RECORD)
                            .on_hover_cursor(CursorIcon::PointingHand);
                        if response.hovered() || response.has_focus() {
                            ui.painter().rect_filled(rect, 6, theme::palette().hover);
                        }
                        plus(ui, rect.shrink(8.0), tools::NEW_RECORD);
                        if response.clicked() {
                            category = Some(k);
                        }
                    }
                    Entry::Legend(_) => unreachable!(),
                }
            }
        });
    });
    ui.data_mut(|data| {
        if let Some(group) = expanded {
            data.insert_temp(key, group);
        } else {
            data.remove::<Key>(key);
        }
    });
    category
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_series_aggregates_only_visible_rows_and_scales_across_zero() {
        let mut db = Collection::new("Sales");
        let amount = db.add_property("Amount", PropertyKind::Number);
        let date = db.add_property("Day", PropertyKind::Date);
        let mut pages = SharedMap::default();
        let [a, b, c, hidden] = ["A", "B", "C", "Hidden"].map(|s| db.add_record(&mut pages, s));
        let start = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let end = start.succ_opt().unwrap();
        for (id, value, day) in [
            (a, -30.0, start),
            (b, 10.0, start),
            (c, 20.0, end),
            (hidden, 1000.0, end),
        ] {
            let cells = db.records.get_mut(&id).unwrap();
            cells.insert(date, Value::Date(day));
            cells.insert(amount, Value::Number(value));
        }
        let computed = ComputedValues::default();
        let shown = ViewRows {
            ids: &[c, b, a],
            computed: &computed,
        };
        let series = |method| Series::new(&db, db.property(date), Some((amount, method)), shown);
        let total = series(Calculation::Sum);
        assert_eq!(total.groups[0].key, Key::Day(start));
        assert_eq!(total.groups[0].rows, [b, a]);
        assert_eq!(total.groups[0].value, Some(-20.0));
        assert_eq!(total.groups[1].value, Some(20.0));
        assert_eq!(total.ratio(0.0), 0.5);
        assert_eq!(total.share(&total.groups[1]), None);
        let average = series(Calculation::Average).groups[0].value.unwrap();
        assert!((average + 10.0).abs() < 1e-12);
        assert_eq!(series(Calculation::Min).groups[0].value, Some(-30.0));
        let max = series(Calculation::Max);
        assert_eq!(max.groups[0].value, Some(10.0));
        assert!((max.share(&max.groups[0]).unwrap() - 1.0 / 3.0).abs() < 0.0001);
    }

    #[test]
    fn all_three_charts_fit_in_a_split_pane() {
        let mut db = Collection::new("Readings");
        let quantity = db.add_property("Long heading for a derived metric", PropertyKind::Number);
        let mut pages = SharedMap::default();
        let id = db.add_record(&mut pages, "One");
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(quantity, Value::Number(36.0));
        let mut view = db.views[0].clone();
        view.visual.measure = Some((quantity, Calculation::Average));
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for kind in [Chart::Bars, Chart::Pie, Chart::Line] {
            view.visual.chart = kind;
            for width in [218.0, 340.0, 481.0, 740.0] {
                let size = vec2(width, 650.0);
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        chart(
                            ui,
                            &view,
                            &mut db,
                            &mut pages,
                            ViewRows {
                                ids: &[id],
                                computed: &ComputedValues::default(),
                            },
                            520.0,
                            &mut RecordSelection::default(),
                        );
                        assert!(
                            ui.min_rect().width() <= width + 1.0,
                            "{kind:?} chart overflow {:?} vs {width}",
                            ui.min_rect()
                        );
                    },
                )
                .drop_without_applying_deltas();
            }
        }
    }
}
