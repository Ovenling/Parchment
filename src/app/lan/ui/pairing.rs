//! Local identity, known peers and nearby devices share one settings pane.
use super::*;
use egui::{Color32, Sense};

fn local_icon(ui: &Ui) -> Icon {
    if cfg!(target_os = "android") {
        Icon::Glyph(if theme::phone(ui.ctx()) {
            "smartphone"
        } else {
            "tablet"
        })
    } else {
        Icon::Glyph("monitor")
    }
}

fn status(ui: &mut Ui, text: &str, color: Color32) {
    let marker = |ui: &mut Ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(9., 10.), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.7, color);
    };
    let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
    if !rtl {
        marker(ui);
    }
    ui.label(
        RichText::new(text)
            .size(14.)
            .color(theme::palette().nav_text),
    );
    if rtl {
        marker(ui);
    }
}

fn device_name(ui: &mut Ui, name: &str, width: f32) {
    ui.add(theme::icon(ui, local_icon(ui), 24.).tint(theme::palette().ink));
    ui.allocate_ui_with_layout(
        vec2(width.max(1.), 43.),
        Layout::top_down(Align::Min),
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ui.add(Label::new(RichText::new(name).font(bold(16.))).truncate())
                .on_hover_text(name);
            settings::hint(ui, "This device");
        },
    );
}

impl Lan {
    fn rename_form(&mut self, ui: &mut Ui) -> Option<Action> {
        let name = self.editing_name.as_mut()?;
        let mut action = None;
        dialog::section(ui, "Device name");
        let response = ui
            .add(theme::search_field(name, "Device name").char_limit(97))
            .accessible_name("Device name");
        let valid = valid_name(name);
        if !valid {
            settings::hint(
                ui,
                "Use a name of up to 96 bytes without control characters.",
            );
        }
        ui.horizontal(|ui| {
            if primary(ui, "Save name", valid)
                || (valid && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
            {
                action = Some(Action::Rename);
            }
            if ui.button("Cancel").clicked() {
                self.editing_name = None;
            }
        });
        action
    }

    pub(super) fn identity(&mut self, ui: &mut Ui, summary: (&str, Color32)) -> Option<Action> {
        if self.editing_name.is_some() {
            return self.rename_form(ui);
        }
        let mut action = None;
        let configured = self.profile.is_some();
        let (text, color) = summary;
        let compact = configured && ui.available_width() < 405.;
        let name = self
            .profile
            .as_ref()
            .map_or(self.name.as_str(), Profile::name);
        let running = self.busy();
        let can_cancel = !self.committing();
        let sync = |ui: &mut Ui, action: &mut Option<Action>| {
            let (icon, hint) = if running {
                (Icon::Glyph("x"), "Cancel sync")
            } else {
                (Icon::RefreshCw, "Sync now")
            };
            let side = if theme::touch(ui.ctx()) {
                dialog::TOUCH_SIZE
            } else {
                34.
            };
            if ui
                .add_enabled(
                    can_cancel,
                    Button::image(theme::icon(ui, icon, 17.).tint(theme::palette().ink))
                        .min_size(egui::Vec2::splat(side))
                        .stroke(Stroke::new(1., theme::palette().line))
                        .corner_radius(7),
                )
                .accessible_name(hint)
                .on_hover_text(hint)
                .clicked()
            {
                *action = Some(if running { Action::Cancel } else { Action::Run });
            }
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            let remaining = if !configured || compact { 93. } else { 293. };
            device_name(ui, name, ui.available_width() - remaining);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if configured && !compact {
                    sync(ui, &mut action);
                    ui.allocate_ui_with_layout(
                        vec2(148., 30.),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            status(ui, text, color);
                        },
                    )
                    .response
                    .on_hover_text(self.status.as_deref().unwrap_or(text));
                }
                if dialog::touch_icon_button(ui, Icon::Pencil, "Rename this device", true).clicked()
                {
                    self.editing_name = Some(name.to_owned());
                }
            });
        });
        if compact {
            ui.horizontal(|ui| {
                status(ui, text, color);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    sync(ui, &mut action)
                });
            })
            .response
            .on_hover_text(self.status.as_deref().unwrap_or(text));
        }
        action
    }

    pub(super) fn device_list(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let peers = self
            .profile
            .as_ref()
            .map(Profile::peers)
            .unwrap_or_default();
        if peers.is_empty() {
            return None;
        }
        title(ui, Icon::Link, "Linked devices");
        for (id, peer) in peers {
            ui.push_id(id, |ui| {
                let online = self.presence.recent(id);
                let (state, color) = if online {
                    ("Online", theme::palette().success)
                } else {
                    ("Offline", theme::palette().muted)
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.;
                    ui.add(theme::icon(ui, Icon::Glyph("monitor-smartphone"), 21.).tint(theme::palette().nav_text));
                    let name = format!("{} · {state}", peer.name);
                    let width = (ui.available_width() - 136.).max(1.);
                    ui.allocate_ui_with_layout(vec2(width, 32.), Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(&peer.name).font(bold(15.))).truncate())
                            .accessible_name(&name).on_hover_text(&name);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        menu::trigger(chrome_button(ui, Icon::Ellipsis))
                            .ui(ui, |ui| {
                                if menu::danger(ui, Icon::Glyph("unplug"), "Remove device…").clicked() {
                                    self.confirm_forget = false;
                                    self.confirm_revoke = Some(id);
                                    ui.close();
                                }
                            }).0.accessible_name(format!("Options for {}", peer.name)).on_hover_text("Device options");
                        ui.add_space(8.);
                        status(ui, state, color);
                    });
                });
                if self.confirm_revoke == Some(id) {
                    settings::hint(ui, "This device keeps its local copy. Removal takes effect on other devices when they next sync.");
                    ui.horizontal_wrapped(|ui| {
                        if dialog::danger(ui, "Revoke access").clicked() {
                            action = Some(Action::Revoke(id));
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_revoke = None;
                        }
                    });
                }
            });
        }
        ui.separator();
        action
    }

    pub(super) fn nearby_devices(&self, ui: &mut Ui, workspace: &str) -> Option<Action> {
        title(ui, Icon::Glyph("radio"), "Nearby devices");
        if let Some(reason) = self.pairing_notice {
            settings::hint(ui, &reason.to_string());
        }
        if let Some(error) = &self.scan_error {
            settings::hint(ui, error);
            return None;
        }
        if self.nearby.is_empty() {
            settings::hint(
                ui,
                "Open LAN sync on another device on this network to find it here.",
            );
            return None;
        }
        settings::hint(
            ui,
            &format!(
                "Choose which device should receive “{workspace}”. To receive a copy here, start sharing on the other device."
            ),
        );
        let mut action = None;
        let mut duplicate = false;
        for peer in &self.nearby {
            let ambiguous = self.ambiguous(peer);
            duplicate |= ambiguous;
            ui.push_id(peer.id(), |ui| {
                let device = |ui: &mut Ui| {
                    ui.add(
                        theme::icon(ui, Icon::Glyph("monitor-smartphone"), 21.)
                            .tint(theme::palette().nav_text),
                    );
                    ui.add(Label::new(RichText::new(peer.name()).font(bold(15.))).wrap());
                };
                let height = if theme::touch(ui.ctx()) {
                    dialog::TOUCH_SIZE
                } else {
                    34.
                };
                let mut share = |ui: &mut Ui| {
                    if ui
                        .add_enabled(
                            !ambiguous && !self.busy() && self.editing_name.is_none(),
                            Button::new("Share workspace").min_size(vec2(0., height)),
                        )
                        .accessible_name(format!("Share workspace with {}", peer.name()))
                        .clicked()
                    {
                        action = Some(Action::Invite(peer.id()));
                    }
                };
                if ui.available_width() < 360. {
                    ui.horizontal(device);
                    share(ui);
                } else {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), height),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            share(ui);
                            ui.with_layout(Layout::left_to_right(Align::Center), device);
                        },
                    );
                }
            });
        }
        if duplicate {
            settings::hint(
                ui,
                "Two devices have the same name. Rename one before sharing.",
            );
        }
        action
    }
}

impl Pairing {
    pub(super) fn countdown(&self, ui: &mut Ui) {
        let left = self
            .until
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil() as u64;
        settings::hint(ui, &format!("Request expires in {left} s"));
    }

    pub(super) fn direction(&self, ui: &mut Ui, local: &str) {
        let local = format!("{local} (this device)");
        let peer = self.peer.as_str();
        let (from, to) = match self.step {
            Step::Incoming(_) | Step::Waiting | Step::Options(_) | Step::Receiving => {
                (peer, local.as_str())
            }
            Step::Connecting
            | Step::Confirm(_)
            | Step::Reviewing
            | Step::Preparing
            | Step::Sending => (local.as_str(), peer),
        };
        ui.label(format!("From {from}"));
        ui.label(format!("To {to}"));
    }

    pub(super) fn panel(&self, ui: &mut Ui, workspace: &str, local: &str) -> Option<Action> {
        let peer = &self.peer;
        // A pointer press in the waiting state cannot approve the next step.
        ui.push_id(std::mem::discriminant(&self.step), |ui| {
            let mut action = None;
            settings::group(ui, |ui| {
                let heading = match self.step {
                    Step::Incoming(_) => "Receive a workspace?",
                    Step::Waiting => "Workspace invitation",
                    Step::Confirm(_) => "Share workspace?",
                    Step::Connecting | Step::Reviewing => "Share workspace",
                    _ => "Sharing workspace",
                };
                title(ui, Icon::Glyph("monitor-smartphone"), heading);
                self.direction(ui, local);
                let buttons = match &self.step {
                    Step::Incoming(_) => {
                        settings::hint(ui, "Accept to review the workspace before downloading it.");
                        Some(("Accept", Action::Accept, "Decline"))
                    }
                    Step::Confirm(_) => {
                        ui.label(format!(
                            "{peer} accepted. Send a linked copy of “{workspace}”?"
                        ));
                        Some(("Confirm", Action::Confirm, "Cancel"))
                    }
                    step => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(match step {
                                Step::Connecting => "Waiting for acceptance…",
                                Step::Waiting => "Waiting for confirmation…",
                                Step::Reviewing => "Waiting for the recipient to join…",
                                Step::Preparing => "Preparing workspace…",
                                Step::Sending => "Sending workspace…",
                                _ => unreachable!("The join form has its own panel"),
                            });
                        });
                        None
                    }
                };
                if !matches!(self.step, Step::Preparing | Step::Sending) {
                    self.countdown(ui);
                    ui.horizontal_wrapped(|ui| {
                        let cancel = if let Some((label, choice, cancel)) = buttons {
                            if primary(ui, label, true) {
                                action = Some(choice);
                            }
                            cancel
                        } else {
                            "Cancel"
                        };
                        if ui.button(cancel).clicked() {
                            action = Some(Action::Cancel);
                        }
                    });
                }
            });
            action
        })
        .inner
    }
}
