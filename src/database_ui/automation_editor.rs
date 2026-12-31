//! Edits the modal's draft only. Property choices mirror the live database,
//! and steps that lost their targets can be repaired without removing them.
use super::*;
use crate::{
    automations::{Action, Rule, Trigger},
    database::{Frequency, Schedule},
    dialog,
};
use chrono::{Local, Timelike};

pub(crate) fn edit(ui: &mut Ui, w: &Workspace, rule: &mut Rule) {
    let Some(db) = w.collections.get(&rule.database) else {
        ui.weak("This database is unavailable.");
        return;
    };
    let properties: Vec<_> = db
        .properties
        .iter()
        .filter(|p| !p.archived && !p.kind.is_read_only())
        .cloned()
        .collect();
    ui.push_id(rule.id, |ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 30.),
            egui::Layout::right_to_left(Align::Center),
            |ui| {
                ui.checkbox(&mut rule.enabled, "Enabled");
                let name = ui
                    .add(theme::search_field(&mut rule.name, "Automation name"))
                    .accessible_name("Automation name");
                remember_local_undo(ui, &name);
            },
        );
        section(ui, Icon::Glyph("zap"), "When");
        trigger(ui, &mut rule.trigger, &properties);
        section(ui, Icon::Filter, "Only if");
        if !rule.conditions.is_empty() {
            hint(ui, "All conditions must match.");
        }
        settings::and_conditions(ui, &mut rule.conditions, &properties);
        let once = matches!(rule.trigger, Trigger::Scheduled(_)) && rule.conditions.is_empty();
        if matches!(rule.trigger, Trigger::Scheduled(_)) {
            hint(
                ui,
                if once {
                    "Runs once per scheduled time. Add a condition to run for each matching record."
                } else {
                    "Runs for each matching record at every scheduled time."
                },
            );
        }
        section(ui, Icon::Glyph("list-checks"), "Then");
        steps(ui, w, rule, &properties, once);
    });
}

fn section(ui: &mut Ui, icon: Icon, title: &str) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.add(theme::icon(ui, icon, 15.).tint(theme::palette().accent));
        dialog::section(ui, title);
    });
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(13.).color(theme::palette().muted)).wrap());
}

fn field(ui: &mut Ui, label: &str, show: impl FnOnce(&mut Ui)) {
    let text = RichText::new(label).color(theme::palette().muted).size(13.);
    if ui.available_width() < 285. {
        ui.label(text);
        show(ui);
    } else {
        ui.horizontal(|ui| {
            ui.add_sized([84., 30.], Label::new(text).halign(Align::Min));
            let width = ui.available_width();
            ui.vertical(|ui| {
                ui.set_width(width);
                show(ui);
            });
        });
    }
}

fn pick(
    ui: &mut Ui,
    label: &str,
    id: &mut Id,
    choices: impl IntoIterator<Item = (Id, String, Icon)>,
) -> bool {
    let choices: Vec<_> = choices.into_iter().collect();
    let before = *id;
    let current = choices.iter().find(|(key, _, _)| *key == before);
    let (title, glyph) = current.map_or(("Choose…", Icon::CircleSlash), |(_, name, icon)| {
        (name.as_str(), *icon)
    });
    menu::combo(label)
        .width(ui.available_width())
        .truncate()
        .selected_text((
            theme::icon(ui, glyph, 15.).tint(theme::palette().muted),
            title,
        ))
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            if choices.is_empty() {
                ui.weak("No choices available");
            }
            for (key, title, glyph) in &choices {
                if menu::option(
                    ui,
                    *key == before,
                    (
                        theme::icon(ui, *glyph, 15.).tint(theme::palette().muted),
                        title.as_str(),
                    ),
                    title,
                )
                .clicked()
                {
                    *id = *key;
                    ui.close();
                }
            }
        })
        .response
        .accessible_name(label)
        .on_hover_text(title);
    *id != before
}

fn property_option(p: &Property) -> (Id, String, Icon) {
    (p.id, p.name.clone(), property_icon(p))
}

fn trigger(ui: &mut Ui, trigger: &mut Trigger, properties: &[Property]) {
    let current = match trigger {
        Trigger::Created => "Record created",
        Trigger::Changed(_) => "Property changed",
        Trigger::Date(_) => "Date reached",
        Trigger::Scheduled(_) => "On a schedule",
    };
    field(ui, "Trigger", |ui| {
        menu::combo("trigger")
            .width(ui.available_width())
            .truncate()
            .selected_text(current)
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                let date = properties.iter().find(|p| p.kind == PropertyKind::Date);
                for (name, icon, enabled) in [
                    ("Record created", Icon::FilePlus, true),
                    ("Property changed", Icon::Pencil, !properties.is_empty()),
                    ("Date reached", Icon::Calendar, date.is_some()),
                    ("On a schedule", Icon::Glyph("clock"), true),
                ] {
                    let choice = ui
                        .add_enabled_ui(enabled, |ui| {
                            menu::option(
                                ui,
                                current == name,
                                (
                                    theme::icon(ui, icon, 15.).tint(theme::palette().muted),
                                    name,
                                ),
                                name,
                            )
                        })
                        .inner
                        .on_disabled_hover_text(if date.is_none() && name == "Date reached" {
                            "Add a Date property first"
                        } else {
                            "Add an editable property first"
                        });
                    if choice.clicked() && current != name {
                        *trigger = match name {
                            "Record created" => Trigger::Created,
                            "Property changed" => Trigger::Changed(properties[0].id),
                            "Date reached" => Trigger::Date(date.unwrap().id),
                            _ => {
                                let next = Local::now().naive_local() + chrono::Duration::hours(1);
                                let mut schedule = Schedule::at(
                                    next.date().and_hms_opt(next.hour(), 0, 0).unwrap(),
                                );
                                schedule.repeat = Frequency::Daily;
                                Trigger::Scheduled(schedule)
                            }
                        };
                        ui.close();
                    }
                }
            })
            .response
            .accessible_name("Automation trigger");
    });
    match trigger {
        Trigger::Created => {}
        Trigger::Date(id) => field(ui, "Date", |ui| {
            pick(
                ui,
                "Date property",
                id,
                properties
                    .iter()
                    .filter(|p| p.kind == PropertyKind::Date)
                    .map(property_option),
            );
        }),
        Trigger::Changed(id) => field(ui, "Property", |ui| {
            pick(
                ui,
                "Watched property",
                id,
                properties.iter().map(property_option),
            );
        }),
        Trigger::Scheduled(schedule) => field(ui, "Local time", |ui| {
            dates::automation_schedule(ui, schedule)
        }),
    }
}

fn templates(w: &Workspace) -> Vec<(Id, String, Icon)> {
    let mut templates: Vec<_> = w
        .library
        .templates
        .iter()
        .filter_map(|(&id, t)| {
            let db = t.record_collection()?;
            (!w.is_hidden(db)).then(|| {
                (
                    id,
                    format!("{}  ·  {}", t.name, w.item_name(db)),
                    Icon::Template,
                )
            })
        })
        .collect();
    templates.sort_by_cached_key(|(_, title, _)| title.to_lowercase());
    templates
}

fn steps(ui: &mut Ui, w: &Workspace, rule: &mut Rule, properties: &[Property], once: bool) {
    let mut change = None;
    let len = rule.actions.len();
    let mut placeholders = false;
    for (i, action) in rule.actions.iter_mut().enumerate() {
        ui.push_id(("step", i), |ui| {
            let width = ui.available_width();
            Frame::new()
                .fill(theme::palette().inspector)
                .corner_radius(8)
                .inner_margin(9)
                .show(ui, |ui| {
                    ui.set_width((width - 18.).max(1.));
                    let name = match action {
                        Action::Set { .. } => "Set property",
                        Action::Create { .. } => "Create record",
                        Action::Template(_) => "Create from template",
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.;
                        let title_width =
                            (ui.available_width() - 3. * (dialog::ICON_BUTTON_SIZE + 2.)).max(1.);
                        ui.add_sized(
                            [title_width, 28.],
                            Label::new(
                                RichText::new(format!("{}   {name}", i + 1)).font(bold(13.5)),
                            )
                            .halign(Align::Min)
                            .truncate(),
                        )
                        .on_hover_text(name);
                        if dialog::icon_button(ui, Icon::ArrowUp, "Move action up", i > 0).clicked()
                        {
                            change = Some((i, Some(i - 1)));
                        }
                        if dialog::icon_button(ui, Icon::ArrowDown, "Move action down", i + 1 < len)
                            .clicked()
                        {
                            change = Some((i, Some(i + 1)));
                        }
                        if dialog::icon_button(ui, Icon::X, "Remove action", true).clicked() {
                            change = Some((i, None));
                        }
                    });
                    match action {
                        Action::Create { database, title } => {
                            placeholders = true;
                            field(ui, "Database", |ui| {
                                pick(
                                    ui,
                                    "Destination database",
                                    database,
                                    w.collections
                                        .keys()
                                        .filter(|&&id| !w.is_hidden(id))
                                        .map(|&id| (id, w.item_name(id).to_owned(), Icon::Table)),
                                );
                            });
                            field(ui, "Title", |ui| {
                                let response = ui
                                    .add(theme::search_field(title, "New record title"))
                                    .accessible_name("New record title");
                                remember_local_undo(ui, &response);
                            });
                        }
                        Action::Template(id) => field(ui, "Template", |ui| {
                            pick(ui, "Record template", id, templates(w));
                        }),
                        Action::Set { property, value } => {
                            if once {
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            "Add a condition to choose which records to update.",
                                        )
                                        .size(13.)
                                        .color(theme::palette().danger),
                                    )
                                    .wrap(),
                                );
                            }
                            field(ui, "Property", |ui| {
                                if pick(
                                    ui,
                                    "Property to update",
                                    property,
                                    properties
                                        .iter()
                                        .filter(|p| p.kind != PropertyKind::Files)
                                        .map(property_option),
                                ) {
                                    *value = None;
                                }
                            });
                            if let Some(p) = properties
                                .iter()
                                .find(|p| p.id == *property && p.kind != PropertyKind::Files)
                            {
                                placeholders |= p.kind == PropertyKind::Text;
                                ui.push_id(p.id, |ui| {
                                    field(ui, "Value", |ui| operand(ui, w, rule.database, p, value))
                                });
                                if value.is_none() {
                                    hint(ui, "An empty value clears this property.");
                                }
                            }
                        }
                    }
                });
        });
    }
    if let Some((i, target)) = change {
        if let Some(j) = target {
            rule.actions.swap(i, j);
        } else {
            rule.actions.remove(i);
        }
    }
    let button = Button::new((
        theme::icon(ui, Icon::Plus, 16.).tint(theme::palette().accent),
        RichText::new("Add action").color(theme::palette().accent),
    ))
    .gap(7.)
    .frame_when_inactive(false);
    menu::trigger(button).ui(ui, |ui| {
        ui.set_width(216.);
        let property = properties.iter().find(|p| p.kind != PropertyKind::Files);
        if menu::enabled_action(
            ui,
            !once && property.is_some(),
            Icon::Pencil,
            "Set property",
        )
        .on_disabled_hover_text(if once {
            "Add a condition to target records"
        } else {
            "Add an editable property first"
        })
        .clicked()
            && let Some(p) = property
        {
            rule.actions.push(Action::Set {
                property: p.id,
                value: None,
            });
            ui.close();
        }
        if menu::action(ui, Icon::FilePlus, "Create record").clicked() {
            rule.actions.push(Action::Create {
                database: rule.database,
                title: String::new(),
            });
            ui.close();
        }
        let templates = templates(w);
        if menu::enabled_action(
            ui,
            !templates.is_empty(),
            Icon::Template,
            "Create from template",
        )
        .on_disabled_hover_text("Save a record as a template first")
        .clicked()
            && let Some((id, _, _)) = templates.first()
        {
            rule.actions.push(Action::Template(*id));
            ui.close();
        }
    });
    if placeholders {
        hint(
            ui,
            "Use {{date}} for the local date and {{title}} for the triggering record’s title. Without a record, the title is blank.",
        );
    }
}

fn operand(ui: &mut Ui, w: &Workspace, db: Id, p: &Property, value: &mut Option<Value>) {
    let width = ui.available_width();
    let change = match p.kind {
        PropertyKind::Date => dates::cell(ui, value.as_ref(), width, &p.name),
        PropertyKind::Select => select_cell(ui, p, value.as_ref(), width, &CellLayout::Form),
        PropertyKind::MultiSelect => multi_select_cell(ui, p, value.as_ref(), width),
        PropertyKind::Relation => relations::cell(
            ui,
            p,
            value.as_ref(),
            width,
            Id::nil(),
            &w.pages,
            &RelationTargets::from_workspace(w, db),
        ),
        PropertyKind::Checkbox => {
            let mut current = match value {
                Some(Value::Checkbox(b)) => Some(*b),
                _ => None,
            };
            let old = current;
            let compact = width < 270.;
            dialog::segmented(
                ui,
                &mut current,
                &[
                    (Some(true), if compact { "Yes" } else { "Checked" }, None),
                    (Some(false), if compact { "No" } else { "Unchecked" }, None),
                    (None, "Clear", None),
                ],
            );
            (old != current).then(|| current.map(Value::Checkbox))
        }
        kind => literal(ui, kind, value.as_ref(), &p.name),
    };
    if let Some(next) = change {
        *value = next;
    }
}

// A missing action value clears a property. Keep invalid user input in the
// draft so rule validation rejects it instead of saving a clear operation.
fn literal(
    ui: &mut Ui,
    kind: PropertyKind,
    value: Option<&Value>,
    label: &str,
) -> Option<Option<Value>> {
    let hint = match kind {
        PropertyKind::Number => "Enter a number",
        PropertyKind::Url => "https://…",
        _ => "Enter text",
    };
    let id = ui.make_persistent_id("action-value");
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .filter(|s| parse_literal(kind, s).as_ref() == value)
        .unwrap_or_else(|| value.map_or_else(String::new, |v| v.display(&[])));
    let field = ui
        .add(theme::search_field(&mut text, hint).id(id))
        .accessible_name(label);
    remember_local_undo(ui, &field);
    let parsed = parse_literal(kind, &text);
    if kind != PropertyKind::Text && matches!(parsed, Some(Value::Text(_))) {
        ui.colored_label(
            theme::palette().danger,
            if kind == PropertyKind::Number {
                "Enter a finite number."
            } else {
                "Enter an HTTP or HTTPS URL."
            },
        );
    }
    ui.data_mut(|d| {
        if field.has_focus() {
            d.insert_temp(id, text);
        } else {
            d.remove::<String>(id);
        }
    });
    field.changed().then_some(parsed)
}

fn parse_literal(kind: PropertyKind, text: &str) -> Option<Value> {
    (!text.is_empty())
        .then(|| Value::parse(kind, text).unwrap_or_else(|| Value::Text(text.to_owned())))
}

#[test]
fn invalid_literals_are_never_implicit_clear_actions() {
    for kind in [PropertyKind::Number, PropertyKind::Url] {
        assert_eq!(parse_literal(kind, ""), None);
        let invalid = parse_literal(kind, "-").unwrap();
        let mut db = Collection::new("Tasks");
        let property = db.add_property("Amount", kind);
        assert!(!crate::database::valid_property_value(
            db.property(property).unwrap(),
            &invalid
        ));
    }
}

#[test]
fn rule_editor_fits_compact_and_wide_dialogs_without_changing_saved_values() {
    let mut w = Workspace::default();
    let mut db = Collection::new("Project tasks with a long descriptive database name");
    let due = db.add_property("The date to check with the entire team", PropertyKind::Date);
    let done = db.add_property("Done", PropertyKind::Checkbox);
    let now = Local::now().naive_local();
    let mut rule = Rule::new(db.id, now);
    rule.conditions.push(Filter {
        field: Field::Property(due),
        op: Operator::IsSet,
        value: None,
    });
    rule.actions.push(Action::Set {
        property: done,
        value: Some(Value::Checkbox(true)),
    });
    rule.actions.push(Action::Create {
        database: db.id,
        title: "Follow up {{title}}".into(),
    });
    w.collections.insert(db.id, db);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    for trigger in [
        Trigger::Created,
        Trigger::Date(due),
        Trigger::Changed(done),
        Trigger::Scheduled(Schedule::at(now)),
    ] {
        rule.trigger = trigger;
        let original = rule.clone();
        for width in [238., 532.] {
            ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                dialog::popup_style(ui);
                edit(ui, &w, &mut rule);
                assert!(
                    ui.min_rect().width() <= width + 1.,
                    "automation overflow {width} -> {:?}",
                    ui.min_rect()
                );
            })
            .drop_without_applying_deltas();
            assert_eq!(rule, original);
        }
    }
}
