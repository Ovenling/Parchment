use crate::{
    database_ui::dates::month_picker,
    dialog,
    editor::block_field,
    menu,
    theme::{self, Icon},
};
use chrono::{DateTime, Days, FixedOffset, Local, NaiveDate, NaiveTime, TimeZone};
use eframe::egui::{
    self, Align, Align2, Button, FontId, Key, Label, Layout, RichText, Stroke, Ui, vec2,
};
use parchment_core::widgets::countdown::{State, minutes_until, remaining};
use std::time::Duration;

pub(super) trait CountdownUi {
    fn show(&mut self, ui: &mut Ui, locked: bool);
}

// Keep incomplete input out of the note and its exported text until Apply.
#[derive(Clone, Default)]
struct Draft {
    title: String,
    date: String,
    time: String,
    month: Option<NaiveDate>,
}

impl Draft {
    fn from_target(title: String, target: DateTime<FixedOffset>) -> Self {
        let local = target.with_timezone(&Local);
        Self {
            title,
            date: local.date_naive().to_string(),
            time: local.format("%H:%M").to_string(),
            month: None,
        }
    }

    fn target(&self) -> Result<DateTime<FixedOffset>, &'static str> {
        let date = self
            .date
            .trim()
            .parse::<NaiveDate>()
            .map_err(|_| "Enter a date as YYYY-MM-DD.")?;
        let time = if self.time.trim().is_empty() {
            NaiveTime::MIN
        } else {
            NaiveTime::parse_from_str(self.time.trim(), "%H:%M")
                .map_err(|_| "Use 24-hour time, such as 14:30.")?
        };
        // Match the first occurrence of a repeated local time in autumn.
        Local
            .from_local_datetime(&date.and_time(time))
            .earliest()
            .map(|at| at.fixed_offset())
            .ok_or("This time doesn’t exist locally. Choose another time.")
    }

    fn calendar(&mut self, ui: &mut Ui) {
        let trigger = dialog::touch_icon_button(ui, Icon::Calendar, "Choose date", true);
        let selected = self.date.trim().parse::<NaiveDate>().ok();
        let today = Local::now().date_naive();
        if trigger.clicked() {
            self.month = selected;
        }
        egui::Popup::menu(&trigger)
            .style(menu::style)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                dialog::popup_style(ui);
                ui.set_width((ui.ctx().content_rect().width() - 44.).clamp(252., 296.));
                let mut preset = selected;
                dialog::segmented(
                    ui,
                    &mut preset,
                    &[
                        (Some(today), "Today", None),
                        (today.succ_opt(), "Tomorrow", None),
                        (today.checked_add_days(Days::new(7)), "Next week", None),
                    ],
                );
                let month = self.month.get_or_insert(today);
                let picked = month_picker(ui, month, selected);
                let shortcut = (preset != selected).then_some(preset).flatten();
                if let Some(day) = picked.or(shortcut) {
                    self.date = day.to_string();
                    ui.close();
                }
            });
    }

    fn edit(&mut self, ui: &mut Ui, state: &mut State) -> bool {
        let width = ui.available_width();
        let mut apply = false;
        let mut cancel = false;
        let has_target = state.target.is_some();
        let controls = if has_target { 144. } else { 74. };
        super::block_header(ui, super::Kind::Countdown, "", controls, |ui| {
            if has_target {
                cancel = ui
                    .add_sized([66., 30.], Button::new("Cancel").frame_when_inactive(false))
                    .clicked();
            }
            let set = Button::new(RichText::new("Apply").color(theme::palette().on_primary))
                .fill(theme::palette().primary)
                .min_size(vec2(74., 30.));
            apply = ui
                .add_enabled(self.target().is_ok(), set)
                .accessible_name("Apply countdown")
                .clicked();
        });
        let primary = super::primary_input(ui);
        let wide = width >= 545.;
        let gap = 12.;
        let title_width = if wide { width - 312. } else { width };
        let title = |ui: &mut Ui, value: &mut String| {
            input(
                ui,
                primary,
                value,
                "Event name",
                "Name this event",
                title_width,
            )
        };
        if wide {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                apply |= title(ui, &mut self.title);
                apply |= self.schedule(ui, 300.);
            });
        } else {
            apply |= title(ui, &mut self.title);
            if width < 268. {
                apply |= self.schedule(ui, width);
            } else {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    apply |= self.schedule(ui, width);
                });
            }
        }
        let target = self.target();
        if let Err(message) = target
            && !self.date.trim().is_empty()
        {
            ui.add(
                Label::new(
                    RichText::new(message)
                        .color(theme::palette().danger)
                        .size(13.),
                )
                .wrap(),
            );
        }
        if apply && let Ok(at) = target {
            state.title = self.title.trim().to_owned();
            state.target = Some(at);
            return true;
        }
        cancel
    }

    fn schedule(&mut self, ui: &mut Ui, width: f32) -> bool {
        let stacked = width < 268.;
        let day_width = if stacked { width } else { width - 118. };
        let time_width = if stacked { width } else { 106. };
        let date_id = ui.make_persistent_id("countdown-date");
        let clock_id = ui.make_persistent_id("countdown-time");
        let mut date = |ui: &mut Ui| {
            let mut submit = false;
            ui.allocate_ui_with_layout(vec2(day_width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(day_width);
                ui.spacing_mut().item_spacing.y = 5.;
                ui.label(
                    RichText::new("Date")
                        .size(12.5)
                        .color(theme::palette().muted),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    let button = if theme::touch(ui.ctx()) {
                        dialog::TOUCH_SIZE
                    } else {
                        dialog::ICON_BUTTON_SIZE
                    };
                    submit = field(
                        ui,
                        date_id,
                        &mut self.date,
                        "Date",
                        "YYYY-MM-DD",
                        day_width - button - 4.,
                    );
                    self.calendar(ui);
                });
            });
            submit
        };
        if stacked {
            let day = date(ui);
            return input(
                ui,
                clock_id,
                &mut self.time,
                "Local time",
                "Midnight",
                time_width,
            ) || day;
        }
        let day = date(ui);
        let time = input(
            ui,
            clock_id,
            &mut self.time,
            "Local time",
            "Midnight",
            time_width,
        );
        day || time
    }
}

fn input(
    ui: &mut Ui,
    id: egui::Id,
    value: &mut String,
    label: &str,
    hint: &str,
    width: f32,
) -> bool {
    ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 5.;
        ui.label(
            RichText::new(label)
                .size(12.5)
                .color(theme::palette().muted),
        );
        field(ui, id, value, label, hint, width)
    })
    .inner
}

fn field(
    ui: &mut Ui,
    id: egui::Id,
    value: &mut String,
    label: &str,
    hint: &str,
    width: f32,
) -> bool {
    let height = if theme::touch(ui.ctx()) { 42. } else { 34. };
    let field = ui
        .add_sized(
            [width.max(1.), height],
            theme::search_field(value, hint)
                .id(id)
                .desired_width(width.max(1.))
                .margin(egui::Margin::symmetric(9, 5)),
        )
        .accessible_name(label);
    block_field(&field);
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn date_badge(ui: &mut Ui, date: NaiveDate) {
    let (r, response) = ui.allocate_exact_size(vec2(48., 52.), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(
        r,
        8,
        theme::palette().surface,
        Stroke::new(1., theme::palette().line),
        egui::StrokeKind::Inside,
    );
    let mut band = r.shrink(1.);
    band.max.y = band.min.y + 18.;
    painter.rect_filled(
        band,
        egui::CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        },
        theme::palette()
            .paper
            .lerp_to_gamma(theme::palette().warning, 0.11),
    );
    painter.text(
        band.center(),
        Align2::CENTER_CENTER,
        date.format("%b").to_string().to_uppercase(),
        theme::bold(11.),
        theme::palette().warning,
    );
    painter.text(
        r.center() + vec2(0., 9.),
        Align2::CENTER_CENTER,
        date.format("%-d").to_string(),
        theme::bold(21.),
        theme::palette().ink,
    );
    response.on_hover_text(date.to_string());
}

fn counter(ui: &mut Ui, width: f32, target: DateTime<FixedOffset>, now: DateTime<FixedOffset>) {
    let delta = minutes_until(target, now);
    let minutes = delta.unsigned_abs();
    let description = remaining(target, now);
    let (r, response) = ui.allocate_exact_size(vec2(width, 52.), egui::Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), &description)
    });
    response.on_hover_text(&description);
    let painter = ui.painter();
    if delta == 0 {
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            "Now",
            theme::bold(22.),
            theme::palette().accent,
        );
        return;
    }
    let narrow = width < 235.;
    let direction = if delta < 0 { "Elapsed" } else { "Time left" };
    if narrow {
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            format!(
                "{}d  {:02}h  {:02}m",
                minutes / 1440,
                minutes / 60 % 24,
                minutes % 60
            ),
            theme::bold(if width < 190. { 15. } else { 18. }),
            theme::palette().ink,
        );
        painter.text(
            r.center() + vec2(0., 18.),
            Align2::CENTER_CENTER,
            direction,
            FontId::proportional(12.),
            theme::palette().muted,
        );
        return;
    }
    let unit = 55.;
    let days = minutes / 1440;
    let day_width = (width - 2. * unit - 70.).clamp(unit, 135.);
    let first = r.right() - 2. * unit - day_width;
    painter.text(
        egui::pos2(first - 8., r.center().y),
        Align2::RIGHT_CENTER,
        direction,
        FontId::proportional(13.),
        theme::palette().muted,
    );
    for (x, number, label) in [
        (first + day_width / 2., days, "days"),
        (r.right() - 1.5 * unit, minutes / 60 % 24, "hours"),
        (r.right() - 0.5 * unit, minutes % 60, "mins"),
    ] {
        painter.text(
            egui::pos2(x, r.center().y - 8.),
            Align2::CENTER_CENTER,
            format!("{number:02}"),
            theme::bold(23.),
            theme::palette().ink,
        );
        painter.text(
            egui::pos2(x, r.center().y + 13.),
            Align2::CENTER_CENTER,
            if number == 1 {
                label.trim_end_matches('s')
            } else {
                label
            },
            FontId::proportional(12.5),
            theme::palette().muted,
        );
    }
    for x in [r.right() - unit * 2., r.right() - unit] {
        painter.text(
            egui::pos2(x, r.center().y - 9.),
            Align2::CENTER_CENTER,
            ":",
            theme::bold(18.),
            theme::palette().control_outline,
        );
    }
}

impl CountdownUi for State {
    fn show(&mut self, ui: &mut Ui, locked: bool) {
        // An edit from a second pane or sync must replace a stale local form.
        let key = ui.make_persistent_id(("countdown-draft", self.target, &self.title));
        let draft = ui.data_mut(|data| data.remove_temp::<Draft>(key));
        if !locked && (draft.is_some() || self.target.is_none()) {
            let mut draft = draft.unwrap_or_default();
            if !draft.edit(ui, self) {
                ui.data_mut(|data| data.insert_temp(key, draft));
            }
            return;
        }
        let Some(target) = self.target else {
            ui.weak("No date set");
            return;
        };

        let now = Local::now().fixed_offset();
        let local = target.with_timezone(&Local);
        let width = ui.available_width();
        let date = local.format("%a, %b %-d, %Y · %H:%M").to_string();
        let edit_width = if locked {
            0.
        } else if theme::touch(ui.ctx()) {
            54.
        } else {
            40.
        };
        let digits = (minutes_until(target, now).unsigned_abs() / 1440)
            .to_string()
            .len();
        let counter_width = 235. + digits.saturating_sub(3) as f32 * 15.;
        let stacked = width < 310. + edit_width + counter_width;
        let counter_width = if stacked {
            width.min(counter_width)
        } else {
            counter_width
        };
        let info_width = width - edit_width - if stacked { 0. } else { counter_width + 12. };
        let tile = info_width >= 192.;
        let title = if self.title.is_empty() {
            "Countdown"
        } else {
            &self.title
        };
        ui.allocate_ui_with_layout(
            vec2(width, 52.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                if tile {
                    date_badge(ui, local.date_naive());
                }
                let text_width = (info_width - if tile { 60. } else { 0. }).max(1.);
                ui.allocate_ui_with_layout(
                    vec2(text_width, 52.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(text_width);
                        ui.add_space(5.);
                        ui.spacing_mut().item_spacing.y = 4.;
                        ui.add(Label::new(RichText::new(title).font(theme::bold(16.))).truncate())
                            .on_hover_text(title);
                        ui.add(
                            Label::new(RichText::new(date).size(13.).color(theme::palette().muted))
                                .truncate(),
                        )
                        .on_hover_text(local.format("%Y-%m-%d %H:%M %:z").to_string());
                    },
                );
                if !stacked {
                    counter(ui, counter_width, target, now);
                }
                if !locked
                    && dialog::touch_icon_button(ui, Icon::Pencil, "Edit countdown", true).clicked()
                {
                    ui.data_mut(|data| {
                        data.insert_temp(key, Draft::from_target(self.title.clone(), target))
                    });
                }
            },
        );
        if stacked {
            ui.separator();
            ui.horizontal(|ui| {
                ui.add_space((width - counter_width) * 0.5);
                counter(ui, counter_width, target, now);
            });
        }
        // The target is minute-aligned. Sleep until the next change instead
        // of repainting or mutating the workspace on every tick.
        let delay = 60_000 - now.timestamp_millis().rem_euclid(60_000);
        ui.ctx()
            .request_repaint_after(Duration::from_millis(delay as u64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_input_cannot_replace_a_valid_target() {
        let mut draft = Draft {
            date: "2026-02-29".into(),
            ..Default::default()
        };
        assert!(draft.target().is_err());
        draft.date = "2026-02-28".into();
        assert_eq!(draft.target().unwrap().time(), NaiveTime::MIN);
        draft.time = "25:00".into();
        assert!(draft.target().is_err());
        draft.time = "10:12".into();
        let at = draft.target().unwrap();
        let edit = Draft::from_target("Trip".into(), at);
        assert_eq!(edit.target().unwrap(), at);
    }
}
