use super::*;
use egui::{CornerRadius, Rect, Sense, UiBuilder, pos2};

impl Lan {
    fn join_back(&mut self) {
        if self.import_review.take().is_none() {
            self.clear_join();
        }
        self.error = None;
    }

    pub(super) fn join_sheet(&mut self, ui: &mut Ui, workspace: &str) -> Option<Action> {
        let busy = self.job.is_some();
        if !busy
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            self.join_back();
            return None;
        }
        let reviewing = self.import_review.is_some();
        let phone = theme::phone(ui.ctx());
        let mut bounds = ui.available_rect_before_wrap();
        if phone {
            let sheet = bounds.shrink(0.5);
            ui.painter().rect(
                sheet,
                CornerRadius {
                    nw: 18,
                    ne: 18,
                    sw: 11,
                    se: 11,
                },
                theme::palette().surface,
                Stroke::new(1., theme::palette().line),
                egui::StrokeKind::Inside,
            );
            let grip =
                Rect::from_center_size(pos2(sheet.center().x, sheet.top() + 14.), vec2(44., 4.));
            let handle = ui
                .interact(
                    grip.expand2(vec2(42., 11.)),
                    ui.scope_id().with("dismiss-join"),
                    Sense::click_and_drag(),
                )
                .accessible_name("Dismiss join sheet");
            ui.painter().rect_filled(
                grip,
                2,
                if handle.hovered() {
                    theme::palette().ink
                } else {
                    theme::palette().muted
                },
            );
            if !busy
                && (handle.clicked()
                    || (handle.dragged() && handle.total_drag_delta().is_some_and(|d| d.y > 34.)))
            {
                self.clear_join();
                return None;
            }
            bounds.min += vec2(18., 27.);
            bounds.max -= vec2(18., 12.);
        }
        let mut pane = ui.new_child(
            UiBuilder::new()
                .id_salt(("join-step", reviewing))
                .max_rect(bounds)
                .layout(Layout::top_down(Align::Min)),
        );
        pane.shrink_clip_rect(bounds.expand(1.));
        egui::ScrollArea::vertical().id_salt(("join-body", self.error.is_some())).auto_shrink([false, false])
            .show(&mut pane, |ui| {
                if busy {
                    if let Some(pair) = self.pairing.as_deref() {
                        pair.direction(ui, &self.name);
                    }
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if reviewing {
                            "Joining and merging…"
                        } else { "Creating a linked copy…" });
                    });
                    return None;
                }
                let back = ui.horizontal(|ui| {
                    let back = dialog::touch_icon_button(ui,
                        Icon::Glyph("arrow-left"), "Back", true).clicked();
                    let title = if reviewing { "Review merge" } else { "Receive workspace" };
                    ui.label(RichText::new(title).font(bold(21.)));
                    back
                }).inner;
                if back {
                    self.join_back();
                    return None;
                }
                self.error_banner(ui);
                let pair = self.pairing.as_deref()?;
                let Step::Options(options) = &pair.step else { return None };
                let info = options.info();
                pair.countdown(ui);
                if let Some(review) = self.import_review.as_mut() {
                    return review_merge(ui, info, review);
                }
                ui.horizontal_wrapped(|ui| {
                    ui.add(theme::icon(ui, Icon::Glyph("panels-top-left"), 18.).tint(theme::palette().accent));
                    ui.label(RichText::new(&info.name).font(bold(16.)));
                });
                pair.direction(ui, &self.name);
                dialog::segmented(ui, &mut self.merge, &[(false, "Keep separate", None),(true,"Merge",None)]);
                if self.merge {
                    settings::hint(ui, &format!("Copy your local “{workspace}” into the workspace on {}. You’ll review what will be shared before joining.",info.device));
                } else {
                    settings::hint(ui, &format!("Download a linked copy. Nothing from your local “{workspace}” will be shared."));
                }
                self.confirm_join(ui)
            }).inner
    }

    fn confirm_join(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        ui.vertical(|ui| {
            if settings::toggle(ui, "Protect this copy with a password", self.set_password) {
                self.set_password = !self.set_password;
                if !self.set_password {
                    self.password = Default::default();
                    self.confirm = Default::default();
                }
            }
            if self.set_password {
                settings::hint(
                    ui,
                    "Choose a password for this device. Other devices keep their own settings.",
                );
                if ui.available_width() >= 405. {
                    ui.columns(2, |cols| {
                        secret(
                            &mut cols[0],
                            "New password",
                            theme::search_field(&mut self.password, "New password"),
                        );
                        secret(
                            &mut cols[1],
                            "Confirm password",
                            theme::search_field(&mut self.confirm, "Confirm password"),
                        );
                    });
                } else {
                    secret(
                        ui,
                        "New password",
                        theme::search_field(&mut self.password, "New password"),
                    );
                    secret(
                        ui,
                        "Confirm password",
                        theme::search_field(&mut self.confirm, "Confirm password"),
                    );
                }
                if !self.password.is_empty() && self.password.trim().is_empty() {
                    ui.colored_label(
                        theme::palette().danger,
                        "Enter a password with more than spaces.",
                    );
                } else if !self.confirm.is_empty() && self.password != self.confirm {
                    ui.colored_label(theme::palette().danger, "The passwords don’t match.");
                }
            }
            let ready = self.validate_copy_password().is_ok();
            let submit = if self.merge {
                "Review merge"
            } else {
                "Create linked copy"
            };
            if ui
                .add_enabled(
                    ready,
                    Button::new((
                        egui::Atom::grow(),
                        RichText::new(submit)
                            .font(bold(15.))
                            .color(theme::palette().on_primary),
                        egui::Atom::grow(),
                    ))
                    .fill(theme::palette().primary)
                    .min_size(vec2(ui.available_width(), 42.)),
                )
                .accessible_name(submit)
                .clicked()
            {
                action = Some(if self.merge {
                    Action::ReviewMerge
                } else {
                    Action::Join
                });
            }
        });
        action
    }
}

/// A separate, explicit confirmation ties consent to the exact source snapshot.
fn review_merge(
    ui: &mut Ui,
    destination: &sync::WorkspaceInfo,
    review: &mut ImportReview,
) -> Option<Action> {
    let source = review.source.name();
    let counts = review.counts;
    let target = &destination.name;
    ui.label(RichText::new(format!("From “{source}” on this device")).font(bold(15.)));
    ui.label(
        RichText::new(format!("Into “{target}” on {}", destination.device))
            .color(theme::palette().accent)
            .font(bold(15.)),
    );
    ui.label("All current and future members of the shared workspace can read this content. You cannot recall copies they receive.");
    settings::group(ui, |ui| {
        ui.spacing_mut().interact_size.y = 19.;
        ui.spacing_mut().item_spacing.y = 4.;
        for (label, count) in [
            ("Pages", counts.pages),
            ("Databases", counts.databases),
            ("Records", counts.records),
            ("Attachments", counts.attachments),
            ("Templates", counts.templates),
            ("Saved searches", counts.searches),
            ("Reminders", counts.reminders),
            ("Automations (disabled)", counts.automations),
        ] {
            if count > 0 || matches!(label, "Pages" | "Databases" | "Attachments") {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(count.to_string()).font(bold(15.)));
                    });
                });
            }
        }
    });
    ui.label("Pages with the same title stay separate. Links, relations and favorites follow their copies. The shared workspace keeps its own inbox, daily notes setup and AI prompt.");
    settings::hint(
        ui,
        &format!(
            "Trash ({} items), private chats, history, settings and unlock methods stay local.",
            counts.trash
        ),
    );
    ui.label("You can still open the original in Workspaces. Only edits to the linked copy sync with the other devices.");
    ui.separator();
    ui.checkbox(
        &mut review.consent,
        "I want to share this content with all linked devices.",
    );
    if ui
        .add_enabled(
            review.consent,
            Button::new((
                egui::Atom::grow(),
                RichText::new("Merge and sync")
                    .font(bold(15.))
                    .color(theme::palette().on_primary),
                egui::Atom::grow(),
            ))
            .fill(theme::palette().primary)
            .min_size(vec2(ui.available_width(), 42.)),
        )
        .accessible_name("Merge and sync")
        .clicked()
    {
        return Some(Action::Join);
    }
    None
}
