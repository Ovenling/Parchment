//! Conditional colors are view-local decoration. They never filter rows,
//! alter record defaults, or write to the properties they read.
use super::*;
use crate::{
    database::{ConditionalFormat, matches_filter_at},
    dialog,
};

pub(super) fn color(
    view: &View,
    properties: &[Property],
    page: &Page,
    cells: &Cells,
    computed: &ComputedValues,
    column: Option<Field>,
) -> Option<Color32> {
    let mut today = None;
    let mut title = None;
    for rule in &view.formatting {
        let filter = &rule.condition;
        let target = if view.layout == Layout::List {
            None
        } else {
            rule.column
        };
        if target != column || !filter.is_configured() || rule.color == ChoiceColor::Neutral {
            continue;
        }
        let (value, options) = match filter.field {
            Field::Title => (
                Some(&*title.get_or_insert_with(|| Value::Text(page.title.clone()))),
                &[][..],
            ),
            Field::Property(id) => {
                let Some(property) = properties.iter().find(|p| p.id == id) else {
                    continue;
                };
                if computed.error(page.id, id).is_some() {
                    continue;
                }
                (
                    computed.value(cells, page.id, id),
                    property.options.as_slice(),
                )
            }
        };
        let day = *today.get_or_insert_with(|| chrono::Local::now().date_naive());
        if matches_filter_at(filter, value, options, day) {
            return Some(choice_palette(rule.color).1);
        }
    }
    None
}

pub(super) fn settings(ui: &mut Ui, view: &mut View, properties: &[Property]) {
    let title = title_label(view).to_owned();
    let table = view.layout == Layout::Table;
    let rules = &mut view.formatting;
    let count = rules.len();
    egui::CollapsingHeader::new("Conditional formatting")
        .id_salt(("conditional-colors", view.id))
        .show(ui, |ui| {
            if count > 1 {
                ui.add(
                    Label::new(
                        RichText::new("The first matching color wins for each target.")
                            .size(13.)
                            .color(theme::palette().muted),
                    )
                    .wrap(),
                );
            }
            let mut change = None;
            for (i, rule) in rules.iter_mut().enumerate() {
                ui.push_id(("color-rule", i), |ui| {
                    if i > 0 {
                        ui.separator();
                    }
                    if settings::filters::condition(ui, &mut rule.condition, &title, properties) {
                        change = Some((i, None));
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        if let Some(color) =
                            settings::color_button(ui, rule.color, "matching records")
                        {
                            rule.color = color;
                        }
                        let width =
                            (ui.available_width() - 2. * (dialog::ICON_BUTTON_SIZE + 4.)).max(1.);
                        if table {
                            column_picker(ui, &mut rule.column, properties, &title, width);
                        } else {
                            ui.add_sized(
                                [width, 28.],
                                Label::new(
                                    RichText::new("Entire row").color(theme::palette().muted),
                                )
                                .truncate(),
                            );
                        }
                        if dialog::icon_button(ui, Icon::ArrowUp, "Move color rule up", i > 0)
                            .clicked()
                        {
                            change = Some((i, Some(i - 1)));
                        }
                        if dialog::icon_button(
                            ui,
                            Icon::ArrowDown,
                            "Move color rule down",
                            i + 1 < count,
                        )
                        .clicked()
                        {
                            change = Some((i, Some(i + 1)));
                        }
                    });
                });
            }
            if let Some((i, destination)) = change {
                if let Some(j) = destination {
                    rules.swap(i, j);
                } else {
                    rules.remove(i);
                }
            }
            if let Some(field) = settings::add_rule(ui, "Add color rule", properties, &title) {
                rules.push(ConditionalFormat {
                    condition: settings::filters::filter_for(field, properties),
                    column: None,
                    color: ChoiceColor::Blue,
                });
            }
        });
}

fn column_picker(
    ui: &mut Ui,
    target: &mut Option<Field>,
    properties: &[Property],
    title: &str,
    width: f32,
) {
    let current = match *target {
        None => "Entire row",
        Some(Field::Title) => title,
        Some(Field::Property(id)) => properties
            .iter()
            .find(|p| p.id == id)
            .map_or("Missing property", |p| p.name.as_str()),
    };
    menu::combo("color-target")
        .width(width)
        .truncate()
        .selected_text(current)
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            menu::choose(ui, target, None, "Entire row");
            menu::choose(ui, target, Some(Field::Title), title);
            for p in properties.iter().filter(|p| !p.archived) {
                menu::choose(ui, target, Some(Field::Property(p.id)), &p.name);
            }
        })
        .response
        .accessible_name("Apply color to")
        .on_hover_text(current);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colors_respect_order_and_do_not_constrain_records_or_defaults() -> anyhow::Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let status = &db.properties[0];
        let chosen = status.options[2].id;
        let condition = Filter {
            field: Field::Property(status.id),
            op: Operator::Is,
            value: Some(Value::Select(chosen)),
        };
        let status = status.id;
        let amount = db.add_property("Amount", PropertyKind::Number);
        let id = db.add_record(&mut w.pages, "Done");
        let other = db.add_record(&mut w.pages, "Pending");
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(status, Value::Select(chosen));
        let first = ConditionalFormat {
            condition: condition.clone(),
            column: None,
            color: ChoiceColor::Green,
        };
        let second = ConditionalFormat {
            color: ChoiceColor::Pink,
            ..first.clone()
        };
        let third = ConditionalFormat {
            condition: Filter {
                field: Field::Title,
                op: Operator::Contains,
                value: Some(Value::Text("done".into())),
            },
            column: Some(Field::Property(amount)),
            color: ChoiceColor::Blue,
        };
        db.views[0].formatting = vec![first, second, third];
        let view = &db.views[0];
        let computed = ComputedValues::default();
        assert_eq!(db.rows(&w.pages, view, &computed).len(), 2);
        assert!(db.record_defaults(view).is_empty());
        let tint = |id, field| {
            color(
                view,
                &db.properties,
                &w.pages[&id],
                &db.records[&id],
                &computed,
                field,
            )
        };
        assert_eq!(tint(id, None), Some(choice_palette(ChoiceColor::Green).1));
        assert_eq!(
            tint(id, Some(Field::Property(amount))),
            Some(choice_palette(ChoiceColor::Blue).1)
        );
        assert_eq!(tint(other, None), None);
        let source = db.id;
        w.collections.insert(source, db);
        let copy = w.duplicate(source, true)?;
        let copied = &w.collections[&copy];
        let saved = &copied.views[0].formatting;
        assert_eq!(
            saved[0].condition.field,
            Field::Property(copied.properties[0].id)
        );
        assert_eq!(
            saved[0].condition.value,
            Some(Value::Select(copied.properties[0].options[2].id))
        );
        assert_eq!(
            saved[2].column,
            Some(Field::Property(copied.properties[1].id))
        );
        w.delete_property(source, status)?;
        assert_eq!(w.collections[&source].views[0].formatting.len(), 1);
        w.delete_property(source, amount)?;
        assert!(w.collections[&source].views[0].formatting.is_empty());
        w.validate()
    }
}
