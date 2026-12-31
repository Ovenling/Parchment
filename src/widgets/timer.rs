use crate::{
    dialog, menu,
    theme::{self, Icon},
};
use chrono::{DateTime, Local, Utc};
use eframe::egui::{self, Button, DragValue, FontId, RichText, Ui, vec2};
use parchment_core::widgets::timer::{Mode, State, label};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn clock(ms: u64, count_down: bool) -> String {
    let total = if count_down {
        ms.div_ceil(1000)
    } else {
        ms / 1000
    };
    format!(
        "{:02}:{:02}:{:02}",
        total / 3600,
        total / 60 % 60,
        total % 60
    )
}

pub(super) trait TimerUi {
    fn show(&mut self, ui: &mut Ui);
    fn mode_picker(&mut self, ui: &mut Ui);
    fn readout(&self, ui: &mut Ui, elapsed: u64, limit: Option<u64>);
    fn playback(&mut self, ui: &mut Ui, now: u64, elapsed: u64);
    fn status_label(&self) -> Option<&'static str>;
    fn settings(&mut self, ui: &mut Ui);
    fn history(&mut self, ui: &mut Ui);
}

impl TimerUi for State {
    fn show(&mut self, ui: &mut Ui) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if self.settle(now) {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::unique("widget-dirty"), true));
        }

        let wide = ui.available_width() >= 492.0;
        if wide {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(356.0);
                    self.mode_picker(ui);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut self.remember, "Keep history");
                });
            });
        } else {
            self.mode_picker(ui);
        }
        self.settings(ui);
        let elapsed = self.elapsed_at(now);
        let limit = self.limit();
        egui::Frame::new()
            .fill(theme::palette().paper)
            .corner_radius(7)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width().max(1.0));
                if wide {
                    ui.horizontal(|ui| {
                        let controls_width = if self.mode == Mode::Stopwatch && self.remember {
                            194.0
                        } else {
                            154.0
                        };
                        let clock_width =
                            ui.available_width() - controls_width - ui.spacing().item_spacing.x;
                        ui.vertical(|ui| {
                            ui.set_width(clock_width);
                            self.readout(ui, elapsed, limit);
                        });
                        self.playback(ui, now, elapsed);
                    });
                } else {
                    self.readout(ui, elapsed, limit);
                    self.playback(ui, now, elapsed);
                }
                if let Some(limit) = limit {
                    let (rect, _) = ui
                        .allocate_exact_size(vec2(ui.available_width(), 4.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2, theme::palette().hover);
                    let fraction = (elapsed as f32 / limit as f32).clamp(0.0, 1.0);
                    let fill = egui::Rect::from_min_size(
                        rect.min,
                        vec2(rect.width() * fraction, rect.height()),
                    );
                    if fraction > 0.0 {
                        ui.painter().rect_filled(
                            fill,
                            2,
                            if self.complete() {
                                theme::palette().success
                            } else {
                                theme::palette().accent
                            },
                        );
                    }
                }
            });
        if !wide {
            ui.checkbox(&mut self.remember, "Keep history");
        }
        if self.since.is_some() {
            let delay = 1000 - (self.elapsed_at(now) % 1000);
            ui.ctx().request_repaint_after(Duration::from_millis(delay));
        }
        if !self.history.is_empty() {
            self.history(ui);
        }
    }

    fn mode_picker(&mut self, ui: &mut Ui) {
        let idle = self.since.is_none() && self.elapsed == 0;
        let mut mode = self.mode;
        ui.add_enabled_ui(idle || self.complete(), |ui| {
            let icons = ui.available_width() >= 352.0;
            let modes = [
                (
                    Mode::Stopwatch,
                    "Stopwatch",
                    icons.then_some(Icon::Glyph("timer")),
                ),
                (
                    Mode::Countdown,
                    "Countdown",
                    icons.then_some(Icon::Glyph("hourglass")),
                ),
                (
                    Mode::Pomodoro,
                    "Pomodoro",
                    icons.then_some(Icon::Glyph("coffee")),
                ),
            ];
            if ui.available_width() < 300.0 {
                let selected = modes.iter().find(|m| m.0 == mode).unwrap().1;
                menu::combo("timer-mode")
                    .width(ui.available_width())
                    .selected_text(selected)
                    .truncate()
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        for (value, name, _) in modes {
                            if menu::choose(ui, &mut mode, value, name).clicked() {
                                ui.close();
                            }
                        }
                    });
            } else {
                dialog::segmented(ui, &mut mode, &modes);
            }
        })
        .response
        .on_disabled_hover_text("Reset the timer before switching modes");
        if mode != self.mode {
            self.reset();
            self.mode = mode;
            self.rest = false;
        }
    }

    fn readout(&self, ui: &mut Ui, elapsed: u64, limit: Option<u64>) {
        let shown = limit.map_or(elapsed, |limit| limit.saturating_sub(elapsed));
        let color = if self.complete() {
            theme::palette().success
        } else {
            theme::palette().ink
        };

        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(clock(shown, limit.is_some()))
                        .font(FontId::monospace(if ui.available_width() < 160.0 {
                            22.0
                        } else {
                            27.0
                        }))
                        .color(color),
                )
                .selectable(false),
            );
            if let Some(status) = self.status_label() {
                ui.label(RichText::new(status).size(13.0).color(if self.complete() {
                    color
                } else {
                    theme::palette().muted
                }));
            }
        });
    }

    fn playback(&mut self, ui: &mut Ui, now: u64, elapsed: u64) {
        let running = self.since.is_some();
        let idle = !running && self.elapsed == 0;
        ui.horizontal_wrapped(|ui| {
            let (action, icon) = if running {
                ("Pause", "pause")
            } else if self.complete() && self.mode == Mode::Pomodoro {
                (
                    if self.rest {
                        "Start focus"
                    } else {
                        "Start break"
                    },
                    "play",
                )
            } else if self.complete() {
                ("Restart", "play")
            } else if self.elapsed > 0 {
                ("Resume", "play")
            } else {
                ("Start", "play")
            };
            let button = Button::new((
                theme::icon(ui, Icon::Glyph(icon), 14.0).tint(theme::palette().on_primary),
                RichText::new(action).color(theme::palette().on_primary),
            ))
            .fill(theme::palette().primary)
            .min_size(vec2(92.0, 28.0));
            if ui.add(button).clicked() {
                self.toggle(now);
            }
            if self.mode == Mode::Stopwatch
                && self.remember
                && ui
                    .add_enabled(
                        elapsed > 0,
                        Button::new("Finish").min_size(vec2(56.0, 28.0)),
                    )
                    .on_hover_text("Save this session and reset")
                    .clicked()
            {
                self.record(now, elapsed);
                self.reset();
            }
            if super::tool(ui, Icon::Reset, "Reset timer", false, !idle || self.rest).clicked() {
                self.reset();
                self.rest = false;
            }
        });
    }

    fn status_label(&self) -> Option<&'static str> {
        match (self.mode, self.rest, self.complete()) {
            (Mode::Pomodoro, false, true) => Some("Focus complete"),
            (Mode::Pomodoro, true, true) => Some("Break complete"),
            (Mode::Countdown, _, true) => Some("Time’s up"),
            _ if self.since.is_none() && self.elapsed > 0 => Some("Paused"),
            (Mode::Pomodoro, _, _) => Some(label(self.mode, self.rest)),
            _ => None,
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        if self.mode == Mode::Stopwatch {
            return;
        }
        ui.add_enabled_ui(self.since.is_none() && self.elapsed == 0, |ui| {
            ui.horizontal_wrapped(|ui| {
                if self.mode == Mode::Pomodoro {
                    ui.label("Focus");
                    let focus = ui.add(
                        DragValue::new(&mut self.focus_minutes)
                            .range(1..=180)
                            .suffix(" min"),
                    );
                    crate::editor::block_field(&focus);
                    ui.label("Break");
                    let rest = ui.add(
                        DragValue::new(&mut self.break_minutes)
                            .range(1..=60)
                            .suffix(" min"),
                    );
                    crate::editor::block_field(&rest);
                } else {
                    let mut hours = self.seconds / 3600;
                    let mut minutes = self.seconds / 60 % 60;
                    let mut seconds = self.seconds % 60;
                    let mut changed = false;
                    for (value, max, unit) in [
                        (&mut hours, 99, " h"),
                        (&mut minutes, 59, " min"),
                        (&mut seconds, 59, " sec"),
                    ] {
                        let number = ui.add(DragValue::new(value).range(0..=max).suffix(unit));
                        crate::editor::block_field(&number);
                        changed |= number.changed();
                    }
                    if changed {
                        self.seconds = (hours * 3600 + minutes * 60 + seconds).max(1);
                    }
                }
            });
        });
    }

    fn history(&mut self, ui: &mut Ui) {
        egui::CollapsingHeader::new(format!("Sessions ({})", self.history.len()))
            .id_salt("sessions")
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("times")
                    .max_height(157.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for entry in &self.history {
                            let when = DateTime::<Utc>::from_timestamp_millis(entry.end as i64)
                                .map(|time| {
                                    time.with_timezone(&Local)
                                        .format("%b %-d · %H:%M")
                                        .to_string()
                                })
                                .unwrap_or_default();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(when).size(12.0).color(theme::palette().muted),
                                );
                                ui.label(label(entry.mode, entry.rest));
                                ui.monospace(clock(entry.duration, false));
                            });
                        }
                    });
                if ui.small_button("Clear history").clicked() {
                    self.history.clear();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopwatch_counts_closed_time_and_skips_paused_time() {
        let mut timer = State::default();
        timer.toggle(100);
        timer.toggle(2100);
        assert_eq!(timer.elapsed_at(8000), 2000);
        timer.toggle(10_000);
        let saved = serde_json::to_string(&timer).unwrap();
        let reopened: State = serde_json::from_str(&saved).unwrap();
        assert_eq!(reopened.elapsed_at(12_700), 4700);
        assert_eq!(clock(3661000, false), "01:01:01");
        assert_eq!(clock(30, true), "00:00:01");
    }

    #[test]
    fn a_completed_interval_is_logged_once_at_its_actual_end() {
        let mut timer = State {
            mode: Mode::Pomodoro,
            remember: true,
            ..Default::default()
        };
        timer.toggle(120);
        assert!(timer.settle(2_000_000));
        assert!(!timer.settle(3_000_000));
        assert_eq!(timer.history[0].end, 1_500_120);
        assert_eq!(timer.history.len(), 1);
        timer.toggle(3_500_000);
        assert!(timer.rest);
        assert_eq!(timer.limit(), Some(300_000));
        assert!(timer.settle(3_810_000));
        assert_eq!(timer.history.len(), 2);
        timer.reset();
        timer.mode = Mode::Countdown;
        timer.remember = false;
        timer.toggle(5000);
        timer.toggle(7000);
        timer.toggle(9000);
        assert!(timer.settle(310_000));
        assert_eq!(timer.history.len(), 2);
    }
}
