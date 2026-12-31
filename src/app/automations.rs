use super::*;
use crate::automations::{Rule, Trigger};
use chrono::{Local, NaiveDateTime};

pub(super) struct Manager {
    database: Id,
    history: bool,
    editing: Option<Rule>,
    deleting: Option<Id>,
    error: Option<String>,
}

impl Manager {
    pub(super) fn new(database: Id) -> Self {
        Self {
            database,
            history: false,
            editing: None,
            deleting: None,
            error: None,
        }
    }

    fn save(&mut self, w: &mut Workspace, now: NaiveDateTime) -> Result<()> {
        let Some(rule) = self.editing.as_mut() else {
            return Ok(());
        };
        rule.name = rule.name.trim().to_owned();
        rule.validate(w)?;
        let rules = &mut w.library.automations.rules;
        if let Some(saved) = rules.iter_mut().find(|r| r.id == rule.id) {
            if saved.trigger != rule.trigger {
                rule.last.clear();
                rule.since = now;
            } else {
                // A scheduled run may have completed while its editor was open.
                rule.last.clone_from(&saved.last);
            }
            *saved = rule.clone();
        } else {
            rule.since = now;
            rules.push(rule.clone());
        }
        self.editing = None;
        self.error = None;
        Ok(())
    }

    fn list(&mut self, ui: &mut Ui, w: &mut Workspace) {
        let Some(db) = w.collections.get(&self.database) else {
            return;
        };
        let mut remove = None;
        let mut any = false;
        for rule in w
            .library
            .automations
            .rules
            .iter_mut()
            .filter(|r| r.database == db.id)
        {
            any = true;
            ui.push_id(rule.id, |ui| {
                egui::Frame::new()
                    .fill(theme::palette().paper)
                    .corner_radius(8)
                    .inner_margin(9)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (icon, label) = if rule.enabled {
                                ("circle-pause", "Pause automation")
                            } else {
                                ("circle-play", "Enable automation")
                            };
                            if dialog::icon_button(ui, Icon::Glyph(icon), label, true).clicked() {
                                rule.enabled = !rule.enabled;
                                if rule.enabled {
                                    rule.since = Local::now().naive_local();
                                }
                            }
                            let width = (ui.available_width() - 78.).max(20.);
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, 28.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_width(width);
                                    let name = if rule.enabled {
                                        &rule.name
                                    } else {
                                        &format!("{}  ·  Paused", rule.name)
                                    };
                                    if ui
                                        .add(
                                            Button::new(RichText::new(name).font(bold(14.)))
                                                .frame_when_inactive(false)
                                                .truncate(),
                                        )
                                        .clicked()
                                    {
                                        self.editing = Some(rule.clone());
                                    }
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if dialog::icon_button(ui, Icon::Trash2, "Delete automation", true)
                                    .clicked()
                                {
                                    self.deleting = Some(rule.id);
                                }
                                if dialog::icon_button(ui, Icon::Pencil, "Edit automation", true)
                                    .clicked()
                                {
                                    self.editing = Some(rule.clone());
                                }
                            });
                        });
                        let field = |id| {
                            db.property(id)
                                .map_or("Missing property", |p| p.name.as_str())
                        };
                        let trigger = match rule.trigger {
                            Trigger::Created => "Record created".to_owned(),
                            Trigger::Changed(id) => format!("{} changes", field(id)),
                            Trigger::Date(id) => format!("When {} is due", field(id)),
                            Trigger::Scheduled(s) => s.label(),
                        };
                        let count = rule.actions.len();
                        ui.label(
                            RichText::new(format!(
                                "{trigger}   ·   {count} action{}",
                                if count == 1 { "" } else { "s" }
                            ))
                            .size(13.)
                            .color(theme::palette().muted),
                        );
                        if self.deleting == Some(rule.id) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Delete this rule?");
                                if ui.button("Cancel").clicked() {
                                    self.deleting = None;
                                }
                                if dialog::danger(ui, "Delete").clicked() {
                                    remove = Some(rule.id);
                                    self.deleting = None;
                                }
                            });
                        }
                    });
            });
        }
        if let Some(id) = remove {
            w.library.automations.rules.retain(|r| r.id != id);
        }
        if !any {
            ui.label(
                RichText::new("Run actions when a record changes or a date arrives.")
                    .color(theme::palette().muted),
            );
        }
        if dialog::row(ui, Icon::Plus, "New automation", false).clicked() {
            self.editing = Some(Rule::new(db.id, Local::now().naive_local()));
            self.deleting = None;
        }
    }

    fn log(&self, ui: &mut Ui, w: &Workspace) {
        let mut any = false;
        for run in w
            .library
            .automations
            .history
            .iter()
            .rev()
            .filter(|r| r.database == self.database)
        {
            any = true;
            let title = run
                .record
                .and_then(|id| w.pages.get(&id))
                .map_or("", |p| p.display_title());
            ui.horizontal_wrapped(|ui| {
                let (icon, tint) = if run.success {
                    (Icon::Check, theme::palette().accent)
                } else {
                    (Icon::X, theme::palette().danger)
                };
                ui.add(theme::icon(ui, icon, 16.).tint(tint));
                ui.strong(&run.name);
                if !title.is_empty() {
                    ui.label(title);
                }
                ui.weak(run.at.format("%Y-%m-%d %H:%M").to_string());
            });
            ui.label(RichText::new(&run.message).size(13.).color(if run.success {
                theme::palette().muted
            } else {
                theme::palette().danger
            }));
            ui.separator();
        }
        if !any {
            ui.weak("No runs yet.");
        }
    }

    fn show(&mut self, ctx: &egui::Context, w: &mut Workspace) -> bool {
        if !w.collections.contains_key(&self.database) {
            return false;
        }
        let mut open = true;
        let modal = egui::Modal::new(egui::Id::unique("automation-manager"))
            .frame(dialog::frame())
            .show(ctx, |ui| {
                ui.set_width(dialog::available(ctx).x.clamp(254., 606.));
                dialog::form_style(ui);
                dialog::heading(
                    ui,
                    "Automations",
                    theme::icon(ui, Icon::Glyph("zap"), 18.).tint(theme::palette().accent),
                    &mut open,
                );
                ui.horizontal(|ui| {
                    if self.editing.is_none() {
                        ui.selectable_value(&mut self.history, false, "Rules");
                        ui.selectable_value(&mut self.history, true, "History");
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(w.item_name(self.database)).color(theme::palette().muted),
                        )
                        .truncate(),
                    );
                });
                ui.separator();
                let editing = self.editing.is_some();
                egui::ScrollArea::vertical()
                    .id_salt((editing, self.history, self.editing.as_ref().map(|r| r.id)))
                    .max_height((ctx.content_rect().height() - 245.).clamp(90., 550.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if let Some(rule) = &mut self.editing {
                            ui.push_id(rule.id, |ui| {
                                crate::database_ui::automation_editor::edit(ui, w, rule)
                            });
                        } else if self.history {
                            self.log(ui, w);
                        } else {
                            self.list(ui, w);
                        }
                    });
                if let Some(error) = &self.error {
                    ui.colored_label(theme::palette().danger, error);
                }
                if editing {
                    ui.separator();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if dialog::primary(ui, "Save rule").clicked()
                            && let Err(e) = self.save(w, Local::now().naive_local())
                        {
                            self.error = Some(format!("{e:#}"));
                        }
                        if ui.button("Cancel").clicked() {
                            self.editing = None;
                            self.error = None;
                        }
                    });
                }
            });
        open && !modal.should_close()
    }
}

impl Notebook {
    pub(super) fn automation_dialog(&mut self, ctx: &egui::Context) {
        if let Some(mut state) = self.automation_manager.take()
            && state.show(ctx, &mut self.workspace)
        {
            self.automation_manager = Some(state);
        }
    }

    pub(super) fn automation_tick(&mut self) -> bool {
        let minute = Local::now().timestamp().div_euclid(60);
        if self.automation_minute == Some(minute) {
            return false;
        }
        self.automation_minute = Some(minute);
        self.workspace
            .library
            .automations
            .rules
            .iter()
            .any(|r| r.enabled && matches!(r.trigger, Trigger::Date(_) | Trigger::Scheduled(_)))
    }

    pub(super) fn trigger_rules(&mut self, before: &Workspace, tick: bool, now: NaiveDateTime) {
        if self.workspace.library.automations.rules.is_empty()
            || (!tick && self.workspace == *before)
        {
            return;
        }
        let count = self.workspace.run_automations(Some(before), now, tick);
        if count > 0
            && let Some(failed) = self
                .workspace
                .library
                .automations
                .history
                .iter()
                .rev()
                .take(count)
                .find(|run| !run.success)
        {
            self.status = Some(Notice::error(
                format!("Automation failed · {}", failed.name),
                failed.message.clone(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::Action;
    use crate::database::{Frequency, Schedule};
    use chrono::TimeDelta;
    #[test]
    fn timer_undo_and_restart_do_not_duplicate_a_generation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rules.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let db = Collection::new("Reviews");
        let database = db.id;
        app.workspace.collections.insert(database, db);
        let mut manager = Manager::new(database);
        let now = Local::now().naive_local();
        let mut rule = Rule::new(database, now);
        let mut schedule = Schedule::at(now);
        schedule.repeat = Frequency::Daily;
        rule.trigger = Trigger::Scheduled(schedule);
        rule.name = "Review".into();
        rule.actions.push(Action::Create {
            database,
            title: "Daily review".into(),
        });
        manager.editing = Some(rule);
        manager.save(&mut app.workspace, now - TimeDelta::days(1))?;
        let snapshot = app.snapshot();
        app.trigger_rules(&snapshot.workspace, true, now);
        assert_eq!(app.workspace.collections[&database].records.len(), 1);
        app.record_edit(snapshot, false);
        app.history(false);
        assert!(app.workspace.collections[&database].records.is_empty());
        assert!(app.flush());
        drop(app);
        let mut app = Notebook::open(&path, None, false)?;
        assert_eq!(app.workspace.run_automations(None, now, true), 0);
        assert_eq!(app.workspace.library.automations.history.len(), 1);
        assert_eq!(
            app.workspace
                .run_automations(None, now + TimeDelta::days(1), true),
            1
        );
        Ok(())
    }
}
