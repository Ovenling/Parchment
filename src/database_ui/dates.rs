//! Explicit Apply keeps incomplete time and range edits out of the workspace.
use super::*;
use crate::{
    database::{Frequency, Schedule},
    dialog,
};
use chrono::{Datelike, Days, Local, NaiveDate, NaiveTime};

mod task;
pub(crate) use task::month_picker;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Date,
    Automation,
    Task,
}

#[derive(Clone, Default)]
struct Draft {
    start: String,
    time: String,
    end: String,
    end_time: String,
    until: String,
    with_time: bool,
    with_end: bool,
    limit: bool,
    repeat: Frequency,
    reminder: Option<u32>,
    calendar: Option<NaiveDate>,
}

fn clock(time: NaiveTime) -> String {
    time.format("%H:%M").to_string()
}
fn day(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()
}
fn time(raw: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(raw.trim(), "%H:%M").ok()
}

impl Draft {
    fn from(s: Schedule) -> Self {
        Self {
            start: s.start.to_string(),
            end: s.end.unwrap_or(s.start).to_string(),
            time: s.time.map(clock).unwrap_or_else(|| "09:00".into()),
            end_time: s.end_time.map(clock).unwrap_or_default(),
            until: s.until.map(|d| d.to_string()).unwrap_or_default(),
            with_time: s.time.is_some(),
            with_end: s.end.is_some(),
            limit: s.until.is_some(),
            repeat: s.repeat,
            reminder: s.remind_minutes,
            calendar: None,
        }
    }
    fn value(&self) -> Option<Schedule> {
        let mut s = Schedule::new(day(&self.start)?);
        if self.with_time {
            s.time = Some(time(&self.time)?);
        }
        if self.with_end {
            s.end = Some(day(&self.end)?);
            if self.with_time && !self.end_time.trim().is_empty() {
                s.end_time = Some(time(&self.end_time)?);
            }
        }
        s.repeat = self.repeat;
        if self.repeat != Frequency::Once && self.limit {
            s.until = Some(day(&self.until)?);
        }
        s.remind_minutes = self.reminder;
        s.valid().then_some(s)
    }

    fn schedule(&self, previous: Option<Schedule>) -> Option<Schedule> {
        let mut next = self.value()?;
        if let Some(old) = previous
            && old.start == next.start
            && old.time == next.time
            && old.remind_minutes == next.remind_minutes
            && old.repeat == next.repeat
        {
            next.dismissed = old.dismissed;
            next.snooze = old
                .snooze
                .filter(|(day, _)| next.until.is_none_or(|until| *day <= until));
        }
        Some(next)
    }

    fn select_start(&mut self, date: NaiveDate) {
        if let Some(end) = day(&self.end)
            && let Some(start) = day(&self.start)
            && let Some(next) = date.checked_add_signed(end - start)
        {
            self.end = next.to_string();
        }
        self.start = date.to_string();
        self.calendar = None;
    }

    fn endpoint(ui: &mut Ui, label: &str, date: &mut String, hour: Option<&mut String>) {
        ui.horizontal(|ui| {
            ui.add_sized(
                [44., 28.],
                Label::new(RichText::new(label).color(theme::palette().muted)),
            );
            let width = if hour.is_some() {
                126.
            } else {
                ui.available_width() - 8.
            };
            let edit = ui
                .add(
                    TextEdit::singleline(date)
                        .desired_width(width)
                        .hint_text("YYYY-MM-DD"),
                )
                .accessible_name(label);
            remember_local_undo(ui, &edit);
            if let Some(hour) = hour {
                let edit = ui
                    .add(
                        TextEdit::singleline(hour)
                            .desired_width(68.)
                            .hint_text("HH:MM"),
                    )
                    .accessible_name(format!("{label} time"));
                remember_local_undo(ui, &edit);
            }
        });
    }

    fn show(&mut self, ui: &mut Ui, mode: Mode) {
        let today = Local::now().date_naive();
        ui.horizontal(|ui| {
            for (name, days) in [("Today", 0), ("Tomorrow", 1), ("Next week", 7)] {
                if ui.small_button(name).clicked()
                    && let Some(d) = today.checked_add_days(Days::new(days))
                {
                    self.select_start(d);
                }
            }
        });
        Self::endpoint(
            ui,
            "Start",
            &mut self.start,
            self.with_time.then_some(&mut self.time),
        );
        if self.with_end {
            Self::endpoint(
                ui,
                "End",
                &mut self.end,
                self.with_time.then_some(&mut self.end_time),
            );
        }
        if mode != Mode::Automation {
            ui.horizontal(|ui| {
                if mode == Mode::Date
                    && ui.checkbox(&mut self.with_end, "End date").changed()
                    && self.with_end
                    && day(&self.end) < day(&self.start)
                {
                    self.end.clone_from(&self.start);
                }
                ui.checkbox(&mut self.with_time, "Time");
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.add_sized([68., 27.], Label::new("Repeat"));
            self.repeat_menu(ui, 186.);
        });
        if self.repeat != Frequency::Once {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.limit, "Ends on");
                if self.limit {
                    let input = ui.add(
                        TextEdit::singleline(&mut self.until)
                            .desired_width(141.)
                            .hint_text("YYYY-MM-DD"),
                    );
                    remember_local_undo(ui, &input);
                }
            });
        }
        if mode == Mode::Automation {
            return;
        }
        ui.horizontal(|ui| {
            ui.add_sized([68., 27.], Label::new("Remind"));
            self.notify_menu(ui, 186., "Off");
        });
        if self.reminder.is_some() {
            ui.weak(if self.with_time {
                "Times use your local time zone."
            } else {
                "All-day reminders use 09:00 local time."
            });
        }
    }

    fn repeat_menu(&mut self, ui: &mut Ui, width: f32) {
        menu::combo("repeat")
            .width(width)
            .selected_text(self.repeat.label())
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                for f in Frequency::ALL {
                    menu::choose(ui, &mut self.repeat, f, f.label());
                }
            });
    }

    fn notify_menu(&mut self, ui: &mut Ui, width: f32, disabled_label: &str) {
        let options = [
            (None, disabled_label),
            (Some(0), "At start"),
            (Some(5), "5 minutes before"),
            (Some(15), "15 minutes before"),
            (Some(30), "30 minutes before"),
            (Some(60), "1 hour before"),
            (Some(1440), "1 day before"),
            (Some(10080), "1 week before"),
        ];
        let label = options
            .iter()
            .find(|(v, _)| *v == self.reminder)
            .map_or("Custom", |(_, s)| s);
        menu::combo("reminder")
            .width(width)
            .selected_text(label)
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                for (v, label) in options {
                    menu::choose(ui, &mut self.reminder, v, label);
                }
            });
    }
}

fn compact(s: &Schedule) -> String {
    let Some(end) = s.end else {
        return s.time.map_or_else(
            || s.start.to_string(),
            |t| format!("{} {}", s.start, clock(t)),
        );
    };
    let fmt = if end.year() == s.start.year() {
        "%b %-d"
    } else {
        "%b %-d %Y"
    };
    if end == s.start
        && let (Some(a), Some(b)) = (s.time, s.end_time)
    {
        return format!("{} {}–{}", s.start.format(fmt), clock(a), clock(b));
    }
    format!("{} → {}", s.start.format(fmt), end.format(fmt))
}

pub(super) fn cell(
    ui: &mut Ui,
    value: Option<&Value>,
    width: f32,
    label: &str,
) -> Option<Option<Value>> {
    let formatted = value.map_or_else(|| "—".into(), |v| v.display(&[]));
    let mut button = Button::new((RichText::new(&formatted).size(14.0), Atom::grow()))
        .frame_when_inactive(false)
        .truncate();
    if let Some(Value::Schedule(s)) = value {
        let icon = if s.repeat != Frequency::Once {
            Icon::Glyph("repeat")
        } else if s.remind_minutes.is_some() {
            Icon::Glyph("bell")
        } else {
            Icon::Calendar
        };
        button = Button::new((
            theme::icon(ui, icon, 14.).tint(theme::palette().accent),
            RichText::new(compact(s)).size(13.5),
            Atom::grow(),
        ))
        .truncate()
        .frame_when_inactive(false);
    }
    let trigger = ui
        .add_sized([width, 27.], button)
        .accessible_name(label)
        .on_hover_text(&formatted);
    picker(ui, trigger, value, label, Mode::Date)
}

pub(crate) fn task_picker(ui: &mut Ui, schedule: &mut Option<Schedule>) -> bool {
    task_button(ui, schedule, dialog::ICON_BUTTON_SIZE, true)
}

// The nested repeat and offset menus use egui's popup slot. Let containing
// dialogs give the date picker first refusal of Escape and submit shortcuts.
type OpenTask = egui::cache::FramePublisher<egui::Id, ()>;

pub(crate) fn task_picker_open(ctx: &egui::Context) -> bool {
    ctx.memory_mut(|m| {
        m.caches
            .cache::<OpenTask>()
            .get(&egui::Id::unique("task-reminder"))
            .is_some()
    })
}

pub(crate) const TASK_SIZE: f32 = 22.;

pub(crate) fn checklist_picker(ui: &mut Ui, schedule: &mut Option<Schedule>, hovered: bool) {
    task_button(ui, schedule, TASK_SIZE, hovered);
}

fn task_button(ui: &mut Ui, schedule: &mut Option<Schedule>, size: f32, visible: bool) -> bool {
    let name = match schedule {
        Some(s) if s.remind_minutes.is_none() => "Edit schedule",
        Some(_) => "Edit reminder",
        None => "Set reminder",
    };
    let button = ui
        .add_sized([size, size], Button::new(()).frame_when_inactive(false))
        .accessible_name(name);
    if schedule.is_some() || visible || button.hovered() || button.has_focus() {
        let (icon, color) = if let Some(s) = schedule {
            if s.remind_minutes.is_none() {
                ("calendar", theme::palette().accent)
            } else if s.next_alert(Local::now().naive_local()).is_some() {
                ("bell", theme::palette().accent)
            } else {
                ("bell-off", theme::palette().muted)
            }
        } else {
            ("bell-plus", theme::palette().muted)
        };
        theme::icon(ui, Icon::Glyph(icon), 15.)
            .tint(color)
            .paint_at(
                ui,
                egui::Rect::from_center_size(button.rect.center(), egui::vec2(15., 15.)),
            );
    }
    let button = button.on_hover_ui(|ui| {
        ui.label(name);
        if let Some(s) = *schedule {
            ui.weak(s.label());
            let now = Local::now().naive_local();
            if s.remind_minutes.is_none() {
                ui.weak("No notifications");
            } else if let Some((day, until)) = s.snooze
                && s.next_alert(now) == Some((day, until))
                && until > now
            {
                ui.weak(format!("Snoozed until {}", until.format("%b %-d, %H:%M")));
            }
        }
    });
    task_picker_for(ui, button, schedule)
}

/// Attach the shared task editor to a custom trigger, such as the reminder
/// label in Quick capture.
pub(crate) fn task_picker_for(
    ui: &mut Ui,
    button: egui::Response,
    schedule: &mut Option<Schedule>,
) -> bool {
    let current = schedule.map(Schedule::value);
    if let Some(change) = picker(ui, button, current.as_ref(), "Task schedule", Mode::Task) {
        let next = change.and_then(|v| v.schedule());
        if *schedule != next {
            *schedule = next;
            return true;
        }
    }
    false
}

pub(super) fn automation_schedule(ui: &mut Ui, schedule: &mut Schedule) {
    let label = "Schedule";
    let trigger = ui
        .add_sized(
            [ui.available_width(), 30.],
            Button::new((
                theme::icon(ui, Icon::Calendar, 15.).tint(theme::palette().accent),
                RichText::new(schedule.label()).size(14.),
                Atom::grow(),
                theme::icon(ui, Icon::ChevronDown, 14.).tint(theme::palette().muted),
            ))
            .truncate(),
        )
        .accessible_name(label)
        .on_hover_text(schedule.label());
    if let Some(Some(next)) = picker(
        ui,
        trigger,
        Some(&schedule.value()),
        label,
        Mode::Automation,
    ) && let Some(next) = next.schedule()
    {
        *schedule = next;
    }
}

fn picker(
    ui: &mut Ui,
    trigger: egui::Response,
    value: Option<&Value>,
    label: &str,
    mode: Mode,
) -> Option<Option<Value>> {
    let key = trigger.id.with("date-draft");
    // Combo boxes need the popup slot for their own menus. Keep the date
    // editor alive separately for exactly as long as its cell is mounted.
    type OpenDates = egui::cache::FramePublisher<egui::Id, Option<Draft>>;
    let previous = ui.memory_mut(|m| m.caches.cache::<OpenDates>().get(&key).cloned().flatten());
    let mut open = previous.is_some() != trigger.clicked();
    if !open {
        if previous.is_some() {
            ui.memory_mut(|m| m.caches.cache::<OpenDates>().set(key, None));
        }
        return None;
    }
    let mut draft = previous.unwrap_or_else(|| {
        Draft::from(value.and_then(Value::schedule).unwrap_or_else(|| {
            let now = Local::now().naive_local();
            if mode == Mode::Task {
                let mut schedule = Schedule::at(now + chrono::TimeDelta::hours(1));
                schedule.remind_minutes = Some(0);
                schedule
            } else {
                Schedule::new(now.date())
            }
        }))
    });
    if mode == Mode::Automation {
        draft.with_time = true;
    }
    let mut change = None;
    let child = egui::Popup::is_any_open(ui.ctx());
    if !child
        && draft.calendar.is_some()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        draft.calendar = None;
    }
    egui::Popup::from_response(&trigger)
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .style(menu::style)
        .gap(4.)
        .frame(Frame::popup(ui.style()).inner_margin(10).corner_radius(9))
        .show(|ui| {
            dialog::popup_style(ui);
            if mode == Mode::Task {
                draft.show_task(ui);
            } else {
                ui.set_width(284.);
                dialog::section(ui, label);
                ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - 150.).clamp(100., 420.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| draft.show(ui, mode));
            }
            let result = draft.schedule(value.and_then(Value::schedule));
            if mode == Mode::Task {
                draft.task_summary(ui, result);
            } else if result.is_none() {
                ui.colored_label(
                    theme::palette().danger,
                    "Check the dates, times and range order.",
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                let clear = match mode {
                    Mode::Task => value.is_some() && dialog::danger(ui, "Clear").clicked(),
                    Mode::Date => ui
                        .add_enabled(value.is_some(), Button::new("Clear"))
                        .clicked(),
                    Mode::Automation => false,
                };
                if clear {
                    change = Some(None);
                    ui.close();
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled_ui(result.is_some(), |ui| dialog::primary(ui, "Apply"))
                        .inner
                        .clicked()
                        && let Some(schedule) = result
                    {
                        change = Some(Some(schedule.value()));
                        ui.close();
                    }
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                });
            });
        });
    if child
        && change.is_none()
        && (ui.input(|i| i.key_pressed(egui::Key::Escape))
            || ui
                .ctx()
                .pointer_interact_pos()
                .and_then(|p| ui.ctx().layer_id_at(p))
                .is_some_and(|layer| {
                    layer.order == egui::Order::Foreground
                        && layer.id != egui::Popup::default_response_id(&trigger)
                }))
    {
        open = true;
    }
    if mode == Mode::Task {
        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if open {
            ui.memory_mut(|m| {
                m.caches
                    .cache::<OpenTask>()
                    .set(egui::Id::unique("task-reminder"), ())
            });
        }
    }
    ui.memory_mut(|m| {
        m.caches
            .cache::<OpenDates>()
            .set(key, open.then_some(draft))
    });
    change
}

#[test]
fn typed_range_rejects_partial_times_and_inverted_intervals() {
    let mut draft = Draft::from(Schedule::new(day("2026-12-10").unwrap()));
    draft.with_time = true;
    draft.with_end = true;
    draft.end_time = "08:15".into();
    assert!(draft.value().is_none());
    draft.end = "2026-12-11".into();
    draft.end_time = "15:".into();
    assert!(draft.value().is_none());
    draft.end_time = "15:25".into();
    draft.repeat = Frequency::Weekly;
    draft.limit = true;
    draft.until = "2026-12-31".into();
    draft.reminder = Some(15);
    let saved = draft.value().unwrap();
    assert_eq!(Draft::from(saved).value(), Some(saved));
    assert_eq!(saved.end_time, time("15:25"));
}

#[test]
fn task_bell_applies_cancels_and_clears_a_reminder_by_pointer() {
    use egui::{Event, Modifiers, PointerButton, Pos2, Rect, vec2};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut schedule = None;
    let size = std::cell::Cell::new(vec2(540., 252.));
    let frame = |schedule: &mut Option<Schedule>, events| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size.get())),
                events,
                ..Default::default()
            },
            |ui| {
                ui.add_space(205.);
                ui.horizontal(|ui| {
                    ui.add_space(16.);
                    task_picker(ui, schedule);
                });
            },
        );
        let mut positions = BTreeMap::new();
        for (_, node) in &output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
        {
            if let Some(label) = node.label()
                && let Some(rect) = node.bounds()
            {
                positions.insert(
                    label.to_owned(),
                    egui::pos2(
                        (rect.x0 + rect.x1) as f32 / 2.,
                        (rect.y0 + rect.y1) as f32 / 2.,
                    ),
                );
            }
        }
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                positions.insert(
                    text.galley.job.text.clone(),
                    text.pos + text.galley.size() * 0.5,
                );
            }
        }
        output.drop_without_applying_deltas();
        positions
    };
    let click = |schedule: &mut Option<Schedule>, name: &str| {
        frame(schedule, vec![]);
        let controls = frame(schedule, vec![]);
        let pos = *controls
            .get(name)
            .unwrap_or_else(|| panic!("Missing {name} in {controls:?}"));
        for pressed in [true, false] {
            frame(
                schedule,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    };
    click(&mut schedule, "Set reminder");
    let controls = frame(&mut schedule, vec![]);
    assert!(!controls.contains_key("Clear"));
    click(&mut schedule, "Show calendar");
    assert!(frame(&mut schedule, vec![]).contains_key("Hide calendar"));
    frame(
        &mut schedule,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(frame(&mut schedule, vec![]).contains_key("Show calendar"));
    click(&mut schedule, "Tomorrow");
    assert!(schedule.is_none());
    click(&mut schedule, "Apply");
    let saved = schedule.expect("Apply sets a reminder");
    assert_eq!(saved.start, Local::now().date_naive().succ_opt().unwrap());
    assert!(saved.time.is_some());
    assert_eq!(saved.remind_minutes, Some(0));
    click(&mut schedule, "Edit reminder");
    click(&mut schedule, "Next week");
    click(&mut schedule, "Cancel");
    assert_eq!(schedule, Some(saved));
    // In a full-height notebook the Notify row is visible without scrolling.
    size.set(vec2(740., 850.));
    click(&mut schedule, "Edit reminder");
    click(&mut schedule, "At start");
    click(&mut schedule, "None");
    assert_eq!(schedule, Some(saved));
    click(&mut schedule, "Apply");
    assert_eq!(
        schedule,
        Some(Schedule {
            remind_minutes: None,
            ..saved
        })
    );
    click(&mut schedule, "Edit schedule");
    click(&mut schedule, "Clear");
    assert!(schedule.is_none());
}
