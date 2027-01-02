//! Query editing, operator shortcuts and access to saved searches.
use super::*;

#[derive(Default)]
pub(super) struct Controls {
    pub step: isize,
    pub enter: Option<bool>,
    pub close: bool,
    pub replace: bool,
    pub ask: bool,
    pub changed: bool,
}

fn button(ui: &Ui, icon: Icon, label: &str, selected: bool) -> Button<'static> {
    let tint = if selected {
        theme::palette().accent
    } else {
        theme::palette().nav_text
    };
    let icon = theme::icon(ui, icon, 15.).tint(tint);
    let button = if label.is_empty() {
        Button::image(icon)
    } else {
        Button::new((icon, RichText::new(label).size(13.5).color(tint))).gap(6.)
    };
    button
        .frame_when_inactive(false)
        .min_size(egui::Vec2::splat(if theme::touch(ui.ctx()) {
            dialog::TOUCH_SIZE
        } else {
            28.
        }))
        .selected(selected)
}

fn operator(ui: &mut Ui, label: &str, token: &str, picked: &mut Option<String>) {
    if ui
        .add(
            Button::new((
                RichText::new(label).size(14.),
                egui::Atom::grow(),
                RichText::new(token)
                    .color(theme::palette().muted)
                    .size(12.5),
            ))
            .gap(14.)
            .min_size(vec2(ui.available_width(), 30.))
            .frame_when_inactive(false)
            .truncate(),
        )
        .accessible_name(format!("{label} {token}"))
        .clicked()
    {
        *picked = Some(token.to_owned());
        ui.close();
    }
}

fn advanced_items(ui: &mut Ui, picked: &mut Option<String>) {
    let help = |ui: &mut Ui, text: &str| {
        ui.add(
            egui::Label::new(RichText::new(text).size(12.5).color(theme::palette().muted)).wrap(),
        );
    };
    operator(ui, "Match both", "AND", picked);
    operator(ui, "Match either", "OR", picked);
    operator(ui, "Exclude", "NOT", picked);
    operator(ui, "Group terms", "()", picked);
    help(
        ui,
        "Use uppercase operators. Try\n(tea OR coffee) AND NOT decaf",
    );
    ui.separator();
    operator(ui, "Regular expression", "/pattern/", picked);
    operator(ui, "Ignore case", "/pattern/i", picked);
    help(
        ui,
        "Select text to wrap it in a pattern, or type\nregex:^tea or regex:\"green tea\".",
    );
}

fn filters(ui: &mut Ui, w: &Workspace, locations: &mut choices::Locations) -> Option<String> {
    let mut picked = None;
    menu::prepare(ui);
    if theme::touch(ui.ctx()) {
        // A second menu beside the first would cover both the trigger and
        // its siblings. Use the same inline suggestions as typing a prefix.
        ui.set_width((ui.ctx().content_rect().width() - 36.).clamp(172., 292.));
        ui.spacing_mut().interact_size.y = dialog::TOUCH_SIZE;
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 144.).clamp(88., 490.))
            .show(ui, |ui| {
                for (name, token) in [
                    ("In page or database", "in:"),
                    ("Content type", "type:"),
                    ("State", "is:"),
                    ("Edited on", "on:"),
                    ("Edited before", "before:"),
                    ("Edited after", "after:"),
                ] {
                    operator(ui, name, token, &mut picked);
                }
                ui.separator();
                advanced_items(ui, &mut picked);
            });
        return picked;
    }
    menu::submenu(ui, Icon::Folder, "In page or database", |ui| {
        ui.set_width(230.);
        let items = locations.all(w);
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 65.).clamp(80., 310.))
            .show_rows(ui, 30., items.len(), |ui, range| {
                for location in &items[range] {
                    let item = location.choice(w, false);
                    let label = if item.value.starts_with('"') {
                        item.label
                    } else {
                        format!("{} · {}", item.label, item.detail)
                    };
                    if menu::action(ui, item.icon, &label)
                        .on_hover_text(&label)
                        .clicked()
                    {
                        picked = Some(format!("in:{}", item.value));
                        ui.close();
                    }
                }
            });
    });
    menu::submenu(ui, Icon::Shapes, "Content type", |ui| {
        ui.set_width(238.);
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 65.).clamp(80., 354.))
            .show(ui, |ui| {
                for &(label, kind, _) in choices::TYPES {
                    operator(ui, label, &format!("type:{kind}"), &mut picked);
                }
            });
    });
    menu::submenu(ui, Icon::Calendar, "Last edited", |ui| {
        ui.set_width(262.);
        operator(ui, "Today", "on:today", &mut picked);
        operator(ui, "Yesterday", "on:yesterday", &mut picked);
        let today = chrono::Local::now().date_naive();
        let week = today - chrono::TimeDelta::days(7);
        operator(ui, "Last 7 days", &format!("after:{week}"), &mut picked);
        operator(ui, "Before today", "before:today", &mut picked);
        ui.separator();
        ui.add(
            egui::Label::new(
                RichText::new("Use before:, after: or on: with YYYY-MM-DD.")
                    .size(12.5)
                    .color(theme::palette().muted),
            )
            .wrap(),
        );
    });
    menu::submenu(ui, Icon::Glyph("regex"), "Advanced search", |ui| {
        ui.set_width((ui.ctx().content_rect().width() - 36.).clamp(172., 270.));
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 50.).clamp(88., 330.))
            .show(ui, |ui| advanced_items(ui, &mut picked));
    });
    ui.separator();
    ui.set_width(234.);
    for &(label, key, _) in choices::STATES {
        operator(ui, label, &format!("is:{key}"), &mut picked);
    }
    picked
}

fn replace_button(ui: &mut Ui, small: bool, advanced: bool, action: &mut Controls) {
    let response = ui
        .add_enabled(
            !advanced,
            button(
                ui,
                Action::WorkspaceReplace.icon(),
                if small { "" } else { "Replace…" },
                false,
            ),
        )
        .accessible_name("Replace in workspace");
    if !advanced {
        action.replace |= response
            .on_hover_text(shortcuts::hint(
                ui.ctx(),
                Action::WorkspaceReplace,
                "Replace in workspace",
            ))
            .clicked();
        return;
    }

    // Give keyboard users the same explanation without replacing the results
    // or taking focus away from the query.
    const HELP: &str = "Replace works with literal text and filters only. Remove Boolean operators, groups and regular expressions to replace text.";
    let id = response.id.with("literal-only");
    let now = ui.input(|input| input.time);
    if std::mem::take(&mut action.replace) {
        ui.data_mut(|data| data.insert_temp(id, now + 3.));
        ui.ctx().request_repaint_after(Duration::from_secs(3));
    } else if action.changed {
        ui.data_mut(|data| data.remove::<f64>(id));
    }
    if ui.data(|data| data.get_temp::<f64>(id).is_some_and(|end| end > now)) {
        egui::Tooltip::for_widget(&response).show(|ui| {
            ui.add(egui::Label::new(HELP).wrap());
        });
    } else {
        response.on_disabled_hover_text(HELP);
    }
}

impl Search {
    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        preview: bool,
        popup: bool,
    ) -> Controls {
        let mut action = Controls::default();
        let mut save = false;
        let ctx = ui.ctx().clone();
        let touch = theme::touch(&ctx);
        let entry = entry();
        if !popup {
            // After a tap moves focus away, the soft keyboard must be able to
            // stay dismissed while browsing results. start_search gives the
            // field focus initially, and typing on desktop stays uninterrupted.
            if !ui.input(|i| i.has_touch_screen()) {
                ui.memory_mut(|m| {
                    m.request_focus(entry);
                    m.move_focus(egui::FocusDirection::None);
                });
            }
            let bindings = shortcuts::Bindings::from_context(&ctx);
            ui.input_mut(|input| {
                input.events.retain(|event| {
                    let egui::Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        repeat,
                        ..
                    } = event
                    else {
                        return true;
                    };
                    match key {
                        _ if bindings.action(*key, *modifiers)
                            == Some(Action::WorkspaceReplace) =>
                        {
                            action.replace = true
                        }
                        Key::S if modifiers.command && !modifiers.shift && !modifiers.alt => {
                            save = true
                        }
                        Key::Space if modifiers.command => {
                            if !repeat {
                                self.preview = Some(!preview);
                            }
                        }
                        _ => return true,
                    }
                    false
                })
            });
            if self.preview == Some(!preview) {
                ctx.request_repaint();
            }
        }
        Frame::new()
            .inner_margin(if touch {
                egui::Margin::symmetric(10, 6)
            } else {
                egui::Margin::symmetric(20, 12)
            })
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(
                        ui.available_width(),
                        if touch { dialog::TOUCH_SIZE } else { 32. },
                    ),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let gap = if touch { 4. } else { 8. };
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.add(theme::icon(ui, Icon::Search, 19.).tint(theme::palette().muted));
                        let clear = !self.query.is_empty();
                        let cancel = if touch { 60. } else { 38. };
                        let clear_size = if touch {
                            dialog::TOUCH_SIZE
                        } else {
                            dialog::ICON_BUTTON_SIZE
                        };
                        let reserve = cancel + gap + if clear { clear_size + gap } else { 0. };
                        let width = (ui.available_width() - reserve).max(18.);
                        let input = self.completion.field(ui, w, &mut self.query, entry, width);
                        action.changed = input.changed;
                        action.step = input.step;
                        action.enter = input.enter;
                        if clear
                            && dialog::touch_icon_button(ui, Icon::X, "Clear search", true)
                                .clicked()
                        {
                            self.set_query(&ctx, String::new());
                            action.changed = true;
                        }
                        action.close = ui
                            .add(
                                Button::new(
                                    RichText::new(if touch { "Close" } else { "Esc" })
                                        .size(if touch { 14. } else { 12. })
                                        .color(theme::palette().muted),
                                )
                                .min_size(vec2(
                                    cancel,
                                    if touch { dialog::TOUCH_SIZE } else { 23. },
                                ))
                                .corner_radius(5)
                                .stroke(Stroke::new(1., theme::palette().line)),
                            )
                            .accessible_name("Close search")
                            .clicked();
                    },
                );
            });
        rule(ui);
        let ai = crate::app::ai::enabled(&ctx);
        let budget = ui.available_width() - if ai { 90. } else { 0. };
        let small = budget < 474.;
        let tiny = budget < if touch { 360. } else { 315. };
        Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 28.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 3.;
                        let advanced = query::is_advanced(&self.query);
                        let filtered =
                            advanced || query::operators(&self.query).iter().any(|op| op.valid);
                        let (trigger, choice) = menu::trigger(button(
                            ui,
                            Icon::Filter,
                            if tiny { "" } else { "Filters" },
                            filtered,
                        ))
                        .ui(ui, |ui| filters(ui, w, &mut self.completion.locations));
                        trigger
                            .accessible_name("Search filters")
                            .on_hover_text("Filters, Boolean operators and regular expressions");
                        if let Some(token) = choice.and_then(|r| r.inner) {
                            self.completion
                                .insert_filter(&ctx, w, &mut self.query, &token);
                            action.changed = true;
                        }
                        let label = if tiny {
                            String::new()
                        } else if w.library.searches.is_empty() {
                            "Saved".into()
                        } else {
                            format!("Saved  {}", w.library.searches.len())
                        };
                        let anchor = ui
                            .add(button(ui, Icon::Glyph("book-bookmark"), &label, false))
                            .accessible_name("Saved searches")
                            .on_hover_text("Saved searches");
                        if let Some(saved) = egui::Popup::menu(&anchor)
                            .style(menu::style)
                            .gap(3.)
                            .show(|ui| saved::menu(ui, w))
                            .and_then(|result| result.inner)
                        {
                            match saved {
                                saved::Action::Run(query) => {
                                    self.set_query(&ctx, query);
                                    action.changed = true;
                                }
                                saved::Action::Edit(form) => self.form = Some(form),
                            }
                        }
                        let existing = w
                            .library
                            .searches
                            .values()
                            .any(|s| s.query == self.query.trim());
                        let label = if small || existing { "" } else { "Save" };
                        let help = if existing {
                            "Edit saved search"
                        } else {
                            "Save search"
                        };
                        save |= ui
                            .add_enabled(
                                !self.query.trim().is_empty(),
                                button(
                                    ui,
                                    Icon::Glyph(if existing {
                                        "bookmark-check"
                                    } else {
                                        "bookmark-plus"
                                    }),
                                    label,
                                    existing,
                                ),
                            )
                            .accessible_name(help)
                            .on_hover_text(format!("{help}  Ctrl+S"))
                            .clicked();
                        if ai {
                            action.ask = ui
                                .add(
                                    button(
                                        ui,
                                        Icon::Glyph("sparkles"),
                                        if tiny { "" } else { "Ask AI" },
                                        true,
                                    )
                                    .fill(theme::palette().tint),
                                )
                                .accessible_name("Ask AI")
                                .on_hover_text("Ask a question about your workspace")
                                .clicked();
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(button(ui, Icon::PanelRight, "", preview))
                                .accessible_name("Toggle preview")
                                .on_hover_text("Toggle preview  Ctrl+Space")
                                .clicked()
                            {
                                self.preview = Some(!preview);
                                ctx.request_repaint();
                            }
                            replace_button(ui, small, advanced, &mut action);
                        });
                    },
                );
            });
        rule(ui);
        if !action.ask && save && !self.query.trim().is_empty() {
            self.form = Some(saved::Form::new(w, self.query.trim()));
        }
        if self.form.is_some() || action.replace {
            self.completion.reset();
        }
        action
    }
}
