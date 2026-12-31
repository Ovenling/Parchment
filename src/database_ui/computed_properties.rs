use std::collections::BTreeMap;

use eframe::egui::{
    self, Button, TextBuffer, TextEdit, TextStyle, Ui,
    text::{CCursor, CCursorRange},
};

use crate::{
    database::{
        Property, PropertyKind,
        computed::{Rollup, RollupOperation},
        formula::Formula,
    },
    dialog, menu,
    model::Id,
    theme::{self, Icon},
};

mod completion;

/// Return true on Apply, so a standalone calculation popup can close.
/// A column settings form contains other controls and stays open.
pub(super) fn edit(
    ui: &mut Ui,
    collection: Id,
    property: &mut Property,
    catalog: &BTreeMap<Id, Vec<Property>>,
    opening: bool,
) -> bool {
    let fields = catalog.get(&collection).map_or(&[][..], Vec::as_slice);
    ui.push_id(
        (collection, property.id, "computed-property"),
        |ui| match property.kind {
            PropertyKind::Formula => edit_formula(ui, property, fields, catalog, opening),
            PropertyKind::Rollup => edit_rollup(ui, property, fields, catalog, opening),
            _ => false,
        },
    )
    .inner
}

#[derive(Clone)]
struct FormulaDraft {
    saved: Option<Formula>,
    initial_source: String,
    source: String,
    menu: completion::Menu,
}

impl FormulaDraft {
    fn from_formula(formula: Option<&Formula>, fields: &[Property]) -> Self {
        let source = formula
            .map(|formula| formula.to_source(|id| reference_name(id, fields)))
            .unwrap_or_default();
        Self {
            saved: formula.cloned(),
            initial_source: source.clone(),
            source,
            menu: completion::Menu::default(),
        }
    }
}

fn check_rollups(
    property: &Property,
    formula: &Formula,
    fields: &[Property],
    catalog: &BTreeMap<Id, Vec<Property>>,
) -> Result<(), String> {
    if formula.result_kind(fields) == property.result_kind(fields) {
        return Ok(());
    }
    let mut updated = fields.to_vec();
    if let Some(field) = updated.iter_mut().find(|p| p.id == property.id) {
        field.formula = Some(formula.clone());
    }
    // A second formula may forward this result to a remote rollup.
    for other in catalog.values().flatten() {
        if let Some(rollup) = other.rollup
            && rollup.operation.requires_numeric()
            && let Some(id) = rollup.target
            && let Some(index) = fields.iter().position(|p| p.id == id)
            && fields[index].result_kind(fields).is_numeric()
            && !updated[index].result_kind(&updated).is_numeric()
        {
            return Err(format!(
                "Edit the rollup “{}” first. It needs a number from “{}”.",
                other.name, fields[index].name
            ));
        }
    }
    Ok(())
}

fn edit_formula(
    ui: &mut Ui,
    property: &mut Property,
    fields: &[Property],
    catalog: &BTreeMap<Id, Vec<Property>>,
    opening: bool,
) -> bool {
    let key = ui.make_persistent_id("formula-draft");
    let current = FormulaDraft::from_formula(property.formula.as_ref(), fields);
    let mut draft = ui
        .data(|data| data.get_temp::<FormulaDraft>(key))
        .filter(|draft| !opening && draft.saved == current.saved)
        .unwrap_or_else(|| current.clone());
    if draft.initial_source != current.initial_source {
        if draft.source == draft.initial_source {
            draft.source.clone_from(&current.source);
        }
        draft.initial_source.clone_from(&current.initial_source);
    }
    let original_references = property
        .formula
        .as_ref()
        .map(Formula::references)
        .unwrap_or_default();
    let input_id = ui.make_persistent_id("formula-input");
    if opening {
        // A dismissed draft should not carry a selection or undo history into a new edit.
        egui::text_edit::TextEditState::default().store(ui.ctx(), input_id);
        ui.memory_mut(|memory| memory.request_focus(input_id));
    }
    let keypress = draft.menu.keys(ui, input_id);
    let mut output = TextEdit::multiline(&mut draft.source)
        .id(input_id)
        .font(TextStyle::Monospace)
        .event_filter(egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: draft.menu.visible,
            tab: draft.menu.visible,
        })
        .desired_width(ui.available_width())
        .desired_rows(2)
        .hint_text(egui::RichText::new("[Quantity] * [Unit price]").monospace())
        .show(ui);
    let response = output
        .response
        .response
        .clone()
        .accessible_name(format!("Formula for {}", property.name));
    if opening {
        response.request_focus();
    }

    let inputs = fields.iter().filter(|field| {
        field.id != property.id && (!field.archived || original_references.contains(&field.id))
    });
    draft.menu.show(
        ui,
        keypress,
        &mut draft.source,
        &mut output,
        fields,
        inputs.clone(),
    );
    let insert = ui
        .horizontal_wrapped(|ui| {
            let chosen = {
                let button =
                    Button::new(("Insert property", theme::icon(ui, Icon::ChevronDown, 14.0)));
                let (_, chosen) = menu::trigger(button).ui(ui, |ui| {
                    menu::prepare(ui);
                    ui.set_width(244.0);
                    egui::ScrollArea::vertical()
                        .max_height(244.0)
                        .show(ui, |ui| {
                            if menu::action(ui, Icon::FileText, "Record title")
                                .on_hover_text("title()")
                                .clicked()
                            {
                                ui.close();
                                return Some("title()".to_owned());
                            }
                            for field in inputs {
                                let token = reference_token(field.id, fields);
                                let label = property_label(field, fields);
                                if menu::action(ui, super::property_icon(field), &label)
                                    .on_hover_text(&token)
                                    .clicked()
                                {
                                    ui.close();
                                    return Some(token);
                                }
                            }
                            None
                        })
                        .inner
                });
                chosen.and_then(|response| response.inner)
            };
            let example = insert_function(ui);
            chosen.or(example)
        })
        .inner;
    if let Some(token) = insert {
        draft.menu.visible = false;
        let range = output.state.cursor.char_range().map_or_else(
            || {
                let end = CCursor::end_of_str(&draft.source).index;
                end..end
            },
            |range| range.as_sorted_char_range(),
        );
        let start = range.start;
        draft.source.delete_char_range(range);
        let count = draft.source.insert_text(&token, start);
        output
            .state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(start) + count)));
        output.state.clone().store(ui.ctx(), response.id);
        response.request_focus();
    }
    let candidate = if draft.source.trim().is_empty() {
        Ok(None)
    } else {
        Formula::parse_detailed(&draft.source, |reference| {
            resolve_reference(reference, fields, property.id, &original_references)
        })
        .and_then(|formula| {
            check_rollups(property, &formula, fields, catalog).map_err(|message| {
                crate::database::formula::Diagnostic {
                    message,
                    offset: None,
                }
            })?;
            Ok(Some(formula))
        })
    };
    match &candidate {
        Err(error) => {
            completion::diagnostic(ui, &output, &draft.source, error);
        }
        Ok(parsed) => {
            let label = parsed.as_ref().map_or_else(
                || "Type [ for properties or Ctrl+Space for suggestions.".to_owned(),
                |f| format!("Result · {}", f.result_kind(fields).label()),
            );
            ui.label(egui::RichText::new(label).size(13.0).color(theme::palette().muted))
                .on_hover_text("Compare with ==, !=, >, >=, < or <=. Combine tests with &&, || or !. Use double quotes around text. Use blank for no value.");
        }
    }
    let changed = draft.source != current.source;
    let mut apply = false;
    ui.horizontal_wrapped(|ui| {
        apply = ui
            .add_enabled_ui(changed && candidate.is_ok(), |ui| {
                dialog::primary(ui, "Apply")
            })
            .inner
            .clicked();
        if ui.add_enabled(changed, Button::new("Reset")).clicked() {
            draft.source.clone_from(&current.source);
            draft.menu.visible = false;
        }
        if ui
            .add_enabled(!draft.source.is_empty(), Button::new("Clear"))
            .clicked()
        {
            draft.source.clear();
            draft.menu.visible = false;
        }
    });
    if apply && let Ok(formula) = candidate {
        property.formula = formula;
        draft = FormulaDraft::from_formula(property.formula.as_ref(), fields);
    }
    super::remember_local_undo(ui, &response);
    ui.data_mut(|data| data.insert_temp(key, draft));
    apply
}

type FunctionGroup = (Icon, &'static str, &'static [(&'static str, &'static str)]);
const FUNCTIONS: &[FunctionGroup] = &[
    (
        Icon::CheckSquare,
        "Conditions",
        &[
            ("title()", "title()"),
            ("if(…)", r#"if(1 > 0, "Yes", "No")"#),
            ("and(…)", "and(true, false)"),
            ("or(…)", "or(true, false)"),
            ("not(…)", "not(false)"),
            ("empty(…)", "empty(title())"),
            ("coalesce(…)", "coalesce(blank, 0)"),
        ],
    ),
    (
        Icon::Hash,
        "Numbers",
        &[
            ("abs(…)", "abs(-2)"),
            ("min(…)", "min(1, 2)"),
            ("max(…)", "max(1, 2)"),
            ("round(…)", "round(3.5)"),
            ("number(…)", r#"number("10")"#),
        ],
    ),
    (
        Icon::Type,
        "Text",
        &[
            ("concat(…)", r#"concat("Item ", title())"#),
            ("text(…)", "text(10)"),
            ("upper(…)", "upper(title())"),
            ("lower(…)", "lower(title())"),
            ("trim(…)", "trim(title())"),
            ("length(…)", "length(title())"),
            ("contains(…)", r#"contains(title(), "draft")"#),
            ("startsWith(…)", r#"startsWith(title(), "A")"#),
            ("endsWith(…)", r#"endsWith(title(), "!")"#),
            ("substring(…)", "substring(title(), 0, 3)"),
            ("replace(…)", r#"replace(title(), "old", "new")"#),
        ],
    ),
    (
        Icon::Calendar,
        "Dates",
        &[
            ("today()", "today()"),
            ("date(…)", r#"date("2026-12-31")"#),
            ("dateAdd(…)", r#"dateAdd(today(), 1, "week")"#),
            ("dateSubtract(…)", r#"dateSubtract(today(), 1, "month")"#),
            (
                "dateBetween(…)",
                r#"dateBetween(date("2026-12-31"), today(), "days")"#,
            ),
            ("formatDate(…)", r#"formatDate(today(), "%Y-%m-%d")"#),
            ("year(…)", "year(today())"),
            ("month(…)", "month(today())"),
            ("day(…)", "day(today())"),
            ("weekday(…)", "weekday(today())"),
        ],
    ),
];

fn insert_function(ui: &mut Ui) -> Option<String> {
    let button = Button::new(("Functions", theme::icon(ui, Icon::ChevronDown, 14.0)));
    let mut picked = None;
    menu::trigger(button).ui(ui, |ui| {
        menu::prepare(ui);
        for &(icon, name, examples) in FUNCTIONS {
            menu::submenu(ui, icon, name, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(270.0)
                    .show(ui, |ui| {
                        for &(label, example) in examples {
                            if menu::action(ui, Icon::FunctionSquare, label)
                                .on_hover_text(example)
                                .clicked()
                            {
                                picked = Some(example.to_owned());
                                ui.close();
                            }
                        }
                    });
            });
        }
    });
    picked
}

fn reference_name(id: Id, fields: &[Property]) -> Option<String> {
    let name = fields.iter().find(|field| field.id == id)?.name.as_str();
    let unique = fields.iter().filter(|field| field.name == name).count() == 1;
    (unique && !name.is_empty() && name.trim() == name && !name.starts_with('#'))
        .then(|| name.to_owned())
}

fn reference_token(id: Id, fields: &[Property]) -> String {
    reference_name(id, fields).map_or_else(
        || format!("[#{id}]"),
        |name| format!("[{}]", name.replace('\\', "\\\\").replace(']', "\\]")),
    )
}

fn resolve_reference(
    name: &str,
    fields: &[Property],
    current: Id,
    original_references: &[Id],
) -> Result<Id, String> {
    let field = if let Some(raw) = name.strip_prefix('#') {
        let id = Id::parse_str(raw).map_err(|_| format!("Invalid property ID [{name}]."))?;
        fields.iter().find(|field| field.id == id)
    } else {
        let mut matches = fields.iter().filter(|field| field.name == name);
        let first = matches.next();
        if matches.next().is_some() {
            return Err(format!(
                "Multiple properties are named “{name}”. Use Insert property to select one by ID."
            ));
        }
        first
    }
    .ok_or_else(|| format!("Unknown property [{name}]."))?;

    if field.id == current {
        return Err("A formula cannot refer to its own property.".to_owned());
    }
    if field.archived && !original_references.contains(&field.id) {
        return Err(format!(
            "Restore “{}” before using it in a new formula.",
            field.name
        ));
    }
    Ok(field.id)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RollupFields {
    relation: Option<Id>,
    target: Option<Id>,
    operation: RollupOperation,
}

impl RollupFields {
    fn from_rollup(rollup: Option<Rollup>) -> Self {
        rollup.map_or(
            Self {
                relation: None,
                target: None,
                operation: RollupOperation::CountLinked,
            },
            |rollup| Self {
                relation: Some(rollup.relation),
                target: rollup.target,
                operation: rollup.operation,
            },
        )
    }
}

#[derive(Clone, Copy)]
struct RollupDraft {
    saved: Option<Rollup>,
    fields: RollupFields,
}

fn edit_rollup(
    ui: &mut Ui,
    property: &mut Property,
    fields: &[Property],
    catalog: &BTreeMap<Id, Vec<Property>>,
    opening: bool,
) -> bool {
    let key = ui.make_persistent_id("rollup-draft");
    let saved = property.rollup;
    let initial = RollupFields::from_rollup(saved);
    let mut draft = ui
        .data(|data| data.get_temp::<RollupDraft>(key))
        .filter(|draft| !opening && draft.saved == saved)
        .unwrap_or(RollupDraft {
            saved,
            fields: initial,
        });

    let relation_allowed = |field: &Property| {
        field.kind == PropertyKind::Relation
            && field
                .relation_target
                .is_some_and(|id| catalog.contains_key(&id))
            && (!field.archived || saved.is_some_and(|rollup| rollup.relation == field.id))
    };
    let previous = draft.fields.relation;
    choose_property(
        ui,
        "Relation",
        &mut draft.fields.relation,
        fields,
        relation_allowed,
    );
    if previous != draft.fields.relation {
        draft.fields.target = None;
    }

    let relation = draft.fields.relation.and_then(|id| {
        fields
            .iter()
            .find(|field| field.id == id && relation_allowed(field))
    });
    let candidate = if draft.fields.relation.is_none() {
        if !fields.iter().any(relation_allowed) {
            ui.weak("Add a Relation property to use a rollup.");
        }
        Ok(None)
    } else if let Some(relation) = relation {
        super::settings::field(ui, "Calculation", |ui| {
            menu::combo("rollup-operation")
                .width(ui.available_width())
                .truncate()
                .selected_text(draft.fields.operation.label())
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    for operation in RollupOperation::ALL {
                        menu::choose(
                            ui,
                            &mut draft.fields.operation,
                            operation,
                            operation.label(),
                        );
                    }
                })
                .response
                .accessible_name("Rollup calculation");
        });

        let operation = draft.fields.operation;
        if operation.requires_target() {
            let targets = relation
                .relation_target
                .and_then(|id| catalog.get(&id))
                .map_or(&[][..], Vec::as_slice);
            let target_allowed = |field: &Property| {
                field.id != property.id
                    && (!operation.requires_numeric() || field.result_kind(targets).is_numeric())
                    && (!field.archived
                        || saved.is_some_and(|rollup| {
                            rollup.relation == relation.id && rollup.target == Some(field.id)
                        }))
            };
            if draft.fields.target.is_some_and(|id| {
                !targets
                    .iter()
                    .any(|field| field.id == id && target_allowed(field))
            }) {
                draft.fields.target = None;
            }
            choose_property(
                ui,
                "Related property",
                &mut draft.fields.target,
                targets,
                target_allowed,
            );
            if draft.fields.target.is_none() {
                if !targets.iter().any(target_allowed) {
                    ui.weak(if operation.requires_numeric() {
                        "The related database needs a numeric property for this calculation."
                    } else {
                        "The related database needs a property for this calculation."
                    });
                } else {
                    ui.weak("Choose a related property to apply this rollup.");
                }
                Err(())
            } else {
                Ok(Some(Rollup {
                    relation: relation.id,
                    target: draft.fields.target,
                    operation,
                }))
            }
        } else {
            draft.fields.target = None;
            Ok(Some(Rollup {
                relation: relation.id,
                target: None,
                operation,
            }))
        }
    } else {
        ui.colored_label(ui.visuals().error_fg_color, "Choose an available relation.");
        Err(())
    };

    let changed = draft.fields != initial;
    let mut apply = false;
    ui.horizontal_wrapped(|ui| {
        apply = ui
            .add_enabled_ui(changed && candidate.is_ok(), |ui| {
                dialog::primary(ui, "Apply")
            })
            .inner
            .clicked();
        if ui.add_enabled(changed, Button::new("Reset")).clicked() {
            draft.fields = initial;
        }
        if ui
            .add_enabled(draft.fields.relation.is_some(), Button::new("Clear"))
            .clicked()
        {
            draft.fields = RollupFields::from_rollup(None);
        }
    });
    if apply && let Ok(rollup) = candidate {
        property.rollup = rollup;
        draft.saved = rollup;
        draft.fields = RollupFields::from_rollup(rollup);
    }
    ui.data_mut(|data| data.insert_temp(key, draft));
    apply
}

fn choose_property(
    ui: &mut Ui,
    label: &str,
    selected: &mut Option<Id>,
    fields: &[Property],
    include: impl Fn(&Property) -> bool,
) {
    let name = selected
        .and_then(|id| fields.iter().find(|field| field.id == id))
        .map(|field| property_label(field, fields))
        .unwrap_or_else(|| "Choose…".to_owned());
    super::settings::field(ui, label, |ui| {
        ui.add_enabled_ui(fields.iter().any(&include), |ui| {
            menu::combo(label)
                .width(ui.available_width())
                .selected_text(name)
                .truncate()
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    for field in fields.iter().filter(|field| include(field)) {
                        let name = property_label(field, fields);
                        menu::choose(ui, selected, Some(field.id), &name)
                            .on_hover_text(format!("{name} · {} property", field.kind.label()));
                    }
                })
                .response
                .accessible_name(label);
        });
    });
}

fn property_label(field: &Property, fields: &[Property]) -> String {
    let name = if field.name.trim().is_empty() {
        "Untitled property"
    } else {
        field.name.as_str()
    };
    let duplicate = fields
        .iter()
        .filter(|other| other.name == field.name)
        .count()
        > 1;
    let mut label = name.to_owned();
    if field.archived {
        label.push_str(" (archived)");
    }
    if duplicate {
        let id = field.id.to_string();
        label.push_str(&format!(" · {}", &id[..8]));
    }
    label
}

#[test]
fn a_formula_type_change_protects_numeric_rollups_of_forwarded_values() {
    use crate::database::Collection;
    let mut items = Collection::new("Items");
    let price = items.add_property("Price", PropertyKind::Formula);
    items.properties.last_mut().unwrap().formula =
        Some(Formula::parse("3", |_| unreachable!()).unwrap());
    let amount = items.add_property("Amount", PropertyKind::Formula);
    items.properties.last_mut().unwrap().formula =
        Some(Formula::parse("[Price]", |_| Ok(price)).unwrap());
    let mut orders = Collection::new("Orders");
    let relation = orders.add_relation("Items", items.id);
    orders.add_property("Subtotal", PropertyKind::Rollup);
    orders.properties.last_mut().unwrap().rollup = Some(Rollup {
        relation,
        target: Some(amount),
        operation: RollupOperation::Sum,
    });
    let catalog = BTreeMap::from([(orders.id, orders.properties)]);
    let check = |source| {
        check_rollups(
            items.property(price).unwrap(),
            &Formula::parse(source, |_| unreachable!()).unwrap(),
            &items.properties,
            &catalog,
        )
    };
    assert!(check("4 * 2").is_ok());
    assert!(check(r#""free""#).unwrap_err().contains("Subtotal"));
}
