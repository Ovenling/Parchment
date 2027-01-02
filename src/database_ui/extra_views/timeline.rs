use super::*;
use crate::database::{Frequency, Schedule};
mod links;
use links::Links;

#[derive(Clone, Copy, PartialEq)]
enum Gesture {
    Move,
    Start,
    End,
}

impl Gesture {
    fn proposed(self, value: &Value, target: NaiveDate, grabbed: NaiveDate) -> Option<Value> {
        match self {
            Self::Move => value.moved_to(value.date()?.checked_add_signed(target - grabbed)?),
            Self::End => value.with_end(target),
            Self::Start => {
                let mut s = value.schedule()?;
                s.end = Some(s.end.unwrap_or(s.start));
                s.start = target;
                s.dismissed = None;
                s.snooze = None;
                s.valid().then(|| s.value())
            }
        }
    }
}

// Day ranges are inclusive. Clip at viewport edges without changing the actual
// start or finish, and show a grip only for an endpoint that is on screen.
fn span(track: Rect, days: &[NaiveDate], start: NaiveDate, end: NaiveDate) -> Option<Rect> {
    let first = *days.first()?;
    let last = *days.last()?;
    if end < first || start > last || end < start {
        return None;
    }
    let edge = |day: NaiveDate| day_rect(track, (day - first).num_days() as usize, days.len());
    let mut bar = edge(start.max(first))
        .union(edge(end.min(last)))
        .shrink2(vec2(0.0, 8.0));
    if start >= first {
        bar.min.x += 3.0;
    }
    if end <= last {
        bar.max.x -= 3.0;
    }
    bar.is_positive().then_some(bar)
}

/// Restrict expansion to the displayed days, even for an unbounded daily
/// series. Each track pixel belongs to at most one occurrence. The original
/// interval retains its handles when another occurrence overlaps it.
fn repeats(dates: &[NaiveDate], schedule: Schedule) -> Vec<(NaiveDate, NaiveDate, NaiveDate)> {
    let mut visible = Vec::new();
    if schedule.repeat == Frequency::Once {
        return visible;
    }
    let end = schedule.end.unwrap_or(schedule.start);
    for &day in dates {
        if day <= end {
            continue;
        }
        if let Some(start) = schedule.latest(day)
            && day - start <= end - schedule.start
        {
            if let Some((last, _, through)) = visible.last_mut()
                && *last == start
            {
                *through = day;
            } else {
                visible.push((start, day, day));
            }
        }
    }
    visible
}

fn day_count(width: f32) -> usize {
    [14, 7, 5, 3, 2]
        .into_iter()
        .find(|n| width >= *n as f32 * 52.0)
        .unwrap_or(1)
}

fn day_rect(track: Rect, index: usize, count: usize) -> Rect {
    let width = track.width() / count as f32;
    Rect::from_min_size(
        track.min + vec2(index as f32 * width, 0.0),
        vec2(width, track.height()),
    )
}

pub(super) fn timeline_dates(start: NaiveDate, count: usize) -> Vec<NaiveDate> {
    (0..count)
        .filter_map(|i| start.checked_add_days(Days::new(i as u64)))
        .collect()
}

fn date_range(ui: &mut Ui, start: &mut NaiveDate, count: usize, today: NaiveDate) {
    let delta = Days::new(count as u64);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (date, icon, hint) in [
            (
                start.checked_sub_days(delta),
                Icon::ChevronLeft,
                "Previous dates",
            ),
            (
                start.checked_add_days(delta),
                Icon::ChevronRight,
                "Next dates",
            ),
        ] {
            if crate::dialog::icon_button(ui, icon, hint, date.is_some()).clicked()
                && let Some(date) = date
            {
                *start = date;
            }
        }
        if ui.button("Today").clicked() {
            *start = today;
        }
        ui.add_space(5.0);
        let end = start
            .checked_add_days(Days::new(count as u64 - 1))
            .unwrap_or(NaiveDate::MAX);
        let range = if end == *start {
            start.format("%b %-d, %Y").to_string()
        } else if start.year() != end.year() {
            format!(
                "{} – {}",
                start.format("%b %-d, %Y"),
                end.format("%b %-d, %Y")
            )
        } else {
            format!("{} – {}", start.format("%b %-d"), end.format("%b %-d, %Y"))
        };
        ui.add(Label::new(RichText::new(&range).font(bold(14.0))).truncate())
            .on_hover_text(range);
    });
}

struct Axis<'a> {
    dates: &'a [NaiveDate],
    today: NaiveDate,
    start: NaiveDate,
    field: &'a Property,
    view: &'a View,
    add: Option<Option<NaiveDate>>,
    edit: Option<(Id, Option<Value>)>,
    links: Links,
    shown: &'a [Id],
}

impl Axis<'_> {
    fn can_set(&self, date: NaiveDate) -> bool {
        self.view.accepts_calendar_date(date)
    }

    fn heading(&mut self, ui: &Ui, track: Rect) {
        for (i, &date) in self.dates.iter().enumerate() {
            let cell = day_rect(track, i, self.dates.len());
            let allowed = self.can_set(date);
            let response = ui.interact(
                cell,
                ui.make_persistent_id(("new-on", date)),
                if allowed {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let label = format!("Add record on {}", date.format("%A, %B %-d, %Y"));
            if allowed {
                if response
                    .clone()
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .accessible_name(&label)
                    .on_hover_text(label)
                    .clicked()
                {
                    self.add = Some(Some(date));
                }
            } else {
                response
                    .clone()
                    .on_hover_text("This date is excluded by the view’s filters.");
            }
            let color = if date == self.today {
                theme::palette().accent
            } else {
                theme::palette().muted
            };
            if allowed && (response.hovered() || response.has_focus()) {
                ui.painter()
                    .rect_filled(cell.shrink(2.0), 5, theme::palette().hover);
            }
            let center = cell.center();
            ui.painter().text(
                center - vec2(0.0, 9.0),
                Align2::CENTER_CENTER,
                date.format("%a"),
                FontId::proportional(12.0),
                color,
            );
            ui.painter().text(
                center + vec2(0.0, 8.0),
                Align2::CENTER_CENTER,
                date.day(),
                bold(14.0),
                color,
            );
        }
    }

    fn grid(&self, ui: &Ui, track: Rect) {
        for (i, &date) in self.dates.iter().enumerate() {
            let slot = day_rect(track, i, self.dates.len());
            // Keep the previous row's horizontal divider visible.
            let mut fill = slot;
            fill.min.y += 1.0;
            if date == self.today {
                ui.painter().rect_filled(fill, 0, theme::palette().tint);
            } else if date.weekday().number_from_monday() > 5 {
                ui.painter()
                    .rect_filled(fill, 0, theme::palette().inspector);
            }
            ui.painter().vline(
                slot.left(),
                slot.y_range(),
                Stroke::new(1.0, theme::palette().line),
            );
        }
    }

    fn row(
        &mut self,
        ui: &Ui,
        track: Rect,
        page: Id,
        records: &Records<'_>,
        record: &mut RecordSelection,
    ) {
        self.grid(ui, track);
        let values = &records.db.records[&page];
        let title = records.pages[&page].display_title();
        let position = |pos: egui::Pos2| {
            self.dates
                .iter()
                .copied()
                .enumerate()
                .find(|(i, _)| day_rect(track, *i, self.dates.len()).contains(pos))
        };
        let Some((value, schedule)) = values
            .get(&self.field.id)
            .and_then(|v| Some((v, v.schedule()?)))
        else {
            let response = ui
                .interact(
                    track,
                    ui.make_persistent_id(("schedule", page)),
                    Sense::click(),
                )
                .accessible_name(format!("Schedule {title}"));
            let destination = if let Some(pointer) = response
                .interact_pointer_pos()
                .or_else(|| response.hover_pos())
            {
                position(pointer).filter(|(_, day)| self.can_set(*day))
            } else if response.has_focus() {
                self.dates
                    .iter()
                    .copied()
                    .enumerate()
                    .find(|(_, day)| self.can_set(*day))
            } else {
                None
            };
            if let Some((index, date)) = destination {
                let rect = day_rect(track, index, self.dates.len()).shrink(4.0);
                ui.painter().rect_filled(rect, 6, theme::palette().tint);
                theme::icon(ui, Icon::Plus, 16.0)
                    .tint(theme::palette().accent)
                    .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(16.0)));
                if response
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!("Schedule on {}", date.format("%b %-d")))
                    .clicked()
                {
                    self.edit = Some((page, Some(Value::Date(date))));
                }
            }
            return;
        };
        let date = schedule.start;
        let end = schedule.end.unwrap_or(date);
        let choice = self
            .view
            .group_by
            .and_then(|id| selected_choice(records.db.property(id)?, values.get(&id)));
        let (color, fill) = choice_colors(choice);
        let occurrences = repeats(self.dates, schedule);
        for &(start, first, last) in &occurrences {
            let Some(rect) = span(track, self.dates, first, last) else {
                continue;
            };
            let response = ui
                .interact(
                    rect,
                    ui.make_persistent_id(("repeat", page, start)),
                    Sense::click(),
                )
                .accessible_name(format!("{title} · repeats on {start}"))
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "{title} · {start}\n{}\nOpen the record to edit the series.",
                    schedule.label()
                ));
            let edge = if response.hovered() || response.has_focus() {
                theme::palette().accent
            } else {
                color.gamma_multiply(0.52)
            };
            ui.painter().rect(
                rect,
                6,
                fill.linear_multiply(0.64),
                Stroke::new(1.0, edge),
                StrokeKind::Inside,
            );
            let center = rect.center();
            theme::icon(ui, Icon::Glyph("repeat"), 13.0)
                .tint(color)
                .paint_at(
                    ui,
                    Rect::from_center_size(center - vec2(11.0, 0.0), Vec2::splat(13.0)),
                );
            ui.painter().text(
                center + vec2(8.0, 0.0),
                Align2::CENTER_CENTER,
                start.day(),
                bold(12.0),
                color,
            );
            record.activate(&response, page);
        }
        let Some(rect) = span(track, self.dates, date, end) else {
            if !occurrences.is_empty() {
                return;
            }
            let earlier = end < self.dates[0];
            let mut target = track.shrink(5.0);
            let width = target.width().min(78.0);
            if earlier {
                target.set_width(width);
            } else {
                target.min.x = target.right() - width;
            }
            let response = ui
                .interact(
                    target,
                    ui.make_persistent_id(("reveal-date", page)),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .accessible_name(format!("Show {title} on {date}"))
                .on_hover_text(format!("Show {}", date.format("%b %-d, %Y")));
            if response.clicked() {
                self.start = date;
                ui.ctx().request_repaint();
            }
            if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(target, 5, theme::palette().hover);
            }
            let icon = if earlier {
                Icon::ChevronLeft
            } else {
                Icon::ChevronRight
            };
            let center = if earlier {
                target.left_center() + vec2(7.0, 0.0)
            } else {
                target.right_center() - vec2(7.0, 0.0)
            };
            theme::icon(ui, icon, 14.0)
                .tint(theme::palette().muted)
                .paint_at(ui, Rect::from_center_size(center, Vec2::splat(14.0)));
            small(
                ui,
                target.shrink2(vec2(16.0, 0.0)),
                &date.format("%b %-d").to_string(),
            );
            return;
        };
        let mut center = rect;
        let mut handle = None;
        let arrange = can_arrange(ui);
        for (gesture, show, side, hint) in [
            (
                Gesture::Start,
                date >= self.dates[0],
                "start",
                "Drag to change start",
            ),
            (
                Gesture::End,
                end <= *self.dates.last().unwrap(),
                "end",
                "Drag to change end",
            ),
        ] {
            if !show || !arrange {
                continue;
            }
            let size = (rect.width() * 0.22).min(9.0);
            let mut edge = rect;
            if gesture == Gesture::Start {
                edge.max.x = edge.left() + size;
                center.min.x += size;
            } else {
                edge.min.x = edge.right() - size;
                center.max.x -= size;
            }
            let response = ui
                .interact(edge, ui.make_persistent_id((side, page)), Sense::drag())
                .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal)
                .on_hover_text(hint);
            if response.dragged_by(PointerButton::Primary)
                || response.drag_stopped_by(PointerButton::Primary)
            {
                handle = Some((gesture, response));
            }
        }
        let details = value.display(&[]);
        let response = ui
            .interact(
                center,
                ui.make_persistent_id(("milestone", page)),
                if arrange {
                    Sense::click_and_drag()
                } else {
                    Sense::click()
                },
            )
            .accessible_name(format!("{title} · {details}"))
            .on_hover_cursor(if arrange {
                CursorIcon::Grab
            } else {
                CursorIcon::PointingHand
            })
            .on_hover_ui(|ui| {
                ui.label(format!("{title} · {details}"));
                if arrange {
                    ui.weak("Drag to move, or drag an edge to resize");
                }
                self.links.details(ui, records, self.field.id, page);
            });
        let active =
            response.has_focus() || record.current == Some(page) || ui.rect_contains_pointer(rect);
        let border = if active {
            theme::palette().accent
        } else {
            color.gamma_multiply(0.45)
        };
        ui.painter()
            .rect(rect, 6, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        for (side, enabled) in [
            (rect.left() + 4.0, date >= self.dates[0]),
            (rect.right() - 4.0, end <= *self.dates.last().unwrap()),
        ] {
            if enabled && arrange {
                ui.painter().vline(
                    side,
                    rect.top() + 8.0..=rect.bottom() - 8.0,
                    Stroke::new(
                        1.5,
                        if active {
                            color
                        } else {
                            color.gamma_multiply(0.6)
                        },
                    ),
                );
            }
        }
        let label = if date == end {
            if center.width() > 52.0 {
                date.format("%b %-d").to_string()
            } else {
                date.format("%-d").to_string()
            }
        } else if center.width() > 136.0 {
            format!("{} – {}", date.format("%b %-d"), end.format("%b %-d"))
        } else {
            format!("{}d", (end - date).num_days() + 1)
        };
        ui.painter().with_clip_rect(center).text(
            center.center(),
            Align2::CENTER_CENTER,
            label,
            bold(12.0),
            color,
        );
        record.activate_with_menu(&response, page, |ui| {
            self.links.menu(ui, records, page, self.shown);
            if menu::action(ui, Icon::Eraser, "Clear date").clicked() {
                self.edit = Some((page, None));
                ui.close();
            }
        });
        self.links.bar(ui, page, rect, active);
        let (gesture, drag) = handle.unwrap_or((Gesture::Move, response));
        let released = drag.drag_stopped_by(PointerButton::Primary);
        if drag.drag_started_by(PointerButton::Primary) {
            let grab = ui
                .input(|i| i.pointer.press_origin())
                .and_then(position)
                .map_or(date, |(_, day)| day);
            ui.data_mut(|d| d.insert_temp(drag.id.with("grab"), grab));
        }
        if (drag.dragged_by(PointerButton::Primary) || released)
            && let Some((index, target)) = ui.ctx().pointer_interact_pos().and_then(position)
        {
            let grab = ui
                .data(|d| d.get_temp(drag.id.with("grab")))
                .unwrap_or(date);
            let proposal = gesture
                .proposed(value, target, grab)
                .filter(|v| v.date().is_some_and(|d| self.can_set(d)));
            let preview = proposal
                .as_ref()
                .and_then(|v| span(track, self.dates, v.date()?, v.end_date()?))
                .unwrap_or_else(|| day_rect(track, index, self.dates.len()).shrink(3.0));
            let tint = if proposal.is_some() {
                theme::palette().accent
            } else {
                theme::palette().danger
            };
            ui.ctx().set_cursor_icon(if proposal.is_none() {
                CursorIcon::NotAllowed
            } else if gesture == Gesture::Move {
                CursorIcon::Grabbing
            } else {
                CursorIcon::ResizeHorizontal
            });
            ui.painter().rect(
                preview,
                6,
                tint.linear_multiply(0.16),
                Stroke::new(2.0, tint),
                StrokeKind::Inside,
            );
            if released && let Some(value) = proposal {
                self.edit = Some((page, Some(value)));
            }
        }
    }
}

pub(in crate::database_ui) fn timeline(
    ui: &mut Ui,
    view: &View,
    db: &mut Collection,
    pages: &mut SharedMap<Page>,
    rows: ViewRows<'_>,
    height: f32,
    record: &mut RecordSelection,
) {
    let Some(field) = view
        .calendar_by
        .and_then(|id| db.property(id))
        .filter(|field| field.kind == PropertyKind::Date && !field.archived)
    else {
        missing_field(
            ui,
            view,
            db,
            pages,
            record,
            "Choose a Date property in View settings to schedule records.",
        );
        return;
    };
    let field_id = field.id;

    let width = ui.available_width();
    let split = (width * 0.36).clamp(118.0, 276.0).min(width * 0.55);
    let count = day_count(width - split);
    let today = Local::now().date_naive();
    let key = ui.make_persistent_id(("timeline", field_id));
    let mut start = ui.data(|d| d.get_temp::<NaiveDate>(key)).unwrap_or(today);
    let top = ui.next_widget_position().y;
    let dependency = ui
        .horizontal(|ui| {
            let link = links::control(ui, db, view);
            date_range(ui, &mut start, count, today);
            link
        })
        .inner;
    let field = db.property(field_id).unwrap();
    let records = Records::new(db, pages, view, rows.computed);
    let dates = timeline_dates(start, count);
    let mut axis = Axis {
        dates: &dates,
        today,
        start,
        field,
        view,
        add: None,
        edit: None,
        links: Links::new(dependency),
        shown: rows.ids,
    };
    let (header, _) = ui.allocate_exact_size(vec2(width, 41.0), Sense::hover());
    let mut track = header;
    track.min.x += split;
    let mut name = header.shrink(8.0);
    name.max.x = track.left() - 6.0;
    text(ui, name, &field.name, bold(14.0), theme::palette().muted);
    axis.heading(ui, track);
    ui.painter().hline(
        header.x_range(),
        header.bottom(),
        Stroke::new(1.0, theme::palette().line),
    );
    let (mut dated, undated): (Vec<_>, Vec<_>) = rows.ids.iter().copied().partition(|page| {
        db.records[page]
            .get(&field.id)
            .and_then(Value::date)
            .is_some()
    });
    let boundary = dated.len();
    dated.extend(&undated);
    let body = (height - (ui.next_widget_position().y - top)).max(44.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let sections = usize::from(!undated.is_empty());
        ScrollArea::vertical()
            .scroll_source(scroll_source(ui))
            .id_salt("timeline-rows")
            .max_height(body)
            .auto_shrink([false, true])
            .show_rows(ui, 44.0, dated.len() + sections + 1, |ui, visible| {
                for index in visible {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
                    if sections != 0 && index == boundary {
                        small(
                            ui,
                            rect.shrink(8.0),
                            &format!("Unscheduled · {}", undated.len()),
                        );
                        continue;
                    }
                    let offset = index - usize::from(index > boundary && sections != 0);
                    let Some(&page) = dated.get(offset) else {
                        let label = tools::NEW_RECORD;
                        let add = ui
                            .interact(rect, ui.make_persistent_id("add-timeline"), Sense::click())
                            .accessible_name(label)
                            .on_hover_cursor(CursorIcon::PointingHand);
                        if add.hovered() || add.has_focus() {
                            ui.painter()
                                .rect_filled(rect.shrink(1.0), 5, theme::palette().hover);
                        }
                        plus(ui, rect.shrink(8.0), label);
                        if add.clicked() {
                            axis.add = Some(None);
                        }
                        continue;
                    };
                    let mut title = rect;
                    title.set_width(split);
                    records.record_row(ui, title, page, field.id, record);
                    let mut track = rect;
                    track.min.x = title.right();
                    axis.row(ui, track, page, &records, record);
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom(),
                        Stroke::new(1.0, theme::palette().line),
                    );
                }
                axis.links.show(ui, &records, field.id);
            });
    });
    let Axis {
        start,
        edit,
        add,
        links,
        ..
    } = axis;
    links.apply(db);
    ui.data_mut(|d| d.insert_temp(key, start));
    if let Some((page, date)) = edit {
        store_value(db.records.get_mut(&page).unwrap(), field_id, date);
    }
    if let Some(date) = add {
        let id = db.add_record_in_view(pages, view);
        if let Some(date) = date {
            db.records
                .get_mut(&id)
                .unwrap()
                .insert(field_id, Value::Date(date));
        }
        record.open = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2};

    #[test]
    fn repeats_cover_visible_days_only_and_respect_the_end_of_the_series() {
        let first = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let dates = timeline_dates(first, 24);
        let mut s = Schedule::new(first);
        s.repeat = Frequency::Weekly;
        s.end = Some(dates[2]);
        s.until = Some(dates[14]);
        assert_eq!(
            repeats(&dates[8..], s),
            vec![
                (dates[7], dates[8], dates[9]),
                (dates[14], dates[14], dates[16]),
            ]
        );
        s.repeat = Frequency::Daily;
        assert_eq!(
            repeats(&dates[..5], s),
            vec![
                (dates[3], dates[3], dates[3]),
                (dates[4], dates[4], dates[4]),
            ]
        );
    }

    #[test]
    fn clipping_and_resizing_ranges_keep_dates_and_grab_offset() {
        let day = NaiveDate::from_ymd_opt(2028, 2, 27).unwrap();
        let dates = timeline_dates(day, 7);
        let track = Rect::from_min_size(Pos2::ZERO, vec2(420.0, 44.0));
        let first = day.pred_opt().unwrap();
        let last = dates[6].succ_opt().unwrap();
        assert_eq!(
            span(track, &dates, first, dates[2]).unwrap().left(),
            track.left()
        );
        assert_eq!(
            span(track, &dates, dates[5], last).unwrap().right(),
            track.right()
        );
        assert_eq!(span(track, &dates, last, last), None);
        let range = Value::Date(day).with_end(dates[2]).unwrap();
        let moved = Gesture::Move.proposed(&range, dates[3], dates[1]).unwrap();
        assert_eq!(moved.date(), Some(dates[2]));
        assert_eq!(moved.end_date(), Some(dates[4]));
        assert!(Gesture::Start.proposed(&range, dates[4], day).is_none());
        assert!(Gesture::End.proposed(&moved, dates[0], day).is_none());
        let extended = Gesture::Start.proposed(&range, first, day).unwrap();
        assert_eq!(extended.date(), Some(first));
        assert_eq!(extended.end_date(), Some(dates[2]));
    }

    #[test]
    fn drag_a_duration_and_a_dependency_only_commit_on_release() {
        let mut db = Collection::new("Tasks");
        let date = db.add_property("Date", PropertyKind::Date);
        let relation = db.add_relation("Depends on", db.id);
        let mut pages = SharedMap::default();
        let [a, b] = ["First", "Second"].map(|name| db.add_record(&mut pages, name));
        let day = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let dates = timeline_dates(day, 7);
        let view = db.views[0].clone();
        db.records
            .get_mut(&a)
            .unwrap()
            .insert(date, Value::Date(day));
        db.records
            .get_mut(&b)
            .unwrap()
            .insert(date, Value::Date(dates[4]));
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let computed = ComputedValues::default();
                    let records = Records::new(&db, &pages, &view, &computed);
                    let mut axis = Axis {
                        dates: &dates,
                        today: day,
                        start: day,
                        field: db.property(date).unwrap(),
                        view: &view,
                        add: None,
                        edit: None,
                        links: Links::new(Some(relation)),
                        shown: &[a, b],
                    };
                    for (i, id) in [a, b].into_iter().enumerate() {
                        let track = Rect::from_min_size(
                            pos2(8.0, 8.0 + i as f32 * 44.0),
                            vec2(420.0, 44.0),
                        );
                        axis.row(ui, track, id, &records, &mut RecordSelection::default());
                    }
                    axis.links.show(ui, &records, date);
                    let Axis { links, edit, .. } = axis;
                    links.apply(&mut db);
                    if let Some((page, value)) = edit {
                        store_value(db.records.get_mut(&page).unwrap(), date, value);
                    }
                },
            )
            .drop_without_applying_deltas();
            (
                db.records[&a][&date].end_date(),
                db.records[&b].get(&relation).cloned(),
            )
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        };
        frame(vec![]);
        let edge = pos2(61.0, 30.0);
        let target = pos2(155.0, 30.0);
        frame(vec![Event::PointerMoved(edge), pointer(edge, true)]);
        assert_eq!(frame(vec![Event::PointerMoved(target)]).0, Some(day));
        assert_eq!(frame(vec![pointer(target, false)]).0, Some(dates[2]));
        frame(vec![]);
        let port = pos2(174.0, 44.0);
        let next = pos2(275.0, 74.0);
        frame(vec![Event::PointerMoved(port), pointer(port, true)]);
        assert_eq!(frame(vec![Event::PointerMoved(next)]).1, None);
        assert_eq!(
            frame(vec![pointer(next, false)]).1,
            Some(Value::Relation(vec![a]))
        );
    }
}
