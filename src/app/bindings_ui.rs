//! Edit the same shortcut table used by the command palette and dispatch.
use super::*;
use crate::shortcuts::{Action, Bindings, Chord};
use egui::{Event, vec2};

#[derive(Default)]
pub(super) struct Recorder {
    #[cfg(any(target_os = "linux", windows))]
    editing: Option<Action>,
    recording: Option<Action>,
    query: String,
    #[cfg(not(target_os = "android"))]
    global: GlobalCapture,
    error: Option<(Action, String)>,
}

#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct GlobalCapture {
    recorder: ovenling_shortcut_editor::Recorder,
    config: Option<Result<parchment_sync::shortcuts::Current, String>>,
    error: Option<String>,
    next_check: Option<Instant>,
}

#[cfg(not(target_os = "android"))]
impl GlobalCapture {
    fn refresh(&mut self, ui: &Ui) {
        use parchment_sync::{background::quick, shortcuts};
        if shortcuts::supported()
            && !self.recorder.is_open()
            && self.next_check.is_none_or(|next| Instant::now() >= next)
        {
            self.config = Some(shortcuts::current());
            self.error = quick::error();
            self.next_check = Some(Instant::now() + Duration::from_secs(2));
            ui.ctx().request_repaint_after(Duration::from_secs(2));
        }
    }

    fn customized(&self) -> bool {
        matches!(&self.config, Some(Ok(config)) if config.customized)
    }

    fn update(&mut self, ui: &Ui, keys: Option<Vec<ovenling_hotkeys::KeyChord>>) {
        use parchment_sync::{background::quick, shortcuts};
        match shortcuts::save(keys) {
            Ok(saved) => {
                self.config = Some(Ok(saved));
                self.error = quick::ensure_listener().err().map(|e| e.to_string());
                self.next_check = Some(Instant::now() + Duration::from_secs(2));
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn show(&mut self, ui: &mut Ui, terms: &[&str]) -> bool {
        use ovenling_shortcut_editor::Edit;
        let Some(config) = &self.config else {
            return false;
        };
        let mut text = String::from("global shortcuts quick capture inbox write note task");
        if let Ok(config) = config {
            if config.keys.is_empty() {
                text.push_str(" unbound");
            }
            for key in &config.keys {
                text.push(' ');
                text.push_str(&key.to_string().to_lowercase());
            }
        }
        if !terms.iter().all(|term| text.contains(term)) {
            self.recorder.close();
            return false;
        }
        dialog::section(ui, "Global shortcuts");
        match config {
            Ok(config) => {
                let hint = if config.inherited.is_empty() {
                    "Unbound".to_owned()
                } else {
                    config
                        .inherited
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let (edit, reset) = ovenling_ui::reset_row(ui, config.customized, &hint, |ui| {
                    self.recorder
                        .row(ui, parchment_sync::shortcuts::QUICK, &config.keys, |key| {
                            ovenling_hotkeys::ShortcutCheck::start(
                                parchment_sync::paths::APP_ID,
                                parchment_sync::shortcuts::QUICK.label,
                                key,
                            )
                        })
                });
                if reset.clicked() {
                    self.recorder.close();
                    self.update(ui, None);
                } else if let Some(edit) = edit {
                    self.update(
                        ui,
                        match edit {
                            Edit::Set(value) => Some(value),
                            Edit::Restore => None,
                        },
                    );
                }
            }
            Err(message) => {
                ui.colored_label(ui.visuals().error_fg_color, message.as_str());
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_space(6.);
        true
    }
}

impl Recorder {
    #[cfg(any(target_os = "linux", windows))]
    pub(super) fn active(&self) -> bool {
        self.editing.is_some() || self.recording.is_some() || self.global.recorder.is_open()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn recording_window(&mut self, frame: &eframe::Frame) {
        if let Some(window) = frame.winit_window() {
            self.global
                .recorder
                .recording_window(window.clone(), window.as_ref());
        }
    }

    fn cancel(&mut self) {
        self.recording = None;
        self.error = None;
    }

    fn assign(&mut self, bindings: &mut Bindings, action: Action, chord: Option<Chord>) {
        match bindings.set(action, chord) {
            Ok(()) => self.cancel(),
            Err(reason) => self.error = Some((action, reason)),
        }
    }

    // Run before the notebook handles shortcuts, including Undo and zoom.
    // Native clipboard accelerators may arrive only as Copy, Cut or Paste.
    pub(super) fn capture(&mut self, ctx: &egui::Context, bindings: &mut Bindings) {
        #[cfg(not(target_os = "android"))]
        if self.global.recorder.is_open() {
            self.recording = None;
            if self.global.recorder.recording() {
                ctx.input_mut(|input| {
                    for event in &mut input.events {
                        if matches!(event, Event::PasteImage(_)) {
                            *event = Event::Paste(String::new());
                        }
                    }
                    input
                        .events
                        .retain(|e| !matches!(e, Event::Ime(_) | Event::MiddleClickPaste { .. }));
                });
            }
            self.global.recorder.input(ctx);
            return;
        }
        let Some(action) = self.recording else {
            return;
        };
        let mut pressed = None;
        let mut cancel = false;
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                let pair = match event {
                    Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } => (*key, *modifiers),
                    Event::Copy => (Key::C, Modifiers::COMMAND),
                    Event::Cut => (Key::X, Modifiers::COMMAND),
                    Event::Paste(_) | Event::PasteImage(_) => (Key::V, Modifiers::COMMAND),
                    Event::Key { .. }
                    | Event::Text(_)
                    | Event::Ime(_)
                    | Event::MiddleClickPaste { .. } => return false,
                    Event::WindowFocused(false) => {
                        cancel = true;
                        return true;
                    }
                    _ => return true,
                };
                cancel |= pair.0 == Key::Escape;
                pressed.get_or_insert(pair);
                false
            });
        });
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if cancel {
            self.cancel();
        } else if let Some((key, modifiers)) = pressed {
            self.assign(bindings, action, Some(Chord::new(key, modifiers)));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, bindings: &mut Bindings) {
        #[cfg(not(target_os = "android"))]
        self.global.refresh(ui);
        #[cfg(not(target_os = "android"))]
        let customized = self.global.customized();
        #[cfg(target_os = "android")]
        let customized = false;
        ui.horizontal(|ui| {
            let search = theme::search_field(&mut self.query, "Find a command or shortcut…")
                .margin(egui::Margin {
                    left: 30,
                    ..egui::Margin::symmetric(7, 5)
                })
                .desired_width((ui.available_width() - ui.spacing().item_spacing.x - 80.).max(64.));
            let field = ui.add(search).accessible_name("Filter shortcuts");
            let center = egui::pos2(field.rect.left() + 16., field.rect.center().y);
            theme::icon(ui, Icon::Search, 15.)
                .tint(theme::palette().muted)
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(center, egui::Vec2::splat(15.)),
                );
            if field.changed() {
                self.cancel();
            }
            if ui
                .add_enabled(
                    customized || *bindings != Bindings::default(),
                    Button::new(RichText::new("Reset all").size(13.5)).min_size(vec2(80., 30.)),
                )
                .on_hover_text("Restore all default shortcuts")
                .clicked()
            {
                self.cancel();
                *bindings = Bindings::default();
                #[cfg(not(target_os = "android"))]
                if customized {
                    self.global.recorder.close();
                    self.global.update(ui, None);
                }
            }
        });
        let query = self.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        #[cfg(not(target_os = "android"))]
        let global_match = self.global.show(ui, &terms);
        #[cfg(target_os = "android")]
        let global_match = false;
        ui.spacing_mut().item_spacing.y = 2.;
        let mut group = "";
        for &action in Action::ALL {
            let shortcut = bindings.label(action);
            if !terms.is_empty() {
                let text = format!(
                    "{} {} {} {shortcut}",
                    action.group(),
                    action.label(),
                    action.keywords()
                )
                .to_lowercase();
                if !terms.iter().all(|&term| text.contains(term)) {
                    continue;
                }
            }
            if group != action.group() {
                ui.add_space(10.);
                if !group.is_empty() {
                    ui.separator();
                    ui.add_space(4.);
                }
                group = action.group();
                dialog::section(ui, group);
                ui.add_space(3.);
            }
            ui.push_id(action.label(), |ui| {
                self.row(ui, bindings, action, &shortcut)
            });
        }
        if !global_match && group.is_empty() {
            #[cfg(any(target_os = "linux", windows))]
            if ovenling_ui::empty(
                ui,
                "No matching shortcuts",
                "Try another command or key.",
                Some("Clear search"),
            ) {
                self.query.clear();
            }
            #[cfg(not(any(target_os = "linux", windows)))]
            ui.vertical_centered(|ui| {
                ui.add_space(28.);
                ui.add(theme::icon(ui, Icon::Glyph("keyboard"), 24.).tint(theme::palette().muted));
                ui.add_space(6.);
                dialog::section(ui, "No matching shortcuts");
                if ui
                    .add(
                        Button::new(RichText::new("Clear search").color(theme::palette().accent))
                            .frame_when_inactive(false),
                    )
                    .clicked()
                {
                    self.query.clear();
                }
            });
        }
        #[cfg(any(target_os = "linux", windows))]
        self.edit_dialog(ui.ctx(), bindings);
    }

    #[cfg(any(target_os = "linux", windows))]
    fn edit_dialog(&mut self, ctx: &egui::Context, bindings: &mut Bindings) {
        use ovenling_ui::ShortcutAction;
        let Some(action) = self.editing else { return };
        let key = bindings.label(action);
        let keys = if key.is_empty() {
            Vec::new()
        } else {
            vec![key]
        };
        let error = self
            .error
            .as_ref()
            .filter(|(a, _)| *a == action)
            .map(|(_, s)| s.as_str());
        let modal = egui::Modal::new(egui::Id::unique("local-shortcut")).show(ctx, |ui| {
            ovenling_ui::settings_style(ui.style_mut(), !theme::light());
            ovenling_ui::shortcut_form(ui, action.label(), &keys, self.recording.is_some(), error)
        });
        if modal.should_close() || matches!(modal.inner, Some(ShortcutAction::Done)) {
            self.cancel();
            self.editing = None;
            return;
        }
        match modal.inner {
            Some(ShortcutAction::Record) => {
                self.cancel();
                self.recording = Some(action);
            }
            Some(ShortcutAction::Cancel) => self.cancel(),
            Some(ShortcutAction::Remove(_) | ShortcutAction::Unbind) => {
                self.assign(bindings, action, None)
            }
            Some(ShortcutAction::Restore) => self.assign(bindings, action, action.default_chord()),
            _ => {}
        }
    }

    fn row(&mut self, ui: &mut Ui, bindings: &mut Bindings, action: Action, shortcut: &str) {
        let compact = ui.available_width() < 340.0;
        let active = self.recording == Some(action);
        let custom = bindings.custom(action);
        let label = action.label();
        let gap = 5.0;
        let width = ui.available_width();
        let icon_space = 2.0 * (dialog::ICON_BUTTON_SIZE + gap);
        let key_width = if compact {
            (width - icon_space).max(44.0)
        } else {
            126.0
        };
        ui.spacing_mut().item_spacing = vec2(gap, 2.0);
        ui.spacing_mut().interact_size.y = dialog::ICON_BUTTON_SIZE;
        let name = |ui: &mut Ui| {
            ui.add(theme::icon(ui, action.icon(), 15.0).tint(if active {
                theme::palette().accent
            } else {
                theme::palette().muted
            }));
            ui.add_space(3.);
            ui.add(
                egui::Label::new(RichText::new(label).size(13.5))
                    .selectable(false)
                    .truncate(),
            )
            .on_hover_text(label);
        };
        let display = if active {
            "Press keys…"
        } else if shortcut.is_empty() {
            if cfg!(any(target_os = "linux", windows)) {
                "Unbound"
            } else {
                "Assign"
            }
        } else {
            shortcut
        };
        #[cfg(not(any(target_os = "linux", windows)))]
        let tint = if active || custom {
            theme::palette().accent
        } else if shortcut.is_empty() {
            theme::palette().muted
        } else {
            theme::palette().ink
        };
        // The binding is the only control every row has. Anchor it on the
        // right and let optional actions occupy the gap towards the label.
        let mut controls = |ui: &mut Ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                #[cfg(not(any(target_os = "linux", windows)))]
                let button = Button::new(RichText::new(display).color(tint).size(13.0))
                    .frame_when_inactive(active || !shortcut.is_empty())
                    .selected(active)
                    .truncate();
                #[cfg(not(any(target_os = "linux", windows)))]
                let key = ui.add_sized([key_width, dialog::ICON_BUTTON_SIZE], button);
                #[cfg(any(target_os = "linux", windows))]
                let key = ovenling_ui::keycap(ui, display, active);
                let key = key
                    .accessible_name(format!("{label} shortcut · {display}"))
                    .on_hover_text(if active {
                        format!("Cancel recording for {label}")
                    } else {
                        format!("Set shortcut for {label}")
                    })
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if key.clicked() {
                    key.surrender_focus();
                    self.cancel();
                    #[cfg(any(target_os = "linux", windows))]
                    {
                        self.editing = Some(action);
                    }
                    #[cfg(not(any(target_os = "linux", windows)))]
                    if !active {
                        self.recording = Some(action);
                    }
                } else if !cfg!(any(target_os = "linux", windows))
                    && active
                    && key.clicked_elsewhere()
                {
                    self.cancel();
                }
                if shortcut.is_empty() {
                    ui.add_space(dialog::ICON_BUTTON_SIZE + gap);
                } else if dialog::icon_button(
                    ui,
                    Icon::X,
                    &format!("Clear shortcut for {label}"),
                    true,
                )
                .clicked()
                {
                    self.cancel();
                    self.assign(bindings, action, None);
                }
                #[cfg(any(target_os = "linux", windows))]
                {
                    let default = action.default_chord();
                    let hint = default
                        .map_or_else(|| "Unbound".to_owned(), |chord| chord.label().to_owned());
                    if ovenling_ui::reset(ui, custom, &hint)
                        .accessible_name(format!("Reset {label}"))
                        .clicked()
                    {
                        self.cancel();
                        self.assign(bindings, action, default);
                    }
                }
                #[cfg(not(any(target_os = "linux", windows)))]
                if custom {
                    let default = action.default_chord();
                    let hint = default.map_or_else(
                        || format!("Reset {label} to unassigned"),
                        |chord| format!("Reset {label} to {}", chord.label()),
                    );
                    if dialog::icon_button(ui, Icon::Reset, &hint, true).clicked() {
                        self.cancel();
                        self.assign(bindings, action, default);
                    }
                }
            });
        };
        if compact {
            ui.horizontal(name);
            ui.horizontal(controls);
            ui.add_space(4.);
        } else {
            ui.horizontal(|ui| {
                let column = width - key_width - icon_space - gap;
                ui.allocate_ui_with_layout(
                    vec2(column, dialog::ICON_BUTTON_SIZE),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_width(column);
                        name(ui);
                    },
                );
                controls(ui);
            });
        }
        #[cfg(any(target_os = "linux", windows))]
        if self.editing.is_some() {
            return;
        }
        if let Some((_, reason)) = self.error.as_ref().filter(|(id, _)| *id == action) {
            ui.label(
                RichText::new(reason)
                    .color(theme::palette().danger)
                    .size(13.0),
            );
        } else if self.recording == Some(action) {
            ui.label(
                RichText::new("Press Ctrl or Alt with a key, or F1–F12. Esc cancels.")
                    .size(12.5)
                    .color(theme::palette().muted),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        }
    }

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn local_dialog_waits_for_explicit_recording_and_keeps_the_binding_on_escape() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut bindings = Bindings::default();
        let mut recorder = Recorder {
            editing: Some(Action::Settings),
            ..Default::default()
        };
        let mut frame = |recorder: &mut Recorder, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |_| {
                    recorder.capture(&ctx, &mut bindings);
                    recorder.edit_dialog(&ctx, &mut bindings);
                },
            )
            .drop_without_applying_deltas();
        };
        frame(&mut recorder, vec![]);
        frame(&mut recorder, vec![key(Key::J, Modifiers::CTRL)]);
        assert!(recorder.recording.is_none());
        recorder.recording = recorder.editing;
        frame(&mut recorder, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(recorder.recording.is_none() && recorder.editing.is_some());
        frame(&mut recorder, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(recorder.editing.is_none());
        assert_eq!(bindings, Bindings::default());
    }
    #[test]
    fn capture_consumes_typing_conflicts_clipboard_and_escape_before_dispatch() {
        let ctx = egui::Context::default();
        let mut bindings = Bindings::default();
        let mut recorder = Recorder {
            recording: Some(Action::Settings),
            ..Default::default()
        };
        let frame = |recorder: &mut Recorder, bindings: &mut Bindings, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |_| {
                    recorder.capture(&ctx, bindings);
                    assert!(!ctx.input(|i| i.events.iter().any(|event| matches!(
                        event,
                        Event::Key { .. } | Event::Text(_) | Event::Paste(_)
                    ))));
                },
            )
            .drop_without_applying_deltas();
        };
        frame(
            &mut recorder,
            &mut bindings,
            vec![key(Key::J, Modifiers::NONE), Event::Text("j".into())],
        );
        assert!(recorder.error.is_some());
        frame(
            &mut recorder,
            &mut bindings,
            vec![key(Key::K, Modifiers::COMMAND)],
        );
        assert!(
            recorder
                .error
                .as_ref()
                .unwrap()
                .1
                .contains(Action::Search.label())
        );
        frame(
            &mut recorder,
            &mut bindings,
            vec![Event::Paste("text".into())],
        );
        assert_eq!(bindings, Bindings::default());
        assert_eq!(recorder.recording, Some(Action::Settings));
        frame(
            &mut recorder,
            &mut bindings,
            vec![key(Key::Escape, Modifiers::NONE)],
        );
        assert!(recorder.recording.is_none() && recorder.error.is_none());
        recorder.recording = Some(Action::Settings);
        frame(
            &mut recorder,
            &mut bindings,
            vec![key(Key::F8, Modifiers::NONE)],
        );
        assert_eq!(
            bindings.action(Key::F8, Modifiers::NONE),
            Some(Action::Settings)
        );
        assert!(recorder.recording.is_none() && recorder.error.is_none());
    }
}
