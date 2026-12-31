//! A filter group has the same controls at every level. Widget IDs follow
//! the branch path, so editors in sibling groups have independent drafts.
use super::*;
use crate::database::{FilterGroup, RelativeDate};

pub(in crate::database_ui) fn filter_kind(
    property: Option<&Property>,
    properties: &[Property],
) -> PropertyKind {
    let Some(property) = property else {
        return PropertyKind::Text;
    };
    match property.result_kind(properties) {
        PropertyKind::AiSummary => PropertyKind::Text,
        PropertyKind::AutoId | PropertyKind::Rollup | PropertyKind::Formula => PropertyKind::Number,
        PropertyKind::Created | PropertyKind::Edited => PropertyKind::Date,
        kind => kind,
    }
}

fn selected(field: Field, properties: &[Property]) -> Option<&Property> {
    match field {
        Field::Title => None,
        Field::Property(id) => properties.iter().find(|p| p.id == id),
    }
}

pub(in crate::database_ui) fn filter_for(field: Field, properties: &[Property]) -> Filter {
    let kind = filter_kind(selected(field, properties), properties);
    Filter {
        field,
        op: operators(kind)[0],
        value: None,
    }
}

pub(super) fn filters(ui: &mut Ui, view: &mut View, properties: &[Property]) {
    let title = title_label(view).to_owned();
    let editor = Editor {
        title: &title,
        properties,
    };
    editor.group(
        ui,
        &mut view.filter_mode,
        &mut view.filters,
        &mut view.groups,
        0,
    );
}

/// Automations use the same property, operator and operand controls as saved
/// views, with a single flat group whose conditions must all match.
pub(in crate::database_ui) fn and_conditions(
    ui: &mut Ui,
    filters: &mut Vec<Filter>,
    properties: &[Property],
) {
    let editor = Editor {
        title: "Name",
        properties,
    };
    editor.rows(ui, filters);
    if let Some(field) = add_rule(ui, "Add condition", properties, editor.title) {
        filters.push(filter_for(field, properties));
    }
}

struct Editor<'a> {
    title: &'a str,
    properties: &'a [Property],
}

pub(in crate::database_ui) fn condition(
    ui: &mut Ui,
    filter: &mut Filter,
    title: &str,
    properties: &[Property],
) -> bool {
    Editor { title, properties }.rule(ui, filter)
}

impl Editor<'_> {
    fn group(
        &self,
        ui: &mut Ui,
        mode: &mut FilterMode,
        filters: &mut Vec<Filter>,
        groups: &mut Vec<FilterGroup>,
        depth: usize,
    ) -> bool {
        let root = depth == 0;
        if root && filters.is_empty() && groups.is_empty() {
            dialog::section(ui, "Filter by");
            if let Some(field) = pick_field(ui, self.properties, self.title) {
                filters.push(filter_for(field, self.properties));
            }
            ui.separator();
            add_group(ui, *mode, groups);
            return false;
        }

        let mut close = false;
        ui.horizontal(|ui| {
            if ui.available_width() >= 236.0 {
                dialog::section(ui, if root { "Match" } else { "Group" });
            }
            menu::combo("connective")
                .selected_text(match mode {
                    FilterMode::All => "All · AND",
                    FilterMode::Any => "Any · OR",
                })
                .width((ui.available_width() - 43.0).clamp(60.0, 108.0))
                .truncate()
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    menu::choose(ui, mode, FilterMode::All, "All rules · AND");
                    menu::choose(ui, mode, FilterMode::Any, "Any rule · OR");
                })
                .response
                .accessible_name("Filter group logic");
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if root {
                    if ui
                        .add(
                            Button::new(
                                RichText::new("Clear all")
                                    .size(13.5)
                                    .color(theme::palette().muted),
                            )
                            .frame_when_inactive(false)
                            .truncate(),
                        )
                        .clicked()
                    {
                        filters.clear();
                        groups.clear();
                    }
                } else if dialog::icon_button(ui, Icon::X, "Remove group", true).clicked() {
                    close = true;
                }
            });
        });

        self.rows(ui, filters);
        let mut delete = None;
        for (index, child) in groups.iter_mut().enumerate() {
            ui.push_id(("group", index), |ui| {
                let frame = Frame::new()
                    .inner_margin(if ui.available_width() < 288.0 { 3 } else { 7 })
                    .corner_radius(8)
                    .stroke(Stroke::new(1.0, theme::palette().line))
                    .fill(if depth.is_multiple_of(2) {
                        theme::palette().inspector
                    } else {
                        theme::palette().surface
                    });
                let width = ui.available_width() - frame.total_margin().sum().x;
                frame.show(ui, |ui| {
                    ui.set_width(width.max(1.0));
                    if self.group(
                        ui,
                        &mut child.mode,
                        &mut child.filters,
                        &mut child.groups,
                        depth + 1,
                    ) {
                        delete = Some(index);
                    }
                });
            });
        }
        if let Some(index) = delete {
            groups.remove(index);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(field) = add_rule(ui, "Add filter", self.properties, self.title) {
                filters.push(filter_for(field, self.properties));
            }
            if depth < 8 {
                add_group(ui, *mode, groups);
            }
        });
        close
    }

    fn rows(&self, ui: &mut Ui, filters: &mut Vec<Filter>) {
        let mut remove = None;
        for (index, filter) in filters.iter_mut().enumerate() {
            ui.push_id(("rule", index), |ui| {
                if index > 0 {
                    ui.separator();
                }
                if self.rule(ui, filter) {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            filters.remove(index);
        }
    }

    fn rule(&self, ui: &mut Ui, filter: &mut Filter) -> bool {
        let two_lines = ui.available_width() < 262.0;
        let remove = ui
            .horizontal(|ui| {
                let spacing = ui.spacing().item_spacing.x;
                let width = (ui.available_width() - dialog::ICON_BUTTON_SIZE - spacing).max(1.0);
                let field_width = if two_lines {
                    width
                } else {
                    ((width - spacing) * 0.44).floor()
                };
                ui.allocate_ui(vec2(field_width, 30.0), |ui| {
                    ui.set_width(field_width);
                    if field_selector(
                        ui,
                        &mut filter.field,
                        self.title,
                        self.properties,
                        field_width,
                    ) {
                        *filter = filter_for(filter.field, self.properties);
                    }
                });
                if !two_lines {
                    let width = width - spacing - field_width;
                    ui.allocate_ui(vec2(width, 30.0), |ui| {
                        ui.set_width(width);
                        operation(ui, filter, self.properties);
                    });
                }
                dialog::icon_button(ui, Icon::X, "Remove filter", true).clicked()
            })
            .inner;
        if two_lines {
            operation(ui, filter, self.properties);
        }
        let property = selected(filter.field, self.properties);
        let kind = filter_kind(property, self.properties);
        match &mut filter.op {
            Operator::Relative(RelativeDate::NextDays(days) | RelativeDate::PastDays(days)) => {
                ui.horizontal_wrapped(|ui| {
                    let days = ui
                        .add(egui::DragValue::new(days).range(1..=36500))
                        .accessible_name("Days");
                    crate::editor::block_field(&days);
                    ui.label(
                        RichText::new("days including today")
                            .size(13.5)
                            .color(theme::palette().muted),
                    );
                });
            }
            Operator::IsSet | Operator::IsUnset | Operator::Relative(_) => {}
            _ => operand(ui, filter, property, kind),
        }
        remove
    }
}

fn operation(ui: &mut Ui, filter: &mut Filter, properties: &[Property]) {
    let kind = filter_kind(selected(filter.field, properties), properties);
    menu::combo("operation")
        .width(ui.available_width())
        .truncate()
        .selected_text(operator_name(filter.op, kind))
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            for &op in operators(kind) {
                // A custom day count remains selected when reopening the menu.
                let option = match (filter.op, op) {
                    (
                        Operator::Relative(RelativeDate::PastDays(_)),
                        Operator::Relative(RelativeDate::PastDays(_)),
                    )
                    | (
                        Operator::Relative(RelativeDate::NextDays(_)),
                        Operator::Relative(RelativeDate::NextDays(_)),
                    ) => filter.op,
                    _ => op,
                };
                menu::choose(ui, &mut filter.op, option, operator_name(op, kind));
            }
        })
        .response
        .accessible_name("Filter operation");
}

fn add_group(ui: &mut Ui, mode: FilterMode, groups: &mut Vec<FilterGroup>) {
    if ui
        .add(
            Button::new((
                theme::icon(ui, Icon::Layers, 16.0).tint(theme::palette().accent),
                RichText::new("Add group").color(theme::palette().accent),
            ))
            .frame_when_inactive(false)
            .gap(7.0),
        )
        .clicked()
    {
        groups.push(FilterGroup {
            mode: if mode == FilterMode::All {
                FilterMode::Any
            } else {
                FilterMode::All
            },
            filters: Vec::new(),
            groups: Vec::new(),
        });
    }
}

fn operand(ui: &mut Ui, filter: &mut Filter, property: Option<&Property>, kind: PropertyKind) {
    match kind {
        PropertyKind::Checkbox => {
            let mut checked = !matches!(filter.value, Some(Value::Checkbox(false)));
            ui.checkbox(&mut checked, "Checked");
            filter.value = Some(Value::Checkbox(checked));
        }
        PropertyKind::Select | PropertyKind::MultiSelect => {
            let options = property.map_or(&[][..], |p| p.options.as_slice());
            let choice = options
                .iter()
                .find(|c| filter.value == Some(Value::Select(c.id)));
            let combo = menu::combo("filter-choice")
                .width(ui.available_width())
                .truncate();
            let combo = if let Some(option) = choice {
                combo.selected_text((
                    dot(choice_colors(Some(option)).0, 15.0),
                    option.name.as_str(),
                ))
            } else {
                combo.selected_text("Choose option")
            };
            combo
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    for option in options {
                        let content = (
                            dot(choice_colors(Some(option)).0, 15.0),
                            option.name.as_str(),
                        );
                        let selected = choice.is_some_and(|c| c.id == option.id);
                        if menu::option(ui, selected, content, &option.name).clicked() {
                            filter.value = Some(Value::Select(option.id));
                        }
                    }
                    if options.is_empty() {
                        ui.weak("Add options in Properties.");
                    }
                })
                .response
                .accessible_name("Filter value");
        }
        PropertyKind::Url => {
            // Filter operands can be fragments, while cell values are complete URLs.
            let text = match &filter.value {
                Some(Value::Url(text)) => Some(Value::Text(text.clone())),
                _ => None,
            };
            if let Some(change) = text_value(
                ui,
                PropertyKind::Text,
                text.as_ref(),
                ui.available_width(),
                TextFlow::Single("URL text"),
                "Filter value",
                &CellLayout::Form,
            ) {
                filter.value = change.map(|value| Value::Url(value.display(&[])));
            }
        }
        PropertyKind::Text
        | PropertyKind::Number
        | PropertyKind::Date
        | PropertyKind::Formula
        | PropertyKind::Rollup => {
            let input_kind = if kind.is_computed() {
                PropertyKind::Number
            } else {
                kind
            };
            let hint = if kind == PropertyKind::Date {
                "YYYY-MM-DD"
            } else {
                "Value"
            };
            if let Some(value) = text_value(
                ui,
                input_kind,
                filter.value.as_ref(),
                ui.available_width(),
                TextFlow::Single(hint),
                "Filter value",
                &CellLayout::Form,
            ) {
                // Cell parsers also accept ranges and times, while the
                // filter operand represents one calendar day.
                filter.value = if kind == PropertyKind::Date {
                    value.and_then(|v| v.date().map(Value::Date))
                } else {
                    value
                };
            }
        }
        PropertyKind::AiSummary
        | PropertyKind::Relation
        | PropertyKind::Files
        | PropertyKind::Created
        | PropertyKind::Edited
        | PropertyKind::AutoId => {}
    }
}

fn operators(kind: PropertyKind) -> &'static [Operator] {
    use Operator::*;
    match kind {
        PropertyKind::Text | PropertyKind::AiSummary | PropertyKind::Url => &[
            Contains,
            DoesNotContain,
            StartsWith,
            EndsWith,
            Is,
            IsNot,
            IsSet,
            IsUnset,
        ],
        PropertyKind::Number
        | PropertyKind::AutoId
        | PropertyKind::Formula
        | PropertyKind::Rollup => &[
            Is, IsNot, Less, OnOrBefore, Greater, OnOrAfter, IsSet, IsUnset,
        ],
        PropertyKind::Select | PropertyKind::Checkbox => &[Is, IsNot, IsSet, IsUnset],
        PropertyKind::MultiSelect => &[Contains, DoesNotContain, IsSet, IsUnset],
        PropertyKind::Relation | PropertyKind::Files => &[IsSet, IsUnset],
        PropertyKind::Date | PropertyKind::Created | PropertyKind::Edited => &[
            Is,
            IsNot,
            Relative(RelativeDate::Today),
            Relative(RelativeDate::Yesterday),
            Relative(RelativeDate::Tomorrow),
            Relative(RelativeDate::BeforeToday),
            Relative(RelativeDate::AfterToday),
            Relative(RelativeDate::PastDays(7)),
            Relative(RelativeDate::NextDays(7)),
            Relative(RelativeDate::ThisWeek),
            Relative(RelativeDate::LastWeek),
            Relative(RelativeDate::NextWeek),
            Relative(RelativeDate::ThisMonth),
            Relative(RelativeDate::LastMonth),
            Relative(RelativeDate::NextMonth),
            Less,
            OnOrBefore,
            Greater,
            OnOrAfter,
            IsSet,
            IsUnset,
        ],
    }
}

pub(in crate::database_ui) fn operator_name(op: Operator, kind: PropertyKind) -> &'static str {
    match op {
        Operator::Relative(relative) => match relative {
            RelativeDate::Today => "is today",
            RelativeDate::Yesterday => "is yesterday",
            RelativeDate::Tomorrow => "is tomorrow",
            RelativeDate::BeforeToday => "is before today",
            RelativeDate::AfterToday => "is after today",
            RelativeDate::ThisWeek => "is this week",
            RelativeDate::LastWeek => "is last week",
            RelativeDate::NextWeek => "is next week",
            RelativeDate::ThisMonth => "is this month",
            RelativeDate::LastMonth => "is last month",
            RelativeDate::NextMonth => "is next month",
            RelativeDate::PastDays(_) => "is in the past",
            RelativeDate::NextDays(_) => "is in the next",
        },
        Operator::Is => "is",
        Operator::IsNot => "is not",
        Operator::Contains => "contains",
        Operator::DoesNotContain => "does not contain",
        Operator::StartsWith => "starts with",
        Operator::EndsWith => "ends with",
        Operator::Less if kind == PropertyKind::Date => "is before",
        Operator::Greater if kind == PropertyKind::Date => "is after",
        Operator::OnOrBefore if kind == PropertyKind::Date => "is on or before",
        Operator::OnOrAfter if kind == PropertyKind::Date => "is on or after",
        Operator::Less => "is less than",
        Operator::Greater => "is greater than",
        Operator::OnOrBefore => "is at most",
        Operator::OnOrAfter => "is at least",
        Operator::IsSet if kind == PropertyKind::Relation => "has linked records",
        Operator::IsUnset if kind == PropertyKind::Relation => "has no linked records",
        Operator::IsSet => "has a value",
        Operator::IsUnset => "has no value",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_editors_fit_with_long_names_and_rolling_windows() {
        let mut db = Collection::new("Release plan");
        let day = db.add_property(
            "The date of the next checkpoint in the team's rolling plan",
            PropertyKind::Date,
        );
        let timestamp = db.add_property("Edited", PropertyKind::Edited);
        let files = db.add_property("References", PropertyKind::Files);
        for field in [day, timestamp] {
            let kind = filter_kind(db.property(field), &db.properties);
            assert!(operators(kind).contains(&Operator::Relative(RelativeDate::Today)));
        }
        assert_eq!(
            filter_for(Field::Property(files), &db.properties).op,
            Operator::IsSet
        );
        let mut view = db.views[0].clone();
        let rule = Filter {
            field: Field::Property(day),
            op: Operator::Relative(RelativeDate::NextDays(12)),
            value: None,
        };
        view.groups.push(FilterGroup {
            mode: FilterMode::Any,
            filters: vec![rule.clone()],
            groups: vec![FilterGroup {
                mode: FilterMode::All,
                filters: vec![rule],
                groups: vec![],
            }],
        });
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let before = view.clone();
        for width in [212.0, 384.0] {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(width);
                dialog::popup_style(ui);
                filters(ui, &mut view, &db.properties);
                assert!(
                    ui.min_rect().width() <= width + 1.0,
                    "filter overflow {width} -> {:?}",
                    ui.min_rect()
                );
            })
            .drop_without_applying_deltas();
            assert_eq!(view, before);
        }
    }
}
