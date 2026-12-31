use super::*;
use anyhow::{Context, Result, ensure};

/// The record title is always present, but has no property ID. Keep its slot
/// alongside the saved widths so other layouts can still use `View::columns`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct TableColumns {
    title_index: usize,
    title_label: Option<String>,
    title_width: Option<f32>,
    widths: BTreeMap<Id, f32>,
}

const WIDTHS: std::ops::RangeInclusive<f32> = 40.0..=4096.0;

impl View {
    pub(crate) fn remap_widths(&mut self, map: impl Fn(Id) -> Id) {
        if let Some(table) = &mut self.table {
            table.widths = table.widths.iter().map(|(&id, &w)| (map(id), w)).collect();
        }
    }

    pub fn table_fields(&self) -> Vec<Field> {
        let mut fields: Vec<_> = self.columns.iter().copied().map(Field::Property).collect();
        let index = self.table.as_ref().map_or(0, |table| table.title_index);
        fields.insert(index.min(fields.len()), Field::Title);
        fields
    }

    pub fn title_label(&self) -> &str {
        self.table
            .as_ref()
            .and_then(|t| t.title_label.as_deref())
            .unwrap_or("Name")
    }

    pub fn set_title_label(&mut self, name: String) {
        self.table.get_or_insert_default().title_label = Some(name);
    }

    pub fn column_width(&self, field: Field) -> Option<f32> {
        let table = self.table.as_ref()?;
        match field {
            Field::Title => table.title_width,
            Field::Property(id) => table.widths.get(&id).copied(),
        }
    }

    pub fn set_column_width(&mut self, field: Field, width: f32) {
        if !width.is_finite() {
            return;
        }
        let width = width.clamp(*WIDTHS.start(), *WIDTHS.end());
        match field {
            Field::Title => self.table.get_or_insert_default().title_width = Some(width),
            Field::Property(id) if self.columns.contains(&id) => {
                self.table.get_or_insert_default().widths.insert(id, width);
            }
            _ => {}
        }
    }

    pub fn reset_column_widths(&mut self) {
        if let Some(table) = &mut self.table {
            table.title_width = None;
            table.widths.clear();
        }
    }

    pub fn move_column(&mut self, field: Field, before: Option<Field>) -> bool {
        let mut fields = self.table_fields();
        if !move_before(&mut fields, field, before) {
            return false;
        }
        self.columns.clear();
        for (index, field) in fields.into_iter().enumerate() {
            match field {
                Field::Title => self.table.get_or_insert_default().title_index = index,
                Field::Property(id) => self.columns.push(id),
            }
        }
        true
    }

    pub fn hide_column(&mut self, id: Id) -> bool {
        let Some(index) = self.columns.iter().position(|&column| column == id) else {
            return false;
        };
        self.columns.remove(index);
        if let Some(table) = &mut self.table
            && index < table.title_index
        {
            table.title_index -= 1;
        }
        true
    }

    pub(super) fn validate_table_columns(&self, db: &Collection) -> Result<()> {
        if let Some(table) = &self.table {
            ensure!(
                table.title_index <= self.columns.len(),
                "Invalid title column position"
            );
            ensure!(
                table.title_width.is_none_or(|w| WIDTHS.contains(&w))
                    && table.widths.iter().all(|(id, width)| {
                        db.property(*id).is_some() && WIDTHS.contains(width)
                    }),
                "Invalid table column width or property"
            );
        }
        Ok(())
    }
}

impl Workspace {
    /// Check dependencies before touching any records. Both the source of a
    /// rollup and its target (which may belong to another database) are IDs.
    fn check_property_change(&self, id: Id, replacement: Option<PropertyKind>) -> Result<()> {
        let numeric = replacement.is_some_and(PropertyKind::is_numeric);
        let old = self
            .collections
            .values()
            .find_map(|db| db.property(id).map(|p| p.formula_kind(&db.properties)));
        let changes_kind = replacement.map(PropertyKind::as_formula_kind) != old;
        for db in self.collections.values() {
            for property in db.properties.iter().filter(|property| property.id != id) {
                let breaks_formula = changes_kind
                    && property
                        .formula
                        .as_ref()
                        .is_some_and(|formula| formula.references().contains(&id));
                let breaks_rollup = property.rollup.is_some_and(|rollup| {
                    rollup.relation == id
                        || (rollup.target == Some(id)
                            && (replacement.is_none()
                                || (!numeric && rollup.operation.requires_numeric())))
                });
                ensure!(
                    !breaks_formula && !breaks_rollup,
                    "Edit the {} “{}” in “{}” first. It depends on this property.",
                    property.kind.label().to_lowercase(),
                    property.name,
                    db.name
                );
            }
        }
        Ok(())
    }

    pub fn delete_property(&mut self, collection: Id, property: Id) -> Result<()> {
        self.check_property_change(property, None)?;
        self.unpair_relation(collection, property);
        let db = self
            .collections
            .get_mut(&collection)
            .context("Missing database")?;
        let index = db
            .properties
            .iter()
            .position(|p| p.id == property)
            .context("Missing property")?;
        let old = db.properties.remove(index);
        db.tracking.layout.order.retain(|id| *id != property);
        for cells in db.records.values_mut() {
            cells.remove(&property);
        }
        db.update_property_views(&old, None);
        Ok(())
    }

    /// Change the existing property in place. Returns the number of filled
    /// cells that couldn't be represented in the new type and were cleared.
    pub fn change_property_type(
        &mut self,
        collection: Id,
        property: Id,
        kind: PropertyKind,
        relation_target: Option<Id>,
    ) -> Result<usize> {
        let db = self
            .collections
            .get(&collection)
            .context("Missing database")?;
        let index = db
            .properties
            .iter()
            .position(|p| p.id == property)
            .context("Missing property")?;
        let old = db.properties[index].clone();
        ensure!(
            match relation_target {
                Some(id) => kind == PropertyKind::Relation && self.collections.contains_key(&id),
                None => kind != PropertyKind::Relation,
            },
            "Choose a database for the relation"
        );
        if old.kind == kind && old.relation_target == relation_target {
            return Ok(0);
        }
        self.check_property_change(property, Some(kind))?;
        self.unpair_relation(collection, property);

        // Freeze computed results before replacing the expression or rollup.
        let computed = if old.kind.is_computed() {
            ComputedValues::for_collection(self, collection, &self.hidden_pages())
        } else {
            ComputedValues::default()
        };
        let db = self.collections.get_mut(&collection).unwrap();
        let column = &mut db.properties[index];
        column.kind = kind;
        if !matches!(kind, PropertyKind::Text | PropertyKind::AiSummary) {
            column.wrap_text = false;
        }
        column.relation_target = relation_target;
        column.formula = None;
        column.rollup = None;
        if !kind.is_numeric() {
            column.currency = None;
        }
        let choices = matches!(kind, PropertyKind::Select | PropertyKind::MultiSelect);
        if !choices {
            column.options.clear();
        }

        let mut cleared = 0;
        for (&page, cells) in &mut db.records {
            let Some(value) = computed.value(cells, page, property) else {
                continue;
            };
            if let Some(converted) = convert_value(value, &old, column, &self.pages) {
                cells.insert(property, converted);
            } else {
                cleared += usize::from(value.is_filled());
                cells.remove(&property);
            }
        }
        if choices && column.options.is_empty() {
            column.options.push(Choice::new("Option 1"));
        }
        db.update_property_views(&old, Some(kind));
        if kind.is_automatic() {
            db.initialize_automatic();
        }
        Ok(cleared)
    }
}

fn convert_value(
    value: &Value,
    old: &Property,
    column: &mut Property,
    pages: &BTreeMap<Id, Page>,
) -> Option<Value> {
    use PropertyKind::*;
    let kind = column.kind;
    match (kind, value) {
        // A relationship must be explicitly established, never inferred from
        // a possibly ambiguous display name.
        (Relation | Formula | Rollup, _) => return None,
        (Number, Value::Number(_)) => return Some(value.clone()),
        (Number, Value::Checkbox(checked)) => {
            return Some(Value::Number(u8::from(*checked).into()));
        }
        (MultiSelect, Value::Select(id)) => return Some(Value::MultiSelect(vec![*id])),
        (Select, Value::MultiSelect(ids)) => {
            return match ids.as_slice() {
                [id] => Some(Value::Select(*id)),
                _ => None,
            };
        }
        _ => {}
    }
    let text = value.display_with_pages(&old.options, pages);
    match kind {
        Checkbox => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "checked" | "yes" => Some(Value::Checkbox(true)),
            "0" | "false" | "unchecked" | "no" => Some(Value::Checkbox(false)),
            _ => None,
        },
        Select | MultiSelect if !text.trim().is_empty() => {
            let id = match column.options.iter().find(|option| option.name == text) {
                Some(option) => option.id,
                None => {
                    let option = Choice::new(text);
                    let id = option.id;
                    column.options.push(option);
                    id
                }
            };
            Some(if kind == Select {
                Value::Select(id)
            } else {
                Value::MultiSelect(vec![id])
            })
        }
        _ => Value::parse(kind, &text),
    }
}

impl Collection {
    pub fn repair_formula_views(&mut self, previous: &[Property]) {
        if self.properties == previous {
            return;
        }
        for p in self
            .properties
            .iter()
            .filter(|p| p.kind == PropertyKind::Formula)
        {
            let Some(old) = previous
                .iter()
                .find(|f| f.id == p.id && f.kind == PropertyKind::Formula)
            else {
                continue;
            };
            let result = p.result_kind(&self.properties);
            if result == old.result_kind(previous) {
                continue;
            }
            for view in &mut self.views {
                view.retain_filters(|filter| {
                    filter.field != Field::Property(p.id)
                        || matches!(filter.op, Operator::IsSet | Operator::IsUnset)
                });
                if view
                    .calculations
                    .get(&p.id)
                    .is_some_and(|calc| !calc.supports(result))
                {
                    view.calculations.remove(&p.id);
                }
                if !result.is_numeric() && view.visual.measure.is_some_and(|(id, _)| id == p.id) {
                    view.visual.measure = None;
                }
                if result != PropertyKind::Date && view.visual.axis_date == Some(p.id) {
                    view.visual.axis_date = None;
                }
            }
        }
    }

    fn update_property_views(&mut self, old: &Property, replacement: Option<PropertyKind>) {
        let id = old.id;
        let old_kind = old.result_kind(&self.properties);
        let field = Field::Property(id);
        let first = |kind| {
            self.properties
                .iter()
                .find(|p| !p.archived && p.kind == kind)
                .map(|p| p.id)
        };
        let group = first(PropertyKind::Select);
        let date = first(PropertyKind::Date);
        for view in &mut self.views {
            if replacement.is_none() {
                view.hide_column(id);
                if let Some(table) = &mut view.table {
                    table.widths.remove(&id);
                }
                view.sorts.retain(|sort| sort.field != field);
                view.formatting.retain(|rule| rule.column != Some(field));
            }
            view.visual.forget(id);
            if view.section_by == Some(id) {
                view.section_by = None;
            }
            if view.subgroup_by == Some(id) {
                view.subgroup_by = None;
            }
            view.retain_filters(|filter| {
                filter.field != field
                    || replacement.is_some_and(|kind| convert_filter(filter, old_kind, kind))
            });
            if view.calculations.get(&id).is_some_and(|calculation| {
                !replacement.is_some_and(|kind| calculation.supports(kind))
            }) {
                view.calculations.remove(&id);
            }
            if let Some(orders) = &mut view.board_orders {
                orders.remove(&id);
                if orders.is_empty() {
                    view.board_orders = None;
                }
            }
            if view.group_by == Some(id) {
                view.group_by = group;
                if view.subgroup_by == group {
                    view.subgroup_by = None;
                }
            } else if view.group_by.is_none() && replacement == Some(PropertyKind::Select) {
                view.group_by = Some(id);
            }
            if view.calendar_by == Some(id) {
                view.calendar_by = date;
            } else if view.calendar_by.is_none() && replacement == Some(PropertyKind::Date) {
                view.calendar_by = Some(id);
            }
        }
    }
}

/// Retain only conditions with an equivalent operation and operand.
fn convert_filter(filter: &mut Filter, old: PropertyKind, kind: PropertyKind) -> bool {
    use PropertyKind::*;
    if matches!(filter.op, Operator::IsSet | Operator::IsUnset) {
        filter.value = None;
        return true;
    }
    if old == kind || (old.is_numeric() && kind.is_numeric()) {
        return true;
    }
    match (old, kind, filter.op) {
        (Select, MultiSelect, Operator::Is) => filter.op = Operator::Contains,
        (Select, MultiSelect, Operator::IsNot) => filter.op = Operator::DoesNotContain,
        (MultiSelect, Select, Operator::Contains | Operator::DoesNotContain) => {
            if !matches!(filter.value, None | Some(Value::Select(_))) {
                return false;
            }
            filter.op = if filter.op == Operator::Contains {
                Operator::Is
            } else {
                Operator::IsNot
            };
        }
        (Text, Url, _) | (Url, Text, _) => {
            if let Some(Value::Url(text) | Value::Text(text)) = filter.value.take() {
                filter.value = Some(if kind == Text {
                    Value::Text(text)
                } else {
                    Value::Url(text)
                });
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::computed::RollupOperation, storage::Store};

    #[test]
    fn changing_formula_output_repairs_nested_rules_and_protects_typed_inputs() -> Result<()> {
        let mut db = Collection::new("Customers");
        let name = db.add_property("City", PropertyKind::Text);
        let formula = db.add_property("Label", PropertyKind::Formula);
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("length([City])", |_| Ok(name)).unwrap());
        let id = db.id;
        db.views[0].groups.push(FilterGroup {
            mode: FilterMode::Any,
            groups: vec![],
            filters: vec![Filter {
                field: Field::Property(formula),
                op: Operator::Greater,
                value: Some(Value::Number(1.0)),
            }],
        });
        db.views[0].calculations.insert(formula, Calculation::Sum);
        let mut w = Workspace::default();
        w.collections.insert(id, db);
        assert!(
            w.change_property_type(id, name, PropertyKind::Number, None)
                .is_err()
        );
        let db = w.collections.get_mut(&id).unwrap();
        let before = db.properties.clone();
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("upper([City])", |_| Ok(name)).unwrap());
        db.repair_formula_views(&before);
        assert!(db.views[0].groups.is_empty());
        assert!(db.views[0].calculations.is_empty());
        w.validate()
    }

    #[test]
    fn table_edits_round_trip_per_view_and_undo_through_sqlite() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("columns.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut before = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let status = db.properties[0].id;
        let page = db.add_record(&mut before.pages, "Book tickets");
        db.add_view("Plan", Layout::Table);
        before.collections.insert(id, db);
        store.save(&empty, &before, None)?;

        let mut edited = before.clone();
        let db = edited.collections.get_mut(&id).unwrap();
        let amount = db.add_property("Cost", PropertyKind::Text);
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(amount, Value::Text("24".into()));
        db.properties.last_mut().unwrap().name = "Amount".into();
        let view = &mut db.views[0];
        let cost = Field::Property(amount);
        let stage = Field::Property(status);
        view.set_title_label(String::new());
        assert_eq!(view.title_label(), "");
        view.set_title_label("Task".into());
        view.set_column_width(Field::Title, 328.5);
        view.set_column_width(cost, 170.0);
        assert!(view.move_column(cost, Some(Field::Title)));
        assert!(!view.move_column(cost, Some(cost)));
        assert!(view.move_column(Field::Title, None));
        assert!(view.move_column(stage, Some(cost)));
        assert_eq!(view.table_fields(), [stage, cost, Field::Title]);
        assert!(view.hide_column(status));
        assert_eq!(view.table_fields(), [cost, Field::Title]);
        assert_eq!(db.views[2].table_fields(), [Field::Title, stage, cost]);
        assert_eq!(db.views[2].title_label(), "Name");
        assert_eq!(db.views[2].column_width(cost), None);
        assert_eq!(
            edited.change_property_type(id, amount, PropertyKind::Number, None)?,
            0
        );
        store.save(&before, &edited, Some(page))?;
        drop(store);
        let (mut store, mut reopened, _) = Store::open(&path)?;
        assert_eq!(reopened, edited);
        let view = &mut reopened.collections.get_mut(&id).unwrap().views[0];
        assert_eq!(view.column_width(cost), Some(170.0));
        assert_eq!(view.column_width(Field::Title), Some(328.5));
        view.reset_column_widths();
        assert_eq!(view.column_width(cost), None);
        assert_eq!(view.column_width(Field::Title), None);
        assert_eq!(view.title_label(), "Task");
        assert_eq!(view.table_fields(), [cost, Field::Title]);
        reopened.delete_property(id, amount)?;
        store.save(&edited, &reopened, None)?;
        assert_eq!(Store::open(&path)?.1, reopened);
        store.save(&reopened, &edited, Some(page))?;
        assert_eq!(Store::open(&path)?.1, edited);
        Ok(())
    }

    #[test]
    fn invalid_stored_widths_and_positions_are_rejected() {
        let mut db = Collection::new("Projects");
        let mut view = db.views.remove(0);
        view.set_column_width(Field::Title, f32::NAN);
        assert_eq!(view.column_width(Field::Title), None);
        view.table.get_or_insert_default().title_width = Some(f32::INFINITY);
        assert!(view.validate_table_columns(&db).is_err());
        view.reset_column_widths();
        view.table.as_mut().unwrap().widths.insert(new_id(), 100.);
        assert!(view.validate_table_columns(&db).is_err());
        view.reset_column_widths();
        view.table.as_mut().unwrap().title_index = usize::MAX;
        assert!(view.validate_table_columns(&db).is_err());
    }

    #[test]
    fn changing_selects_and_deleting_columns_repairs_all_views() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let status = db.properties[0].id;
        let field = Field::Property(status);
        let choice = db.properties[0].options[1].id;
        let page = db.add_record(&mut w.pages, "Design");
        let deadline = db.add_property("Deadline", PropertyKind::Date);
        let start = db.add_property("Start", PropertyKind::Date);
        let owner = db.add_property("Owner", PropertyKind::Select);
        db.add_view("Calendar", Layout::Calendar);
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(status, Value::Select(choice));
        db.views[1].set_manual_order(true);
        for view in &mut db.views {
            view.set_column_width(field, 125.);
            view.filters.push(Filter {
                field,
                op: Operator::Is,
                value: Some(Value::Select(choice)),
            });
            view.sorts.push(Sort {
                field,
                descending: true,
            });
            view.calculations.insert(status, Calculation::CountFilled);
        }
        w.collections.insert(id, db);
        w.validate()?;
        assert_eq!(
            w.change_property_type(id, status, PropertyKind::MultiSelect, None)?,
            0
        );
        w.validate()?;
        let db = &w.collections[&id];
        assert_eq!(db.records[&page][&status], Value::MultiSelect(vec![choice]));
        for view in &db.views {
            assert_eq!(view.group_by, Some(owner));
            assert_eq!(view.filters[0].op, Operator::Contains);
            assert_eq!(view.column_width(field), Some(125.));
            assert!(view.board_orders.is_none());
        }
        w.change_property_type(id, status, PropertyKind::Select, None)?;
        assert_eq!(
            w.collections[&id].records[&page][&status],
            Value::Select(choice)
        );
        w.delete_property(id, status)?;
        w.delete_property(id, deadline)?;
        w.validate()?;
        let db = &w.collections[&id];
        assert!(db.records[&page].is_empty());
        assert!(db.property(status).is_none());
        for view in &db.views {
            assert_eq!(view.calendar_by, Some(start));
            assert!(view.filters.is_empty());
            assert!(view.sorts.iter().all(|sort| sort.field != field));
            assert!(!view.calculations.contains_key(&status));
            assert_eq!(view.column_width(field), None);
        }
        Ok(())
    }

    #[test]
    fn only_unconvertible_values_are_cleared_and_counted() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Items");
        let id = db.id;
        let price = db.add_property("Price", PropertyKind::Text);
        let mut rows = vec![];
        for value in ["12.50", "invalid", "", "NaN", "0"] {
            let page = db.add_record(&mut w.pages, "Item");
            db.records
                .get_mut(&page)
                .unwrap()
                .insert(price, Value::Text(value.into()));
            rows.push(page);
        }
        w.collections.insert(id, db);
        assert_eq!(
            w.change_property_type(id, price, PropertyKind::Number, None)?,
            2
        );
        w.validate()?;
        let db = &w.collections[&id];
        assert_eq!(db.records[&rows[0]][&price], Value::Number(12.5));
        assert_eq!(db.records[&rows[4]][&price], Value::Number(0.0));
        for row in &rows[1..4] {
            assert!(!db.records[row].contains_key(&price));
        }
        assert_eq!(
            w.change_property_type(id, price, PropertyKind::Formula, None)?,
            2
        );
        w.validate()?;
        assert!(
            w.collections[&id]
                .records
                .values()
                .all(|cells| !cells.contains_key(&price))
        );
        Ok(())
    }

    #[test]
    fn dependent_formulas_and_remote_rollups_are_protected_before_mutation() -> Result<()> {
        let mut w = Workspace::default();
        let mut items = Collection::new("Items");
        let source = items.id;
        let price = items.add_property("Price", PropertyKind::Number);
        let row = items.add_record(&mut w.pages, "Lens");
        items
            .records
            .get_mut(&row)
            .unwrap()
            .insert(price, Value::Number(20.));
        let cost = items.add_property("Cost", PropertyKind::Formula);
        items.properties.last_mut().unwrap().formula =
            Some(Formula::parse("[Price] * 2", |_| Ok(price)).unwrap());
        let mut orders = Collection::new("Orders");
        let id = orders.id;
        let order = orders.add_record(&mut w.pages, "Camera kit");
        let relation = orders.add_relation("Items", source);
        orders
            .records
            .get_mut(&order)
            .unwrap()
            .insert(relation, Value::Relation(vec![row]));
        let total = orders.add_property("Total", PropertyKind::Rollup);
        orders.properties.last_mut().unwrap().rollup = Some(Rollup {
            relation,
            target: Some(cost),
            operation: RollupOperation::Sum,
        });
        w.collections.insert(source, items);
        w.collections.insert(id, orders);
        w.validate()?;
        let before = w.clone();
        for (db, prop, dependent) in [
            (source, price, "Cost"),
            (source, cost, "Total"),
            (id, relation, "Total"),
        ] {
            let err = w.delete_property(db, prop).unwrap_err();
            assert!(err.to_string().contains(dependent));
            assert!(
                w.change_property_type(db, prop, PropertyKind::Text, None)
                    .is_err()
            );
        }
        assert!(
            w.change_property_type(id, relation, PropertyKind::Relation, Some(new_id()))
                .is_err()
        );
        assert_eq!(w, before);

        // Numeric dependency stays valid when freezing the formula result.
        w.change_property_type(source, cost, PropertyKind::Number, None)?;
        assert_eq!(
            w.collections[&source].records[&row][&cost],
            Value::Number(40.)
        );
        w.delete_property(source, price)?;
        w.change_property_type(id, total, PropertyKind::Number, None)?;
        assert_eq!(
            w.collections[&id].records[&order][&total],
            Value::Number(40.)
        );
        w.change_property_type(id, relation, PropertyKind::Text, None)?;
        assert_eq!(
            w.collections[&id].records[&order][&relation],
            Value::Text("Lens".into())
        );
        w.delete_property(source, cost)?;
        w.validate()
    }
}
