//! Query edits are local to the card until Save as view or Insert is clicked.
use super::*;

fn choices(
    ui: &mut Ui,
    label: &str,
    current: &mut String,
    values: impl IntoIterator<Item = String>,
) {
    menu::combo(ui.next_auto_id())
        .width(ui.available_width().min(340.))
        .selected_text(if current.is_empty() {
            label.to_string()
        } else {
            current.replace('_', " ")
        })
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            for v in values {
                let name = if v.is_empty() {
                    label.to_owned()
                } else {
                    v.replace('_', " ")
                };
                menu::choose(ui, current, v, name);
            }
        });
}

fn select(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<String>,
    values: impl IntoIterator<Item = String>,
) {
    let mut current = value.clone().unwrap_or_default();
    choices(
        ui,
        label,
        &mut current,
        std::iter::once(String::new()).chain(values),
    );
    *value = (!current.is_empty()).then_some(current);
}

pub(in crate::app::ai) fn options(ui: &mut Ui, w: &Workspace, card: &mut Spec) {
    ui.label(
        RichText::new("This card only")
            .size(12.)
            .color(theme::palette().muted),
    );
    ui.horizontal(|ui| {
        ui.label("Show up to");
        let mut n = card.limit.unwrap_or(5);
        if ui
            .add(egui::DragValue::new(&mut n).range(1..=100))
            .changed()
        {
            card.limit = Some(n);
        }
    });
    if !card.database() {
        if matches!(card.kind.as_str(), "search" | "tasks" | "gallery") {
            ui.add(
                TextEdit::singleline(card.query.get_or_insert_default())
                    .hint_text("Search")
                    .desired_width(f32::INFINITY),
            );
            if card.kind == "tasks" {
                select(
                    ui,
                    "Open tasks",
                    &mut card.operation,
                    ["all", "completed", "today", "overdue"].map(String::from),
                );
            }
        }
        return;
    }
    let Some(db) = card
        .id
        .filter(|&id| !w.is_hidden(id))
        .and_then(|id| w.collections.get(&id))
    else {
        return;
    };
    let fields = || {
        db.properties
            .iter()
            .filter(|p| !p.archived)
            .map(|p| p.name.clone())
    };
    let names = || std::iter::once("Name".to_string()).chain(fields());
    ui.label("View");
    let current = card.view.as_deref().and_then(|s| {
        db.views
            .iter()
            .find(|v| v.name == s || v.id.to_string() == s)
    });
    menu::combo("saved-view")
        .width(ui.available_width().min(340.))
        .selected_text(current.map_or("Custom", |v| v.name.as_str()))
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            menu::choose(ui, &mut card.view, None, "Custom");
            for v in &db.views {
                menu::choose(ui, &mut card.view, Some(v.id.to_string()), &v.name);
            }
        });
    if card.kind == "database" {
        select(
            ui,
            "Default layout",
            &mut card.layout,
            [
                "Table", "List", "Board", "Gallery", "Calendar", "Timeline", "Chart",
            ]
            .map(String::from),
        );
    }
    if matches!(card.kind.as_str(), "chart" | "database") {
        select(ui, "Group by", &mut card.group_by, fields());
    }
    if card.kind != "database" {
        select(ui, "Property", &mut card.property, fields());
        match card.kind.as_str() {
            "metric" | "chart" => select(
                ui,
                if card.property.is_some() {
                    "Sum"
                } else {
                    "Count records"
                },
                &mut card.operation,
                [
                    "count",
                    "count_filled",
                    "count_empty",
                    "average",
                    "sum",
                    "min",
                    "max",
                ]
                .map(String::from),
            ),
            "progress" => {
                ui.add(
                    TextEdit::singleline(card.query.get_or_insert_default())
                        .hint_text("Completed status")
                        .desired_width(f32::INFINITY),
                );
            }
            _ => {}
        }
    }
    let mut remove = None;
    for (idx, rule) in card.filters.iter_mut().enumerate() {
        ui.push_id(("rule", idx), |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Filter {}", idx + 1));
                if dialog::icon_button(ui, Icon::X, "Remove filter", true).clicked() {
                    remove = Some(idx);
                }
            });
            choices(ui, "Property", &mut rule.property, names());
            choices(
                ui,
                "Operator",
                &mut rule.op,
                [
                    "is",
                    "is_not",
                    "contains",
                    "does_not_contain",
                    "starts_with",
                    "ends_with",
                    "less",
                    "greater",
                    "on_or_before",
                    "on_or_after",
                    "is_set",
                    "is_unset",
                    "today",
                    "yesterday",
                    "tomorrow",
                    "this_week",
                    "last_week",
                    "next_week",
                    "this_month",
                    "last_month",
                    "next_month",
                    "past_days",
                    "next_days",
                ]
                .map(String::from),
            );
            if matches!(
                rule.op.as_str(),
                "is" | "is_not"
                    | "contains"
                    | "does_not_contain"
                    | "starts_with"
                    | "ends_with"
                    | "less"
                    | "greater"
                    | "on_or_before"
                    | "on_or_after"
                    | "past_days"
                    | "next_days"
            ) {
                if let Some(p) = db.properties.iter().find(|p| {
                    p.name == rule.property
                        && !p.options.is_empty()
                        && matches!(rule.op.as_str(), "is" | "is_not")
                }) {
                    choices(
                        ui,
                        "Choose an option",
                        &mut rule.value,
                        p.options.iter().map(|o| o.name.clone()),
                    );
                } else {
                    ui.add(
                        TextEdit::singleline(&mut rule.value)
                            .hint_text("Value")
                            .desired_width(f32::INFINITY),
                    );
                }
            }
        });
    }
    if let Some(idx) = remove {
        card.filters.remove(idx);
    }
    remove = None;
    for (idx, sort) in card.sorts.iter_mut().enumerate() {
        ui.push_id(("sort", idx), |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Sort {}", idx + 1));
                ui.checkbox(&mut sort.descending, "Descending");
                if dialog::icon_button(ui, Icon::X, "Remove sort", true).clicked() {
                    remove = Some(idx);
                }
            });
            choices(ui, "Property", &mut sort.property, names());
        });
    }
    if let Some(idx) = remove {
        card.sorts.remove(idx);
    }
    ui.horizontal_wrapped(|ui| {
        if card.filters.len() < 32 && ui.small_button("+ Filter").clicked() {
            card.filters.push(Rule {
                property: "Name".into(),
                op: "contains".into(),
                value: String::new(),
            });
        }
        if card.sorts.len() < 32 && ui.small_button("+ Sort").clicked() {
            card.sorts.push(SortRule {
                property: "Name".into(),
                descending: false,
            });
        }
    });
    ui.collapsing("Visible properties", |ui| {
        let selected = data::view(w, card)
            .ok()
            .map(|v| v.columns)
            .unwrap_or_default();
        for p in db.properties.iter().filter(|p| !p.archived) {
            let mut checked = selected.contains(&p.id);
            if ui.checkbox(&mut checked, &p.name).changed() {
                let mut ids = selected.clone();
                ids.retain(|&id| id != p.id);
                if checked {
                    ids.push(p.id);
                }
                card.columns = ids.iter().map(Id::to_string).collect();
                if card.columns.is_empty() {
                    card.columns.push("Name".into());
                }
            }
        }
    });
}
