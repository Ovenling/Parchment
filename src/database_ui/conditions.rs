use super::*;
use crate::database::{FilterGroup, RelativeDate};

pub(super) fn active(view: &View, panel: SettingsPanel) -> bool {
    match panel {
        SettingsPanel::Filters => view.configured_filters().next().is_some(),
        SettingsPanel::Sort => !view.manual_order() && !view.sorts.is_empty(),
        SettingsPanel::View
        | SettingsPanel::Visibility
        | SettingsPanel::Properties
        | SettingsPanel::Column(_)
        | SettingsPanel::AddColumn
        | SettingsPanel::Computed(_) => false,
    }
}

fn field_info<'a>(
    field: Field,
    title: &str,
    properties: &'a [Property],
) -> (String, Option<&'a Property>) {
    match field {
        Field::Title => (title.into(), None),
        Field::Property(id) => match properties.iter().find(|p| p.id == id) {
            Some(p) => (settings::property_name(p), Some(p)),
            None => ("Missing property".into(), None),
        },
    }
}

fn filter_label(filter: &Filter, title: &str, properties: &[Property]) -> String {
    let (name, property) = field_info(filter.field, title, properties);
    let kind = settings::filter_kind(property, properties);
    let op = settings::operator_name(filter.op, kind);
    let mut label = format!("{name} {op}");
    if let Operator::Relative(RelativeDate::PastDays(n) | RelativeDate::NextDays(n)) = filter.op {
        let unit = if n == 1 { "day" } else { "days" };
        return format!("{label} {n} {unit} including today");
    }
    // Unary operators retain the last operand for switching back.
    if !matches!(
        filter.op,
        Operator::IsSet | Operator::IsUnset | Operator::Relative(_)
    ) && let Some(value) = &filter.value
    {
        let text = match value {
            Value::Text(text) | Value::Url(text) => format!("“{text}”"),
            Value::Checkbox(true) => "checked".into(),
            Value::Checkbox(false) => "unchecked".into(),
            Value::Number(n) => {
                // Keep the exact threshold even when cells round to two decimals.
                let prefix = property
                    .and_then(|p| p.currency.as_deref())
                    .unwrap_or_default();
                format!("{prefix}{n}")
            }
            other => other.display(property.map_or(&[], |p| p.options.as_slice())),
        };
        label.push(' ');
        label.push_str(&text);
    }
    label
}

fn connective(mode: FilterMode) -> &'static str {
    match mode {
        FilterMode::All => "and",
        FilterMode::Any => "or",
    }
}

pub(crate) fn labels(
    filters: &[Filter],
    groups: &[FilterGroup],
    title: &str,
    properties: &[Property],
) -> Vec<String> {
    let mut items: Vec<_> = filters
        .iter()
        .filter(|rule| rule.is_configured())
        .map(|rule| filter_label(rule, title, properties))
        .collect();
    for group in groups {
        let inner = labels(&group.filters, &group.groups, title, properties);
        if !inner.is_empty() {
            let op = format!(" {} ", connective(group.mode));
            items.push(format!("({})", inner.join(&op)));
        }
    }
    items
}

fn chip(ui: &mut Ui, icon: Icon, text: String) -> egui::Response {
    ui.add(
        Button::new((
            theme::icon(ui, icon, 14.0).tint(theme::palette().accent),
            RichText::new(text)
                .size(13.5)
                .color(theme::palette().accent),
        ))
        .wrap()
        .corner_radius(6)
        .gap(5.0)
        .fill(theme::palette().tint)
        .min_size(egui::vec2(0.0, 26.0)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn show(
    ui: &mut Ui,
    view: &View,
    properties: &[Property],
) -> Option<(SettingsPanel, egui::Response)> {
    let sorted = active(view, SettingsPanel::Sort);
    if !sorted && !active(view, SettingsPanel::Filters) {
        return None;
    }
    let mut clicked = None;
    // Wrap complete rules onto new lines. Only a very long list of rules
    // should scroll, leaving room for records even in a narrow split view.
    ScrollArea::vertical()
        .id_salt(("applied-conditions", view.id))
        .max_height((ui.available_height() - 170.0).clamp(58.0, 225.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                ui.spacing_mut().button_padding = egui::vec2(7.0, 3.0);
                ui.visuals_mut().widgets.hovered.bg_stroke.color = theme::palette().accent;
                let rules = labels(&view.filters, &view.groups, title_label(view), properties);
                for (index, mut label) in rules.into_iter().enumerate() {
                    if index > 0 {
                        label = format!("{} {label}", connective(view.filter_mode));
                    }
                    let response = chip(ui, Icon::Filter, label).on_hover_text("Edit filters");
                    if response.clicked() {
                        clicked = Some((SettingsPanel::Filters, response));
                    }
                }
                if sorted {
                    for (index, sort) in view.sorts.iter().enumerate() {
                        let (icon, direction) = if sort.descending {
                            (Icon::ArrowDown, "Descending")
                        } else {
                            (Icon::ArrowUp, "Ascending")
                        };
                        let (name, _) = field_info(sort.field, title_label(view), properties);
                        let mut label = format!("{name} · {direction}");
                        if view.sorts.len() > 1 {
                            label.insert_str(0, &format!("{}. ", index + 1));
                        }
                        let response = chip(ui, icon, label).on_hover_text("Edit sort order");
                        if response.clicked() {
                            clicked = Some((SettingsPanel::Sort, response));
                        }
                    }
                }
            });
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_preserve_grouping_and_ignore_stale_relative_date_operands() {
        let mut db = Collection::new("Invoices");
        let date = Field::Property(db.add_property("Due", PropertyKind::Date));
        let overdue = Filter {
            field: date,
            op: Operator::Relative(RelativeDate::BeforeToday),
            value: Some(Value::Date(chrono::NaiveDate::MIN)),
        };
        let group = FilterGroup {
            mode: FilterMode::Any,
            filters: vec![
                overdue,
                Filter {
                    field: date,
                    op: Operator::Relative(RelativeDate::NextDays(5)),
                    value: None,
                },
            ],
            groups: vec![FilterGroup {
                mode: FilterMode::All,
                filters: vec![Filter {
                    field: Field::Title,
                    op: Operator::Contains,
                    value: None,
                }],
                groups: vec![],
            }],
        };
        assert_eq!(
            labels(&[], &[group], "Name", &db.properties),
            ["(Due is before today or Due is in the next 5 days including today)"]
        );
    }

    #[test]
    fn only_applied_rules_activate_controls() {
        let db = Collection::new("Tasks");
        let mut view = db.views[1].clone();
        view.filters.push(Filter {
            field: Field::Title,
            op: Operator::Contains,
            value: Some(Value::Text(String::new())),
        });
        assert!(!active(&view, SettingsPanel::Filters));
        view.filters[0].op = Operator::IsUnset;
        assert!(active(&view, SettingsPanel::Filters));
        assert!(active(&view, SettingsPanel::Sort));
        view.set_manual_order(true);
        assert!(!active(&view, SettingsPanel::Sort));
        view.set_manual_order(false);
        assert!(active(&view, SettingsPanel::Sort));
    }

    #[test]
    fn conditions_resolve_live_choices_and_do_not_round_comparisons() {
        let mut db = Collection::new("Tasks");
        let amount = db.add_property("Cost", PropertyKind::Number);
        db.properties[1].currency = Some("€".into());
        let mut rule = Filter {
            field: Field::Property(amount),
            op: Operator::Greater,
            value: Some(Value::Number(1.005)),
        };
        assert_eq!(
            filter_label(&rule, "Name", &db.properties),
            "Cost is greater than €1.005"
        );
        rule.op = Operator::IsSet;
        assert_eq!(
            filter_label(&rule, "Name", &db.properties),
            "Cost has a value"
        );
        rule.field = Field::Property(db.properties[0].id);
        rule.op = Operator::Is;
        rule.value = Some(Value::Select(db.properties[0].options[0].id));
        db.properties[0].options[0].name = "Pending".into();
        assert_eq!(
            filter_label(&rule, "Name", &db.properties),
            "Status is Pending"
        );
    }
}
