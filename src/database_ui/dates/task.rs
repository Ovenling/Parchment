//! Explicit drafts keep partial dates and times editable until Apply.
use super::*;
use crate::database_ui::settings::switch;
use chrono::{Months, NaiveDateTime, TimeDelta};
use egui::{Layout, vec2};

pub(crate) fn month_picker(
    ui: &mut Ui,
    month: &mut NaiveDate,
    selected: Option<NaiveDate>,
) -> Option<NaiveDate> {
    let first = month.with_day(1).unwrap();
    let today = Local::now().date_naive();
    let mut choice = None;
    Frame::new()
        .fill(theme::palette().paper)
        .corner_radius(8)
        .inner_margin(6)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(2., 2.);
            ui.horizontal(|ui| {
                ui.add_space(5.);
                dialog::section(ui, &first.format("%B %Y").to_string());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (date, arrow, name) in [
                        (
                            first.checked_add_months(Months::new(1)),
                            Icon::ChevronRight,
                            "Next month",
                        ),
                        (
                            first.checked_sub_months(Months::new(1)),
                            Icon::ChevronLeft,
                            "Previous month",
                        ),
                    ] {
                        if dialog::icon_button(ui, arrow, name, date.is_some()).clicked()
                            && let Some(date) = date
                        {
                            *month = date;
                        }
                    }
                });
            });
            ui.spacing_mut().button_padding = vec2(1., 1.);
            ui.spacing_mut().interact_size.y = 20.;
            let width = (ui.available_width() - 12.) / 7.;
            ui.horizontal(|ui| {
                for label in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
                    ui.add_sized(
                        [width, 20.],
                        Label::new(RichText::new(label).size(12.).color(theme::palette().muted))
                            .selectable(false),
                    );
                }
            });
            let offset = i64::from(first.weekday().num_days_from_monday());
            for week in 0..6 {
                ui.horizontal(|ui| {
                    for column in 0..7 {
                        let delta = TimeDelta::days(week * 7 + column - offset);
                        let Some(date) = first.checked_add_signed(delta) else {
                            ui.allocate_space(vec2(width, 26.));
                            continue;
                        };
                        let active = Some(date) == selected;
                        let color = if active {
                            theme::palette().on_primary
                        } else if date == today {
                            theme::palette().accent
                        } else if date.month() != first.month() {
                            theme::palette().muted.gamma_multiply(0.65)
                        } else {
                            theme::palette().ink
                        };
                        let mut button = Button::new(
                            RichText::new(date.day().to_string()).size(14.).color(color),
                        )
                        .frame_when_inactive(active);
                        if active {
                            button = button.fill(theme::palette().primary);
                        }
                        if ui
                            .add_sized([width, 26.], button)
                            .accessible_name(date.to_string())
                            .clicked()
                        {
                            choice = Some(date);
                        }
                    }
                });
            }
        });
    choice
}

impl Draft {
    pub(super) fn show_task(&mut self, ui: &mut Ui) {
        let screen = ui.ctx().content_rect();
        ui.set_width((screen.width() - 44.).clamp(252., 320.));
        ui.spacing_mut().item_spacing.y = 5.;
        ui.horizontal(|ui| {
            ui.add(
                theme::icon(ui, Icon::Glyph("calendar-clock"), 17.).tint(theme::palette().accent),
            );
            ui.label(RichText::new("Task schedule").font(bold(16.)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if dialog::icon_button(ui, Icon::X, "Close schedule", true).clicked() {
                    ui.close();
                }
            });
        });
        // In compact capture the action row must always remain reachable.
        ScrollArea::vertical()
            .id_salt("task-fields")
            .max_height((screen.height() - 152.).clamp(65., 490.))
            .auto_shrink([false, true])
            .show(ui, |ui| self.task_fields(ui, Local::now().date_naive()));
    }

    fn task_fields(&mut self, ui: &mut Ui, today: NaiveDate) {
        let current = day(&self.start);
        let mut selected = current;
        dialog::segmented(
            ui,
            &mut selected,
            &[
                (Some(today), "Today", None),
                (today.succ_opt(), "Tomorrow", None),
                (today.checked_add_days(Days::new(7)), "Next week", None),
            ],
        );
        if selected != current
            && let Some(date) = selected
        {
            self.select_start(date);
        }
        ui.add_space(2.);
        row(ui, Icon::Calendar, "Date", |ui| {
            let edited = input(ui, &mut self.start, "Start", "YYYY-MM-DD");
            if edited
                && self.calendar.is_some()
                && let Some(date) = day(&self.start)
            {
                self.calendar = Some(date);
            }
            let expanded = self.calendar.is_some();
            let arrow = if expanded {
                Icon::Glyph("chevron-up")
            } else {
                Icon::ChevronDown
            };
            let name = if expanded {
                "Hide calendar"
            } else {
                "Show calendar"
            };
            let button = Button::image(theme::icon(ui, arrow, 15.).tint(if expanded {
                theme::palette().accent
            } else {
                theme::palette().muted
            }))
            .selected(expanded);
            if ui
                .add_sized([34., 30.], button)
                .accessible_name(name)
                .on_hover_text(name)
                .clicked()
            {
                self.calendar = (!expanded).then(|| day(&self.start).unwrap_or(today));
            }
        });
        if let Some(month) = &mut self.calendar
            && let Some(date) = month_picker(ui, month, day(&self.start))
        {
            self.select_start(date);
        }
        row(ui, Icon::Glyph("clock"), "Time", |ui| {
            if self.with_time {
                input(ui, &mut self.time, "Start time", "HH:MM");
            } else {
                inactive(ui, "All day");
            }
            if switch(ui, "Add time", self.with_time).clicked() {
                self.with_time = !self.with_time;
            }
        });
        ui.separator();
        row(ui, Icon::Glyph("repeat"), "Repeat", |ui| {
            self.repeat_menu(ui, ui.available_width());
        });
        if self.repeat != Frequency::Once {
            row(ui, Icon::Glyph("calendar-range"), "Ends on", |ui| {
                if self.limit {
                    input(ui, &mut self.until, "Last repeat date", "YYYY-MM-DD");
                } else {
                    inactive(ui, "No end date");
                }
                if switch(ui, "Limit repeats", self.limit).clicked() {
                    self.limit = !self.limit;
                    if self.limit && self.until.is_empty() {
                        self.until.clone_from(&self.start);
                    }
                }
            });
        }
        let bell = if self.reminder.is_some() {
            "bell-ring"
        } else {
            "bell-off"
        };
        row(ui, Icon::Glyph(bell), "Notify", |ui| {
            self.notify_menu(ui, ui.available_width(), "None");
        });
    }

    pub(super) fn task_summary(&self, ui: &mut Ui, reminder: Option<Schedule>) {
        let text = if let Some(schedule) = reminder {
            RichText::new(summary(schedule, Local::now().naive_local()))
                .color(theme::palette().muted)
        } else {
            let issue = if day(&self.start).is_none() {
                "Enter a date in YYYY-MM-DD format."
            } else if self.with_time && time(&self.time).is_none() {
                "Enter a time in HH:MM format."
            } else if self.limit && day(&self.until).is_none() {
                "Enter the last repeat date as YYYY-MM-DD."
            } else {
                "The end date must be on or after the start."
            };
            RichText::new(issue).color(theme::palette().danger)
        };
        ui.add(Label::new(text.size(13.)).wrap().selectable(false));
    }
}

fn summary(schedule: Schedule, now: NaiveDateTime) -> String {
    if schedule.remind_minutes.is_none() {
        let date = schedule.latest(now.date()).unwrap_or(schedule.start);
        let format = if now.year() == date.year() {
            "%a, %b %-d"
        } else {
            "%a, %b %-d %Y"
        };
        let when = schedule
            .time
            .map_or_else(|| " · All day".to_owned(), |t| format!(" at {}", clock(t)));
        return format!("{}{when} · No notifications", date.format(format));
    }
    let Some((_, when)) = schedule.next_alert(now) else {
        return "No remaining reminders".into();
    };
    let format = if now.year() == when.year() {
        "%a, %b %-d at %H:%M"
    } else {
        "%a, %b %-d %Y at %H:%M"
    };
    format!("{} · Local time", when.format(format))
}

fn row(ui: &mut Ui, icon: Icon, label: &str, controls: impl FnOnce(&mut Ui)) {
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 111.).max(142.);
            let left = ui.available_width() - width - ui.spacing().item_spacing.x;
            ui.allocate_ui_with_layout(
                vec2(left, 30.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(left);
                    ui.add(theme::icon(ui, icon, 16.).tint(theme::palette().muted));
                    ui.add(
                        Label::new(RichText::new(label).size(14.))
                            .selectable(false)
                            .truncate(),
                    );
                },
            );
            controls(ui);
        });
    });
}

fn input(ui: &mut Ui, text: &mut String, label: &str, hint: &str) -> bool {
    let width = ui.available_width() - 34. - ui.spacing().item_spacing.x;
    let edit = ui
        .add_sized([width, 30.], TextEdit::singleline(text).hint_text(hint))
        .accessible_name(label);
    remember_local_undo(ui, &edit);
    edit.changed()
}

fn inactive(ui: &mut Ui, text: &str) {
    let width = ui.available_width() - 34. - ui.spacing().item_spacing.x;
    ui.allocate_ui_with_layout(
        vec2(width, 30.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.add_space(6.);
            ui.label(RichText::new(text).size(14.).color(theme::palette().muted));
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_schedules_keep_their_date_time_and_recurrence_without_an_alert() {
        let start = day("2026-12-13").unwrap();
        let now = start.and_hms_opt(8, 0, 0).unwrap();
        let all_day = Schedule::new(start);
        assert_eq!(
            summary(all_day, now),
            "Sun, Dec 13 · All day · No notifications"
        );
        let saved = Draft::from(all_day)
            .schedule(Some(all_day))
            .unwrap()
            .value();
        assert_eq!(saved.schedule(), Some(all_day));
        let mut weekly = Schedule::at(now);
        weekly.repeat = Frequency::Weekly;
        weekly.until = day("2026-12-31");
        weekly.remind_minutes = Some(5);
        weekly.snooze = Some((start, now + TimeDelta::hours(1)));
        let mut draft = Draft::from(weekly);
        draft.reminder = None;
        let silent = draft.schedule(Some(weekly)).unwrap();
        assert_eq!(
            silent,
            Schedule {
                remind_minutes: None,
                snooze: None,
                ..weekly
            }
        );
        assert_eq!(silent.next_alert(now), None);
        assert_eq!(
            summary(silent, now + TimeDelta::days(7)),
            "Sun, Dec 20 at 08:00 · No notifications"
        );
        let mut reopened = Draft::from(silent);
        assert_eq!(reopened.reminder, None);
        reopened.reminder = Some(0);
        assert_eq!(
            reopened.schedule(Some(silent)).unwrap().next_alert(now),
            Some((start, now))
        );
    }

    #[test]
    fn summary_previews_local_alert_after_offset_and_snooze() {
        let today = day("2026-12-13").unwrap();
        let now = today.and_hms_opt(8, 0, 0).unwrap();
        let mut schedule = Schedule::new(today);
        schedule.remind_minutes = Some(0);
        assert_eq!(summary(schedule, now), "Sun, Dec 13 at 09:00 · Local time");
        schedule.snooze = Some((today, now + TimeDelta::hours(2)));
        let mut draft = Draft::from(schedule);
        assert_eq!(
            summary(draft.schedule(Some(schedule)).unwrap(), now),
            "Sun, Dec 13 at 10:00 · Local time"
        );
        draft.reminder = Some(15);
        assert_eq!(
            summary(draft.schedule(Some(schedule)).unwrap(), now),
            "Sun, Dec 13 at 08:45 · Local time"
        );
    }

    #[test]
    fn navigating_months_does_not_commit_partial_fields_or_discard_times() {
        let mut draft = Draft::from(Schedule::new(day("2026-12-13").unwrap()));
        draft.with_time = true;
        draft.time = "15:".into();
        draft.reminder = Some(5);
        draft.repeat = Frequency::Weekly;
        draft.limit = true;
        draft.until = "2027-01-21".into();
        draft.calendar = day("2027-01-01");
        assert_eq!(draft.start, "2026-12-13");
        assert!(draft.value().is_none());
        draft.select_start(day("2027-01-22").unwrap());
        assert!(draft.calendar.is_none());
        draft.time = "15:44".into();
        assert!(draft.value().is_none());
        draft.select_start(day("2027-01-02").unwrap());
        draft.with_time = false;
        assert_eq!(draft.value().unwrap().time, None);
        draft.with_time = true;
        let next = draft.value().unwrap();
        assert_eq!(next.time, time("15:44"));
        assert_eq!(next.until, day("2027-01-21"));
        assert_eq!(next.repeat, Frequency::Weekly);
    }
}
