use super::*;
use crate::database::{CalendarPeriod, Schedule};
use chrono::{Datelike, Days, Local, Months, NaiveDate};
use egui::{Align2, FontId, Pos2, Rect, Sense};

fn tint(data: &Data<'_>, id: Id) -> Color32 {
    data.view
        .group_by
        .and_then(|p| records::choice(data, id, p))
        .map_or(theme::palette().accent, |c| {
            database_ui::choice_colors(Some(c)).0
        })
}

fn shift(day: NaiveDate, period: CalendarPeriod, next: bool) -> Option<NaiveDate> {
    match period {
        CalendarPeriod::Month if next => day.checked_add_months(Months::new(1)),
        CalendarPeriod::Month => day.checked_sub_months(Months::new(1)),
        p => {
            let days = Days::new(if p == CalendarPeriod::Day { 1 } else { 7 });
            if next {
                day.checked_add_days(days)
            } else {
                day.checked_sub_days(days)
            }
        }
    }
}

fn range(day: NaiveDate, period: CalendarPeriod) -> Vec<NaiveDate> {
    let offset = match period {
        CalendarPeriod::Month => day.with_day(1).unwrap_or(day),
        _ => day,
    };
    let first = if period == CalendarPeriod::Day {
        offset
    } else {
        offset
            .checked_sub_days(Days::new(offset.weekday().num_days_from_monday() as u64))
            .unwrap_or(offset)
    };
    let size = match period {
        CalendarPeriod::Day => 1,
        CalendarPeriod::Week => 7,
        CalendarPeriod::Month => {
            let end = offset.checked_add_months(Months::new(1));
            let days = end.map_or(31, |d| (d - first).num_days() as u64);
            days.div_ceil(7) * 7
        }
    };
    (0..size)
        .filter_map(|i| first.checked_add_days(Days::new(i)))
        .collect()
}

fn calendar(
    ui: &mut Ui,
    data: &Data<'_>,
    days: &[NaiveDate],
    current: &mut NaiveDate,
    items: &[(Id, Schedule)],
) {
    let width = ui.available_width() / 7.;
    let h = if theme::touch(ui.ctx()) { 36. } else { 29. };
    let (grid, _) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            19. + h * days.len().div_ceil(7) as f32,
        ),
        Sense::hover(),
    );
    let font = FontId::proportional(12.5);
    for (i, name) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
        let pos = grid.min + vec2((i as f32 + 0.5) * width, 8.);
        ui.painter().text(
            pos,
            Align2::CENTER_CENTER,
            name,
            font.clone(),
            theme::palette().muted,
        );
    }
    let today = Local::now().date_naive();
    for (i, &day) in days.iter().enumerate() {
        let min = grid.min + vec2((i % 7) as f32 * width, 19. + (i / 7) as f32 * h);
        let cell = Rect::from_min_size(min, vec2(width, h)).shrink(1.);
        let matching = items.iter().filter(|(_, s)| s.on(day)).take(3);
        let color = if day == today {
            theme::palette().accent
        } else if day.month() == current.month() {
            theme::palette().ink
        } else {
            theme::palette().muted
        };
        let r = ui
            .interact(cell, ui.make_persistent_id(day), Sense::click())
            .accessible_name(day.to_string())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.clicked() {
            *current = day;
            ui.ctx().request_repaint();
        }
        if r.hovered() || r.has_focus() || *current == day {
            ui.painter().rect_filled(
                cell,
                5,
                if *current == day {
                    theme::palette().tint
                } else {
                    theme::palette().hover
                },
            );
        }
        ui.painter().text(
            cell.center() - vec2(0., 2.5),
            Align2::CENTER_CENTER,
            day.day(),
            font.clone(),
            color,
        );
        let dots = matching.map(|(id, _)| tint(data, *id)).collect::<Vec<_>>();
        for (k, fg) in dots.iter().enumerate() {
            let x = (k as f32 - (dots.len() as f32 - 1.) / 2.) * 5.;
            ui.painter()
                .circle_filled(cell.center_bottom() + vec2(x, -3.5), 1.8, *fg);
        }
    }
}

fn timeline(
    ui: &mut Ui,
    data: &Data<'_>,
    days: &[NaiveDate],
    items: &[(Id, Schedule)],
    n: usize,
    actions: &mut Vec<Action>,
) {
    let title = (ui.available_width() * 0.44).min(180.);
    let width = (ui.available_width() - title - ui.spacing().item_spacing.x).max(1.);
    let size = width / days.len() as f32;
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
    let start = header.right() - width;
    for (i, day) in days.iter().enumerate() {
        let point = Pos2::new(start + size * (i as f32 + 0.5), header.center().y);
        ui.painter().text(
            point,
            Align2::CENTER_CENTER,
            day.day(),
            FontId::proportional(12.),
            theme::palette().muted,
        );
    }
    let mut seen = 0;
    for &(id, s) in items {
        if !days.iter().any(|&day| s.on(day)) {
            continue;
        }
        seen += 1;
        if seen > n {
            continue;
        }
        ui.horizontal(|ui| {
            page_link(ui, data.w, id, title, actions);
            let (track, response) = ui.allocate_exact_size(vec2(width, 22.), Sense::click());
            let color = tint(data, id);
            ui.painter().rect_filled(track, 4, theme::palette().control);
            for (i, &day) in days.iter().enumerate() {
                let rect =
                    Rect::from_min_size(track.min + vec2(i as f32 * size, 2.), vec2(size, 18.));
                if s.on(day) {
                    ui.painter().rect_filled(rect, 3, color);
                } else if i > 0 {
                    ui.painter()
                        .vline(rect.left(), rect.y_range(), (1., theme::palette().line));
                }
            }
            activate(
                response.accessible_name(s.label()).on_hover_text(s.label()),
                id,
                actions,
            );
        });
    }
    if seen == 0 {
        ui.weak("No records this week");
    } else if seen > n {
        ui.weak(format!("{n} of {seen} records this week"));
    }
}

pub(super) fn show(
    ui: &mut Ui,
    data: &Data<'_>,
    spec: &Spec,
    n: usize,
    actions: &mut Vec<Action>,
) -> Result<()> {
    let field = data.view.calendar_by.context("Missing date property")?;
    let items = data
        .ids
        .iter()
        .filter_map(|&id| Some((id, data.value(id, field)?.schedule()?)))
        .collect::<Vec<_>>();
    let today = Local::now().date_naive();
    let first = spec
        .query
        .as_deref()
        .map(str::parse::<NaiveDate>)
        .transpose()
        .context("Use YYYY-MM-DD for a calendar date")?
        .unwrap_or_else(|| {
            items
                .iter()
                .map(|(_, s)| if s.on(today) { today } else { s.start })
                .min_by_key(|d| (*d - today).num_days().unsigned_abs())
                .unwrap_or(today)
        });
    let time = data.view.layout == Layout::Timeline;
    let period = if time {
        CalendarPeriod::Week
    } else {
        data.view.period
    };
    let key = ui.make_persistent_id(("show-day", field, &spec.query));
    let mut day = ui.data(|d| d.get_temp::<NaiveDate>(key)).unwrap_or(first);
    ui.horizontal(|ui| {
        let prev = shift(day, period, false);
        let next = shift(day, period, true);
        if crate::dialog::icon_button(ui, theme::Icon::ChevronLeft, "Earlier", prev.is_some())
            .clicked()
            && let Some(d) = prev
        {
            day = d
        }
        let label = match period {
            CalendarPeriod::Month => day.format("%B %Y").to_string(),
            CalendarPeriod::Day => day.format("%b %-d, %Y").to_string(),
            CalendarPeriod::Week => {
                let week = range(day, period);
                format!(
                    "{} – {}",
                    week[0].format("%b %-d"),
                    week.last().unwrap().format("%b %-d")
                )
            }
        };
        if ui
            .add_sized(
                [(ui.available_width() - 46.).max(24.), 26.],
                Button::new(label).frame_when_inactive(false).truncate(),
            )
            .on_hover_text("Today")
            .clicked()
        {
            day = today;
        }
        if crate::dialog::icon_button(ui, theme::Icon::ChevronRight, "Later", next.is_some())
            .clicked()
            && let Some(d) = next
        {
            day = d
        }
    });
    let days = range(day, period);
    if time {
        timeline(ui, data, &days, &items, n, actions);
    } else {
        if period != CalendarPeriod::Day {
            calendar(ui, data, &days, &mut day, &items)
        }
        let active = items.iter().filter(|(_, s)| s.on(day)).collect::<Vec<_>>();
        ui.label(
            RichText::new(format!("{}  ·  {}", day.format("%a, %b %-d"), active.len()))
                .size(12.5)
                .color(theme::palette().muted),
        );
        for &(id, s) in active.into_iter().take(n) {
            ui.horizontal(|ui| {
                let stamp = s
                    .time
                    .map_or_else(|| "All day".into(), |t| t.format("%H:%M").to_string());
                text(ui, &stamp, 58., tint(data, id));
                page_link(ui, data.w, id, ui.available_width(), actions);
            });
        }
    }
    ui.data_mut(|d| d.insert_temp(key, day));
    let unscheduled = data.ids.len() - items.len();
    if unscheduled > 0 {
        ui.collapsing(format!("Unscheduled · {unscheduled}"), |ui| {
            for &id in data
                .ids
                .iter()
                .filter(|&&id| data.value(id, field).is_none())
                .take(n)
            {
                page_link(ui, data.w, id, ui.available_width(), actions);
            }
        });
    }
    Ok(())
}
