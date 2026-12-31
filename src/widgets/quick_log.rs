//! Keep the text being typed local to the current pane. Only submitted
//! entries and deliberate edits become part of the page.
use crate::{
    dialog,
    editor::block_field,
    menu,
    theme::{self, Icon},
};
use chrono::{Local, NaiveDate};
use eframe::egui::{
    self, Align, Button, Frame, Key, Label, Layout, RichText, ScrollArea, Stroke, Ui, vec2,
};
use parchment_core::widgets::quick_log::{Entry, State};

pub(super) trait QuickLogUi {
    fn show(&mut self, ui: &mut Ui, locked: bool);
}

#[derive(Clone, Default)]
struct Composer {
    text: String,
    edit: Option<Edit>,
    reveal_latest: bool,
}

#[derive(Clone)]
struct Edit {
    index: usize,
    original: Entry,
    text: String,
    focus: bool,
}

fn button_size(ui: &Ui) -> f32 {
    if theme::touch(ui.ctx()) {
        dialog::TOUCH_SIZE
    } else {
        dialog::ICON_BUTTON_SIZE
    }
}

fn field(ui: &mut Ui, id: egui::Id, text: &mut String, width: f32, label: &str) -> egui::Response {
    ui.add_sized(
        [width.max(1.), button_size(ui).max(30.)],
        theme::search_field(text, label)
            .id(id)
            .margin(egui::Margin::symmetric(8, 5)),
    )
    .accessible_name(label)
}

fn submitted(field: &egui::Response) -> bool {
    field.lost_focus() && field.ctx.input(|i| i.key_pressed(Key::Enter))
}

impl Composer {
    fn compose(&mut self, ui: &mut Ui, log: &mut State) {
        // Keep focus when the first submission adds a scroll area above the field.
        let id = super::primary_input(ui);
        let border = if ui.memory(|m| m.has_focus(id)) {
            theme::palette().accent
        } else {
            theme::palette().line
        };
        let button = if theme::touch(ui.ctx()) { 36. } else { 27. };
        Frame::new()
            .inner_margin(egui::Margin {
                left: 11,
                right: 4,
                top: 4,
                bottom: 4,
            })
            .fill(theme::palette().sidebar)
            .stroke(Stroke::new(1., border))
            .corner_radius(9)
            .show(ui, |ui| {
                ui.set_width(ui.available_width().max(1.));
                ui.spacing_mut().interact_size = egui::Vec2::splat(button);
                ui.spacing_mut().button_padding = vec2(4., 4.);
                ui.horizontal(|ui| {
                    let width =
                        (ui.available_width() - button - ui.spacing().item_spacing.x).max(1.);
                    let input = ui
                        .add_sized(
                            [width, button],
                            theme::search_field(&mut self.text, "Add an entry…")
                                .desired_width(width)
                                .id(id)
                                .frame(Frame::NONE),
                        )
                        .accessible_name("Add an entry");
                    let enabled = !self.text.trim().is_empty();
                    let icon = theme::icon(ui, Icon::ArrowUp, 16.).tint(if enabled {
                        theme::palette().on_primary
                    } else {
                        theme::palette().muted
                    });
                    let add = ui
                        .add_enabled(
                            enabled,
                            Button::image(icon)
                                .fill(if enabled {
                                    theme::palette().primary
                                } else {
                                    theme::palette().control
                                })
                                .corner_radius(6)
                                .min_size(egui::Vec2::splat(button)),
                        )
                        .accessible_name("Add log entry")
                        .on_hover_text("Add entry (Enter)");
                    if add.clicked() || submitted(&input) {
                        if enabled {
                            log.append(Local::now().fixed_offset(), &self.text);
                            self.text.clear();
                            self.reveal_latest = true;
                        }
                        input.request_focus();
                    }
                    block_field(&input);
                });
            });
    }

    fn edit_entry(&mut self, ui: &mut Ui, entry: &mut Entry) {
        let Some(edit) = &mut self.edit else { return };
        let mut cancel = false;
        let mut save = false;
        ui.horizontal(|ui| {
            let width = ui.available_width() - 2. * (button_size(ui) + ui.spacing().item_spacing.x);
            let id = ui.make_persistent_id("edit-entry");
            let input = field(ui, id, &mut edit.text, width, "Edit entry");
            if std::mem::take(&mut edit.focus) {
                input.request_focus();
            }
            block_field(&input);
            let valid = !edit.text.trim().is_empty();
            save = dialog::touch_icon_button(ui, Icon::Check, "Save entry", valid).clicked()
                || submitted(&input) && valid;
            cancel = dialog::touch_icon_button(ui, Icon::X, "Cancel edit", true).clicked()
                || input.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
        });
        if save {
            entry.text = edit.text.trim().to_owned();
        }
        if save || cancel {
            self.edit = None;
        }
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        index: usize,
        entry: &mut Entry,
        locked: bool,
        latest: bool,
        previous: &mut Option<egui::Pos2>,
    ) -> bool {
        let mut remove = false;
        let height = button_size(ui).max(30.);
        let editing = self.edit.as_ref().is_some_and(|e| e.index == index);
        let narrow = ui.available_width() < 245.;
        if editing && narrow {
            self.edit_entry(ui, entry);
            *previous = None;
            return false;
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.allocate_ui_with_layout(
                vec2(43., height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(43.);
                    ui.add(
                        Label::new(
                            RichText::new(entry.at.format("%H:%M").to_string())
                                .monospace()
                                .size(13.)
                                .color(theme::palette().muted),
                        )
                        .selectable(false),
                    )
                    .on_hover_text(entry.at.format("%Y-%m-%d %H:%M:%S %:z").to_string());
                },
            );
            let (track, _) = ui.allocate_exact_size(vec2(12., height), egui::Sense::hover());
            let dot = track.center();
            if let Some(from) = previous.replace(dot) {
                ui.painter().vline(
                    dot.x,
                    from.y + 4.0..=dot.y - 4.0,
                    Stroke::new(1., theme::palette().line),
                );
            }
            if latest {
                ui.painter().circle_filled(dot, 6., theme::palette().tint);
            }
            ui.painter().circle_filled(
                dot,
                3.,
                if latest {
                    theme::palette().accent
                } else {
                    theme::palette().control_outline
                },
            );
            if editing {
                ui.vertical(|ui| self.edit_entry(ui, entry));
                return;
            }
            let menu_width = if locked {
                0.
            } else {
                button_size(ui) + ui.spacing().item_spacing.x
            };
            let width = (ui.available_width() - menu_width).max(1.);
            ui.allocate_ui_with_layout(
                vec2(width, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(width);
                    ui.add(
                        Label::new(RichText::new(&entry.text).size(14.5))
                            .wrap()
                            .selectable(true),
                    );
                },
            );
            if locked {
                return;
            }
            ui.allocate_ui_with_layout(
                vec2(button_size(ui), height),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().button_padding.x = 4.;
                    let button = Button::image(
                        theme::icon(ui, Icon::Ellipsis, 16.).tint(theme::palette().muted),
                    )
                    .min_size(egui::Vec2::splat(button_size(ui)))
                    .frame_when_inactive(false);
                    menu::trigger(button)
                        .ui(ui, |ui| {
                            if menu::enabled_action(
                                ui,
                                self.edit.is_none(),
                                Icon::Pencil,
                                "Edit entry",
                            )
                            .clicked()
                            {
                                self.edit = Some(Edit {
                                    index,
                                    original: entry.clone(),
                                    text: entry.text.clone(),
                                    focus: true,
                                });
                                ui.close();
                            }
                            if menu::action(ui, Icon::Copy, "Copy entry").clicked() {
                                ui.ctx().copy_text(entry.text.clone());
                                ui.close();
                            }
                            if self.edit.is_none()
                                && menu::danger(ui, Icon::Trash2, "Delete entry").clicked()
                            {
                                remove = true;
                                ui.close();
                            }
                        })
                        .0
                        .accessible_name("Log entry actions")
                        .on_hover_text("Log entry actions");
                },
            );
        });
        remove
    }
}

impl QuickLogUi for State {
    fn show(&mut self, ui: &mut Ui, locked: bool) {
        let key = ui.make_persistent_id("quick-log-draft");
        let mut composer = ui
            .data_mut(|d| d.remove_temp::<Composer>(key))
            .unwrap_or_default();
        // Undo, sync or a second pane can replace or move the row being edited.
        if locked
            || composer
                .edit
                .as_ref()
                .is_some_and(|e| self.entries.get(e.index) != Some(&e.original))
        {
            composer.edit = None;
        }
        let count = self.entries.len();
        let today = Local::now().date_naive();
        let day_label = |date: NaiveDate| {
            if date == today {
                date.format("Today, %b %-d").to_string()
            } else if Some(date) == today.pred_opt() {
                date.format("Yesterday, %b %-d").to_string()
            } else {
                date.format("%b %-d, %Y").to_string()
            }
        };
        let single_day = self
            .entries
            .first()
            .map(|e| e.at.date_naive())
            .filter(|date| {
                self.entries
                    .iter()
                    .all(|entry| entry.at.date_naive() == *date)
            });
        let detail = match count {
            0 => String::new(),
            1 => "1 entry".to_string(),
            n => format!("{n} entries"),
        };
        let show_date = single_day.is_some() && ui.available_width() >= 270.;
        let date_width = if show_date { 153. } else { 0. };
        super::block_header(ui, super::Kind::QuickLog, &detail, date_width, |ui| {
            if let Some(date) = single_day {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(day_label(date))
                            .size(13.)
                            .color(theme::palette().muted),
                    )
                    .on_hover_text(date.to_string());
                });
            }
        });
        if self.entries.is_empty() {
            if locked {
                ui.weak("No entries yet");
            }
        } else {
            let mut remove = None;
            ScrollArea::vertical()
                .id_salt("quick-log-entries")
                .max_height(260.)
                .auto_shrink([false, true])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    let mut day = None;
                    let mut previous = None;
                    for (index, entry) in self.entries.iter_mut().enumerate() {
                        let date = entry.at.date_naive();
                        if day != Some(date) && !show_date {
                            if day.is_some() {
                                ui.add_space(9.);
                            }
                            day = Some(date);
                            previous = None;
                            ui.label(
                                RichText::new(day_label(date))
                                    .font(theme::bold(12.5))
                                    .color(theme::palette().muted),
                            );
                            ui.add_space(3.);
                        }
                        ui.push_id(index, |ui| {
                            if composer.row(
                                ui,
                                index,
                                entry,
                                locked,
                                index + 1 == count,
                                &mut previous,
                            ) {
                                remove = Some(index);
                            }
                        });
                    }
                    if std::mem::take(&mut composer.reveal_latest) {
                        ui.scroll_to_cursor(Some(Align::BOTTOM));
                    }
                });
            if let Some(index) = remove {
                self.entries.remove(index);
            }
        }
        if !locked {
            composer.compose(ui, self);
            ui.data_mut(|d| d.insert_temp(key, composer));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers};

    #[test]
    fn enter_submits_once_and_keeps_focus_for_another_entry() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut log = State::default();
        let frame = |log: &mut State, focus, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(200.);
                    let id = crate::widgets::primary_input(ui);
                    if focus {
                        ui.memory_mut(|memory| memory.request_focus(id));
                    }
                    log.show(ui, false);
                    assert!(ui.memory(|memory| memory.has_focus(id)));
                },
            )
            .drop_without_applying_deltas();
        };
        let enter = |pressed| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&mut log, true, vec![]);
        for line in ["Start", "   ", "Finish"] {
            frame(&mut log, false, vec![Event::Text(line.into())]);
            frame(&mut log, false, vec![enter(true)]);
            frame(&mut log, false, vec![enter(false)]);
        }
        assert_eq!(log.entries.len(), 2);
        assert_eq!(log.entries[0].text, "Start");
        assert_eq!(log.entries[1].text, "Finish");
    }
}
