use super::Event;
use crate::{
    database::{Property, PropertyKind},
    menu,
    model::{Id, Workspace},
    theme::{self, Icon},
};
use eframe::egui::{self, Button, RichText, Ui, vec2};

pub(super) use parchment_core::widgets::actions::State;
use parchment_core::widgets::actions::{FailedStep, Input, MAX_STEPS, Step, Target, database_of};

pub(crate) fn action_failure(editor: egui::Id, error: &anyhow::Error) -> crate::notice::Notice {
    use crate::notice::Notice;
    if let Some(step) = error.downcast_ref::<FailedStep>() {
        let message = error
            .chain()
            .skip(1)
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" · ");
        Notice::step(editor, step.index, step.to_string(), message)
    } else {
        Notice::error("Action failed", format!("{error:#}"))
    }
}

pub(super) trait ActionUi {
    fn show(&mut self, ui: &mut Ui, workspace: &Workspace, owner: Id) -> Option<Event>;
}

impl ActionUi for State {
    fn show(&mut self, ui: &mut Ui, workspace: &Workspace, owner: Id) -> Option<Event> {
        let id = ui.make_persistent_id("configure-action");
        let review = ui.data_mut(|d| d.remove_temp::<usize>(id.with("review")));
        let mut editing = review.is_some()
            || self.steps.is_empty()
            || ui.data(|d| d.get_temp(id).unwrap_or(false));
        let mut run = false;
        ui.horizontal(|ui| {
            let name = if self.label.trim().is_empty() {
                "Run actions"
            } else {
                self.label.trim()
            };
            let count = self.steps.len();
            let count_width = if count > 0 && ui.available_width() >= 275. {
                74.
            } else {
                0.
            };
            let available = (ui.available_width() - 34. - count_width).max(28.);
            ui.allocate_ui_with_layout(
                vec2(available, 30.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(available);
                    let button = Button::new((
                        theme::icon(ui, Icon::Glyph("play"), 14.).tint(theme::palette().on_primary),
                        RichText::new(name)
                            .size(14.)
                            .color(theme::palette().on_primary),
                    ))
                    .fill(theme::palette().primary)
                    .gap(7.)
                    .corner_radius(6)
                    .min_size(vec2(0., 30.))
                    .truncate();
                    run = ui
                        .add_enabled(count > 0, button)
                        .on_disabled_hover_text("Add a step first")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked();
                },
            );
            if count_width > 0. {
                let text = if count == 1 {
                    "1 step".to_owned()
                } else {
                    format!("{count} steps")
                };
                ui.allocate_ui_with_layout(
                    vec2(count_width - 6., 28.),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.set_width(count_width - 6.);
                        ui.label(RichText::new(text).color(theme::palette().muted).size(12.5));
                    },
                );
            }
            let (icon, name) = if editing {
                (Icon::Check, "Done")
            } else {
                (Icon::SlidersHorizontal, "Edit button")
            };
            if super::tool(ui, icon, name, editing, count > 0).clicked() {
                editing = !editing;
            }
        });
        if editing {
            field(ui, "Label", |ui| text(ui, &mut self.label, "Button label"));
            let mut previous = None;
            let mut change = None;
            let count = self.steps.len();
            if count == 0 {
                ui.label(
                    RichText::new(
                        "Add a step to create a record, set a property or use a template.",
                    )
                    .size(13.)
                    .color(theme::palette().muted),
                );
            }
            for (i, step) in self.steps.iter_mut().enumerate() {
                let section = ui.push_id(i, |ui| {
                    let width = ui.available_width();
                    egui::Frame::new()
                        .fill(theme::palette().paper)
                        .inner_margin(8)
                        .corner_radius(7)
                        .show(ui, |ui| {
                            ui.set_width((width - 16.).max(1.));
                            ui.spacing_mut().item_spacing.y = 5.;
                            let compact = ui.available_width() < 245.;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.;
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(24., 24.), egui::Sense::hover());
                                ui.painter().circle_filled(
                                    rect.center(),
                                    10.,
                                    theme::palette().tint,
                                );
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    (i + 1).to_string(),
                                    theme::bold(12.),
                                    theme::palette().accent,
                                );
                                let width = (ui.available_width() - if compact { 0. } else { 93. })
                                    .max(30.);
                                ui.allocate_ui_with_layout(
                                    vec2(width, 28.),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(width);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(step.name()).font(theme::bold(13.5)),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(step.name());
                                    },
                                );
                                if super::tool(ui, Icon::ArrowUp, "Move up", false, i > 0).clicked()
                                {
                                    change = Some((i, i - 1));
                                }
                                if super::tool(
                                    ui,
                                    Icon::ArrowDown,
                                    "Move down",
                                    false,
                                    i + 1 < count,
                                )
                                .clicked()
                                {
                                    change = Some((i, i + 1));
                                }
                                if super::tool(ui, Icon::X, "Remove step", false, true).clicked() {
                                    change = Some((i, i));
                                }
                            });
                            step.configure(ui, workspace, owner, &mut previous);
                        });
                });
                if review == Some(i) {
                    section.response.scroll_to_me(Some(egui::Align::Center));
                }
            }
            if let Some((a, b)) = change {
                if a == b {
                    self.steps.remove(a);
                } else {
                    self.steps.swap(a, b);
                }
            }
            ui.horizontal_wrapped(|ui| {
                if self.steps.len() < MAX_STEPS {
                    menu::trigger(
                        Button::new((
                            theme::icon(ui, Icon::Plus, 14.0).tint(theme::palette().accent),
                            RichText::new("Add step")
                                .size(14.)
                                .color(theme::palette().accent),
                        ))
                        .min_size(vec2(0., 28.))
                        .frame_when_inactive(false),
                    )
                    .ui(ui, |ui| {
                        for (icon, step) in [
                            (
                                Icon::Table,
                                Step::Create {
                                    database: None,
                                    title: String::new(),
                                },
                            ),
                            (
                                Icon::Template,
                                Step::Template {
                                    id: None,
                                    insert: false,
                                },
                            ),
                            (
                                Icon::FilePlus,
                                Step::Template {
                                    id: None,
                                    insert: true,
                                },
                            ),
                            (
                                Icon::Pencil,
                                Step::Set {
                                    target: if previous.is_some() {
                                        Target::Latest
                                    } else {
                                        Target::Current
                                    },
                                    property: None,
                                    value: Input::Clear,
                                },
                            ),
                        ] {
                            if menu::action(ui, icon, step.name()).clicked() {
                                self.steps.push(step);
                                ui.close();
                            }
                        }
                    });
                }
                if self.steps.iter().any(|s| {
                    matches!(
                        s,
                        Step::Create { .. } | Step::Template { insert: false, .. }
                    )
                }) {
                    ui.checkbox(&mut self.open_created, "Open last created item");
                }
            });
        }
        ui.data_mut(|d| d.insert_temp(id, editing));
        run.then(|| Event::Run(self.clone(), id))
    }
}

trait StepUi {
    fn configure(&mut self, ui: &mut Ui, w: &Workspace, owner: Id, previous: &mut Option<Id>);
}

impl StepUi for Step {
    fn configure(&mut self, ui: &mut Ui, w: &Workspace, owner: Id, previous: &mut Option<Id>) {
        match self {
            Self::Create { database, title } => {
                let options = w
                    .collections
                    .values()
                    .filter(|db| !w.is_hidden(db.id))
                    .map(|db| (db.id, w.item_name(db.id).to_owned()))
                    .collect();
                field(ui, "Database", |ui| {
                    pick(ui, "Choose a database", database, options)
                });
                field(ui, "Record title", |ui| text(ui, title, "Record title"));
                *previous = *database;
            }
            Self::Template { id, insert } => {
                let options = w
                    .library
                    .templates
                    .iter()
                    .filter(|(_, t)| !*insert || (!t.database() && t.record_collection().is_none()))
                    .map(|(&id, t)| (id, t.name.clone()))
                    .collect();
                field(ui, "Template", |ui| {
                    pick(
                        ui,
                        if *insert {
                            "Choose a page template"
                        } else {
                            "Choose a template"
                        },
                        id,
                        options,
                    )
                });
                if !*insert
                    && let Some(db) = id
                        .and_then(|id| w.library.templates.get(&id))
                        .and_then(|t| t.record_collection())
                {
                    *previous = Some(db);
                }
            }
            Self::Set {
                target,
                property,
                value,
            } => {
                let current = database_of(w, owner).map(|db| db.id);
                let mut targets = vec![
                    (Target::Current, "This record".into()),
                    (Target::Latest, "Last created record".into()),
                ];
                for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
                    for &id in db.records.keys().filter(|&&id| !w.is_hidden(id)) {
                        targets.push((
                            Target::Record(id),
                            format!("{} · {}", w.item_name(db.id), w.item_name(id)),
                        ));
                    }
                }
                targets[2..].sort_by_cached_key(|(_, t)| t.to_lowercase());
                let mut selected = Some(*target);
                if field(ui, "Target", |ui| {
                    pick(ui, "Target record", &mut selected, targets)
                }) && let Some(next) = selected
                {
                    *target = next;
                    *property = None;
                }
                let db = match target {
                    Target::Current => current,
                    Target::Latest => *previous,
                    Target::Record(id) => database_of(w, *id).map(|db| db.id),
                };
                let Some(db) = db.and_then(|id| w.collections.get(&id)) else {
                    ui.weak("Choose an existing record or create one in an earlier step.");
                    return;
                };
                let properties = db
                    .properties
                    .iter()
                    .filter(|p| {
                        !p.archived && !p.kind.is_read_only() && p.kind != PropertyKind::Files
                    })
                    .map(|p| (p.id, p.name.clone()))
                    .collect();
                let changed = field(ui, "Property", |ui| {
                    pick(ui, "Choose a property", property, properties)
                });
                if let Some(p) = property.and_then(|id| db.property(id)) {
                    if changed {
                        *value = Input::initial(p.kind);
                    }
                    field(ui, "Value", |ui| value.show(ui, w, p));
                }
            }
        }
    }
}

fn field<R>(ui: &mut Ui, label: &str, render: impl FnOnce(&mut Ui) -> R) -> R {
    let title = RichText::new(label).size(13.).color(theme::palette().muted);
    if ui.available_width() < 272. {
        ui.label(title);
        return render(ui);
    }
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            vec2(82., 28.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(82.);
                ui.label(title);
            },
        );
        let width = ui.available_width();
        ui.vertical(|ui| {
            ui.set_width(width);
            render(ui)
        })
        .inner
    })
    .inner
}

fn text(ui: &mut Ui, value: &mut String, hint: &'static str) {
    let field = ui
        .add(theme::search_field(value, hint))
        .accessible_name(hint);
    crate::editor::block_field(&field);
}

fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    hint: &'static str,
    selected: &mut Option<T>,
    options: Vec<(T, String)>,
) -> bool {
    let old = *selected;
    let label = options
        .iter()
        .find(|(value, _)| Some(*value) == old)
        .map_or(hint, |(_, label)| label.as_str());
    menu::combo(hint)
        .selected_text(label)
        .width(ui.available_width())
        .truncate()
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            if options.is_empty() {
                ui.weak("No choices available");
            }
            for (id, label) in &options {
                if menu::choose(ui, selected, Some(*id), label).clicked() {
                    ui.close();
                }
            }
        });
    old != *selected
}

trait InputUi {
    fn show(&mut self, ui: &mut Ui, w: &Workspace, prop: &Property);
}

impl InputUi for Input {
    fn show(&mut self, ui: &mut Ui, w: &Workspace, prop: &Property) {
        let mut clear = matches!(self, Self::Clear);
        if ui.checkbox(&mut clear, "Clear value").changed() {
            *self = if clear {
                Self::Clear
            } else {
                Self::initial(prop.kind)
            };
        }
        if clear {
            return;
        }
        if prop.kind == PropertyKind::Date {
            let mut today = matches!(self, Self::Today);
            if ui.checkbox(&mut today, "Today").changed() {
                *self = if today {
                    Self::Today
                } else {
                    Self::Text(String::new())
                };
            }
        }
        match self {
            Self::Check(b) => {
                ui.checkbox(b, "Checked");
            }
            Self::Choice(id) => {
                pick(
                    ui,
                    "Choose an option",
                    id,
                    prop.options
                        .iter()
                        .map(|o| (o.id, o.name.clone()))
                        .collect(),
                );
            }
            Self::Many(ids) => {
                let names: Vec<_> =
                    if let Some(db) = prop.relation_target.and_then(|id| w.collections.get(&id)) {
                        db.records
                            .keys()
                            .copied()
                            .filter(|&id| !w.is_hidden(id))
                            .map(|id| (id, w.item_name(id).to_owned()))
                            .collect()
                    } else {
                        prop.options
                            .iter()
                            .map(|o| (o.id, o.name.clone()))
                            .collect()
                    };
                let title = if ids.is_empty() {
                    "Select values".into()
                } else {
                    format!("{} selected", ids.len())
                };
                menu::combo("multiple-values")
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .selected_text(title)
                    .width(ui.available_width())
                    .truncate()
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        for (id, label) in names {
                            let selected = ids.contains(&id);
                            if menu::choice(ui, selected, &label).clicked() {
                                if selected {
                                    ids.retain(|v| *v != id);
                                } else {
                                    ids.push(id);
                                }
                            }
                        }
                    });
            }
            Self::Text(s) => text(
                ui,
                s,
                match prop.kind {
                    PropertyKind::Date => "YYYY-MM-DD",
                    PropertyKind::Url => "https://…",
                    PropertyKind::Number => "Number",
                    _ => "Value",
                },
            ),
            Self::Today | Self::Clear => {}
        }
    }
}
