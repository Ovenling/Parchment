//! One calendar year, Monday first. A row counts once on every active day,
//! even when an occurrence overlaps another in the same series.
use super::*;
use crate::database::{Frequency, Schedule};
use chrono::{Datelike, Local, NaiveDate};

#[derive(Default)]
struct Year {
    single: BTreeMap<NaiveDate, Vec<Id>>,
    spans: Vec<(Id, Schedule)>,
    unscheduled: Vec<Id>,
}

impl Year {
    fn new(report: &Report<'_>, ids: &[Id], field: Id, year: i32) -> Self {
        let mut result = Self::default();
        for &id in ids {
            let Some(schedule) = report
                .computed
                .value(&report.db.records[&id], id, field)
                .and_then(Value::schedule)
            else {
                result.unscheduled.push(id);
                continue;
            };
            if schedule.repeat == Frequency::Once && schedule.end.is_none() {
                if schedule.start.year() == year {
                    result.single.entry(schedule.start).or_default().push(id);
                }
            } else if schedule.start.year() <= year
                && (schedule.repeat != Frequency::Once
                    || schedule.end.is_some_and(|day| day.year() >= year))
            {
                result.spans.push((id, schedule));
            }
        }
        result
    }
    fn records(&self, day: NaiveDate) -> Vec<Id> {
        let mut ids = self.single.get(&day).cloned().unwrap_or_default();
        ids.extend(
            self.spans
                .iter()
                .filter_map(|&(id, s)| s.on(day).then_some(id)),
        );
        ids
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Day(NaiveDate),
    Unscheduled,
}

fn tint(value: f64, bound: f64) -> Color32 {
    let color = if value < 0. {
        theme::palette().danger
    } else {
        theme::palette().accent
    };
    let fraction = if bound == 0. {
        0.
    } else {
        (value.abs() / bound) as f32
    };
    theme::palette()
        .surface
        .lerp_to_gamma(color, 0.27 + 0.73 * fraction.sqrt())
}

fn calendar(
    ui: &mut Ui,
    report: &Report<'_>,
    year: i32,
    days: &Year,
    selected: &mut Option<Selection>,
) {
    let first = NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
    let offset = first.weekday().num_days_from_monday() as usize;
    let values: Vec<_> = first
        .iter_days()
        .take_while(|date| date.year() == year)
        .map(|day| {
            let ids = days.records(day);
            (day, ids.len(), report.value(&ids))
        })
        .collect();
    let bound = values
        .iter()
        .filter_map(|(_, _, v)| *v)
        .map(f64::abs)
        .fold(0., f64::max);
    let negative = values.iter().any(|(_, _, v)| v.is_some_and(|n| n < 0.));
    let weeks = (offset + values.len()).div_ceil(7);
    let step = ((ui.available_width() - 42.) / weeks as f32)
        .clamp(12., 22.)
        .floor();
    let today = Local::now().date_naive();
    ScrollArea::horizontal()
        .id_salt("heat-year")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                vec2(40. + weeks as f32 * step, 24. + 7. * step),
                Sense::hover(),
            );
            let origin = rect.min + vec2(40., 24.);
            let paint = ui.painter();
            let font = FontId::proportional(12.);
            for (i, label) in [(0, "Mon"), (2, "Wed"), (4, "Fri"), (6, "Sun")] {
                paint.text(
                    origin + vec2(-40., step * (i as f32 + 0.5)),
                    egui::Align2::LEFT_CENTER,
                    label,
                    font.clone(),
                    theme::palette().muted,
                );
            }
            for (i, (day, count, value)) in values.into_iter().enumerate() {
                let index = i + offset;
                let at = origin + vec2((index / 7) as f32, (index % 7) as f32) * step;
                if day.day() == 1 {
                    paint.text(
                        egui::pos2(at.x, rect.top() + 3.),
                        egui::Align2::LEFT_TOP,
                        day.format("%b").to_string(),
                        font.clone(),
                        theme::palette().muted,
                    );
                }
                let cell = Rect::from_min_size(at, egui::Vec2::splat(step));
                if !ui.is_rect_visible(cell) {
                    continue;
                }
                let label = if count == 0 || report.measure.is_none() {
                    tools::count_label(count)
                } else {
                    format!("{} · {}", report.label(value), tools::count_label(count))
                };
                let hint = format!("{} · {}", day.format("%a, %b %-d, %Y"), label);
                let response = ui
                    .interact(
                        cell,
                        ui.make_persistent_id(("heat", day)),
                        if count > 0 {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    )
                    .accessible_name(&hint)
                    .on_hover_text(hint);
                let chosen = Selection::Day(day);
                if response.clicked() {
                    *selected = (*selected != Some(chosen)).then_some(chosen);
                }
                let fill = if count == 0 {
                    theme::palette().control
                } else {
                    value.map_or(theme::palette().control_outline, |n| tint(n, bound))
                };
                let stroke =
                    if response.hovered() || response.has_focus() || *selected == Some(chosen) {
                        Stroke::new(1.6, theme::palette().ink)
                    } else if day == today {
                        Stroke::new(1., theme::palette().accent)
                    } else {
                        Stroke::NONE
                    };
                paint.rect(cell.shrink(1.), 3., fill, stroke, StrokeKind::Inside);
                if count > 0 {
                    response.on_hover_cursor(CursorIcon::PointingHand);
                }
            }
        });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        if !days.unscheduled.is_empty()
            && ui
                .add(
                    Button::new(format!("Unscheduled · {}", days.unscheduled.len()))
                        .frame_when_inactive(false)
                        .selected(*selected == Some(Selection::Unscheduled)),
                )
                .clicked()
        {
            *selected =
                (*selected != Some(Selection::Unscheduled)).then_some(Selection::Unscheduled);
        }
        let min = if !negative { 0. } else { -bound };
        ui.label(
            RichText::new(report.label(Some(min)))
                .size(12.)
                .color(theme::palette().muted),
        );
        for i in 0..=5 {
            let x = i as f64 / 5.;
            let (rect, _) = ui.allocate_exact_size(vec2(11., 11.), Sense::hover());
            ui.painter()
                .rect_filled(rect, 2., tint(min * (1. - x) + bound * x, bound));
        }
        ui.label(
            RichText::new(report.label(Some(bound)))
                .size(12.)
                .color(theme::palette().muted),
        );
    });
}

pub(in crate::database_ui) fn heatmap(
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
    let fields = &db.properties;
    let valid = |p: &&Property| Axis::Date.valid(p, fields);
    if config
        .axis_date
        .and_then(|id| db.property(id))
        .filter(valid)
        .is_none()
    {
        config.axis_date = fields.iter().find(valid).map(|p| p.id);
    }
    let today = Local::now().date_naive();
    let year = config.heat_year.unwrap_or(today.year()).clamp(1, 9999);
    ui.horizontal_wrapped(|ui| {
        let width = ui.available_width();
        let field_width = if width > 415. {
            ((width - 162.) / 2.).min(203.)
        } else {
            ((width - 15.) / 2.).max(80.)
        };
        Axis::Date.picker(ui, fields, &mut config, field_width);
        measure_picker(ui, fields, &mut config, field_width);
        if ui.available_size_before_wrap().x < 136. {
            ui.end_row();
        }
        if dialog::icon_button(ui, Icon::ChevronLeft, "Previous year", year > 1).clicked() {
            config.heat_year = Some(year - 1);
        }
        if ui
            .add(
                Button::new(year.to_string())
                    .frame_when_inactive(false)
                    .min_size(vec2(50., 28.)),
            )
            .on_hover_text("Return to the current year")
            .clicked()
        {
            config.heat_year = None;
        }
        if dialog::icon_button(ui, Icon::ChevronRight, "Next year", year < 9999).clicked() {
            config.heat_year = Some(year + 1);
        }
    });
    save_config(db, view, config);
    let Some(field) = config.axis_date else {
        ui.weak("Add a Date property to see a calendar heatmap.");
        return;
    };
    let report = Report::new(db, rows.computed, config);
    let year = config.heat_year.unwrap_or(today.year()).clamp(1, 9999);
    let days = Year::new(&report, rows.ids, field, year);
    let key = ui.make_persistent_id(("heat-choice", field, year));
    let mut selection = ui.data(|d| d.get_temp::<Selection>(key));
    calendar(ui, &report, year, &days, &mut selection);
    if let Some(choice) = selection {
        let (title, mut ids) = match choice {
            Selection::Day(day) => (day.format("%A, %B %-d, %Y").to_string(), days.records(day)),
            Selection::Unscheduled => ("Unscheduled".to_owned(), days.unscheduled),
        };
        if !days.spans.is_empty() {
            let matching: std::collections::BTreeSet<_> = ids.into_iter().collect();
            ids = rows
                .ids
                .iter()
                .copied()
                .filter(|id| matching.contains(id))
                .collect();
        }
        let list = extra_views::Records::new(db, pages, view, rows.computed);
        if ids.is_empty()
            || details(
                ui,
                &list,
                &title,
                &ids,
                height - (ui.next_widget_position().y - top),
                record,
            )
        {
            selection = None;
        }
    }
    ui.data_mut(|d| {
        if let Some(k) = selection {
            d.insert_temp(key, k);
        } else {
            d.remove::<Selection>(key);
        }
    });
}

#[test]
fn heatmap_counts_visible_repeated_ranges_once_each_day_and_lists_unscheduled() {
    let mut db = Collection::new("Events");
    let day = db.add_property("Event", PropertyKind::Date);
    let mut pages = SharedMap::default();
    let [a, b, c, hidden] = ["A", "B", "C", "D"].map(|name| db.add_record(&mut pages, name));
    let leap = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
    let mut range = Schedule::new(leap.pred_opt().unwrap());
    range.repeat = Frequency::Daily;
    range.end = Some(leap.succ_opt().unwrap());
    range.until = Some(leap);
    db.records
        .get_mut(&a)
        .unwrap()
        .insert(day, Value::Schedule(range));
    for id in [b, hidden] {
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(day, Value::Date(leap));
    }
    let values = ComputedValues::default();
    let report = Report::new(&db, &values, Visual::default());
    let year = Year::new(&report, &[a, b, c], day, 2024);
    assert_eq!(year.records(leap), [b, a]);
    assert_eq!(year.records(leap.succ_opt().unwrap()), [a]);
    assert!(year.records(leap + chrono::Days::new(3)).is_empty());
    assert_eq!(year.unscheduled, [c]);
}
