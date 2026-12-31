//! Settings owns the scroll area. This pane only edits the current form and
//! emits explicit actions for the notebook to apply.
use super::*;
use crate::sync::merge::Side;
use egui::{Label, Stroke, vec2};

mod join;
mod pairing;
#[cfg(test)]
mod pairing_tests;

fn title(ui: &mut Ui, icon: Icon, text: &str) {
    ui.horizontal(|ui| {
        ui.add(theme::icon(ui, icon, 16.).tint(theme::palette().accent));
        ui.add(
            Label::new(
                RichText::new(text)
                    .font(bold(14.))
                    .color(theme::palette().ink),
            )
            .wrap(),
        );
    });
}

fn primary(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| dialog::primary(ui, label))
        .inner
        .clicked()
}

// Do not retain local passwords in the form's undo history.
fn secret(ui: &mut Ui, label: &str, field: TextEdit<'_>) {
    let mut edit = field.password(true).id_salt(label).show(ui);
    let response = edit.response.response.accessible_name(label);
    edit.state.clear_undoer();
    edit.state.store(ui.ctx(), response.id);
}

impl Lan {
    fn error_banner(&mut self, ui: &mut Ui) {
        if let Some(error) = &self.error {
            let mut dismiss = false;
            settings::group(ui, |ui| {
                #[cfg(any(target_os = "linux", windows))]
                ovenling_ui::banner(ui, ovenling_ui::Severity::Error, error);
                #[cfg(not(any(target_os = "linux", windows)))]
                ui.colored_label(theme::palette().danger, error);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy error").clicked() {
                        ui.ctx().copy_text(error.clone());
                    }
                    dismiss = ui.button("Dismiss").clicked();
                });
            });
            if dismiss {
                self.error = None;
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        summary: (&str, egui::Color32),
        workspace: &str,
    ) -> Option<Action> {
        ui.spacing_mut().item_spacing = vec2(7., 8.);
        if self.joining_workspace() {
            return self.join_sheet(ui, workspace);
        }
        self.error_banner(ui);
        if let Some(review) = self.review.as_deref_mut() {
            return review_changes(ui, review);
        }
        if self.invalid_profile || self.profile.as_ref().is_some_and(Profile::revoked) {
            settings::group(ui, |ui| {
                title(
                    ui,
                    Icon::Link,
                    if self.invalid_profile {
                        "Pairing unavailable"
                    } else {
                        "This device has been removed"
                    },
                );
                settings::hint(
                    ui,
                    "Your notes stay on this device. Disconnect this copy to pair again. Keep any offline edits you need.",
                );
            });
            return self.disconnect_controls(ui);
        }
        if let Some(pair) = self.pairing.as_deref() {
            return pair.panel(ui, workspace, &self.name);
        }
        let mut action = self.identity(ui, summary);
        ui.add_space(2.);
        ui.separator();
        action = self.device_list(ui).or(action);
        action = self.nearby_devices(ui, workspace).or(action);
        if self.profile.is_some() {
            ui.add_space(2.);
            ui.separator();
            if self.background.is_none() {
                if settings::toggle(ui, "Automatic sync", self.auto) {
                    action = Some(Action::Auto(!self.auto));
                }
            } else {
                settings::hint(ui, "Automatic sync is on while this workspace is open.");
            }
            action = self.background_controls(ui).or(action);
            action = self.disconnect_controls(ui).or(action);
        }
        action
    }

    fn disconnect_controls(&mut self, ui: &mut Ui) -> Option<Action> {
        if !self.confirm_forget {
            if dialog::danger(ui, "Disconnect this device…").clicked() {
                self.confirm_revoke = None;
                self.confirm_forget = true;
            }
            return None;
        }
        let mut action = None;
        settings::group(ui, |ui| {
            dialog::section(ui, "Disconnect this device?");
            settings::hint(
                ui,
                "Keep this local copy and remove its sync settings. Other devices can still sync with each other.",
            );
            ui.horizontal_wrapped(|ui| {
                if dialog::danger(ui, "Disconnect").clicked() {
                    action = Some(Action::Forget);
                }
                if ui.button("Cancel").clicked() {
                    self.confirm_forget = false;
                }
            });
        });
        action
    }

    fn background_controls(&mut self, ui: &mut Ui) -> Option<Action> {
        let enabled = self.background.is_some();
        let mut action = None;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            if settings::toggle(ui, "Sync in background", enabled) {
                self.confirm_forget = false;
                self.confirm_revoke = None;
                action = Some(Action::Background(!enabled));
            }
            settings::hint(
                ui,
                if self.protected {
                    "Sync encrypted changes while locked or closed. Unlock to merge them."
                } else {
                    "Keep syncing when Parchment is closed."
                },
            );
            #[cfg(target_os = "android")]
            if enabled && let Some(next) = self.mobile.status(ui) {
                action = Some(next);
            }
            #[cfg(not(target_os = "android"))]
            if enabled {
                ui.ctx().request_repaint_after(Duration::from_secs(3));
                ui.add_space(4.);
                #[cfg(windows)]
                if self.daemon_running {
                    settings::hint(ui, "Background sync is running in your Windows session.");
                } else if ui.button("Start background sync").clicked()
                    && let Err(error) = super::start_background_sync()
                {
                    self.error = Some(format!("{error:#}"));
                }
                #[cfg(not(windows))]
                if self.daemon_running {
                    settings::hint(ui, "Background service running.");
                } else {
                    ui.colored_label(theme::palette().danger, "Background service unavailable");
                    settings::hint(
                        ui,
                        "Start parchmentd.service for your user account to resume background sync.",
                    );
                }
            }
        });
        action
    }
}

fn version(ui: &mut Ui, side: Side, text: &str, choice: &mut Option<Side>) {
    let label = match side {
        Side::Local => "Version A",
        Side::Remote => "Version B",
    };
    let selected = *choice == Some(side);
    let color = if selected {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    let response = egui::Frame::new()
        .fill(if selected {
            theme::palette().tint
        } else {
            theme::palette().control
        })
        .stroke(Stroke::new(
            1.,
            if selected {
                theme::palette().accent
            } else {
                theme::palette().line
            },
        ))
        .corner_radius(7)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().max(1.));
            ui.spacing_mut().item_spacing.y = 3.;
            ui.horizontal(|ui| {
                let icon = if selected { "circle-check" } else { "circle" };
                ui.add(theme::icon(ui, Icon::Glyph(icon), 15.).tint(color));
                ui.add(
                    Label::new(RichText::new(label).font(bold(13.5)).color(color))
                        .selectable(false),
                );
            });
            let text = if text.trim().is_empty() {
                "Empty"
            } else {
                text
            };
            ui.add(
                Label::new(RichText::new(text).size(13.5))
                    .wrap()
                    .selectable(false),
            );
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            true,
            selected,
            format!("{label}, {text}"),
        )
    });
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            7,
            (1., theme::palette().accent),
            egui::StrokeKind::Inside,
        );
    }
    if response.clicked() {
        *choice = Some(side);
    }
}

fn review_changes(ui: &mut Ui, review: &mut sync::Review) -> Option<Action> {
    if review.whole {
        title(
            ui,
            Icon::Glyph("triangle-exclamation-point"),
            "Choose one workspace",
        );
        ui.colored_label(theme::palette().danger, "These changes cannot be combined. The selected workspace will replace the entire other copy. Changes unique to the other copy will be lost.");
    } else {
        title(ui, Icon::Glyph("git-merge"), "Review changes");
        settings::hint(
            ui,
            "Choose which changes to keep across all paired devices.",
        );
    }
    for (index, (conflict, choice)) in review.conflicts.iter().zip(&mut review.choices).enumerate()
    {
        ui.push_id(index, |ui| {
            settings::group(ui, |ui| {
                if !review.whole {
                    dialog::section(ui, &conflict.label);
                }
                if ui.available_width() >= 296. {
                    ui.columns(2, |cols| {
                        version(&mut cols[0], Side::Local, &conflict.local, choice);
                        version(&mut cols[1], Side::Remote, &conflict.remote, choice);
                    });
                } else {
                    version(ui, Side::Local, &conflict.local, choice);
                    version(ui, Side::Remote, &conflict.remote, choice);
                }
            });
        });
    }
    let chosen = review.choices.iter().flatten().count();
    let total = review.conflicts.len();
    if total > 1 {
        settings::hint(ui, &format!("{chosen} of {total} chosen"));
    }
    ui.horizontal_wrapped(|ui| {
        let label = if review.whole {
            "Use selected copy"
        } else {
            "Apply and sync"
        };
        if primary(ui, label, chosen == total && total != 0) {
            Some(Action::Resolve)
        } else if ui.button("Review later").clicked() {
            Some(Action::Discard)
        } else {
            None
        }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Rect};

    #[test]
    #[cfg(not(target_os = "android"))]
    fn background_sync_is_an_explicit_choice_for_configured_workspaces() -> Result<()> {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let mut lan = Lan {
            protected: true,
            ..Default::default()
        };
        let frame = |lan: &mut Lan, events| {
            let mut action = None;
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 800.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(320.);
                    if let Some(clicked) =
                        lan.show(ui, ("Reconnecting…", theme::palette().muted), "Test")
                    {
                        action = Some(clicked);
                    }
                },
            );
            let toggle = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter(|(_, node)| node.label() == Some("Sync in background"))
                .find_map(|(_, node)| node.bounds())
                .map(|b| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
            out.drop_without_applying_deltas();
            (toggle, action)
        };
        assert!(frame(&mut lan, vec![]).0.is_none());
        lan.profile = Some(Profile::new("127.0.0.1:35981".parse()?, "Phone".into())?);
        frame(&mut lan, vec![]);
        let (toggle, action) = frame(&mut lan, vec![]);
        assert!(action.is_none());
        let pos = toggle.expect("paired workspace offers background sync");
        let click = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(&mut lan, click(true));
        assert!(matches!(
            frame(&mut lan, click(false)).1,
            Some(Action::Background(true))
        ));
        assert!(lan.listener.is_none() && lan.background.is_none());
        Ok(())
    }
}
