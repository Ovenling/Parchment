use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::model::{Id, Workspace};

use super::{Collection, Field, Property, PropertyKind, Value, View};

const MAX_DEPENDENCY_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollup {
    pub relation: Id,
    pub target: Option<Id>,
    pub operation: RollupOperation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RollupOperation {
    CountLinked,
    CountFilled,
    Sum,
    Average,
    Min,
    Max,
}

impl RollupOperation {
    pub const ALL: [Self; 6] = [
        Self::CountLinked,
        Self::CountFilled,
        Self::Sum,
        Self::Average,
        Self::Min,
        Self::Max,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CountLinked => "Count linked",
            Self::CountFilled => "Count filled",
            Self::Sum => "Sum",
            Self::Average => "Average",
            Self::Min => "Minimum",
            Self::Max => "Maximum",
        }
    }

    pub fn requires_numeric(self) -> bool {
        matches!(self, Self::Sum | Self::Average | Self::Min | Self::Max)
    }

    pub fn requires_target(self) -> bool {
        self != Self::CountLinked
    }

    fn summarize(self, numbers: &[f64]) -> Evaluation {
        let value = match self {
            Self::Sum => Some(numbers.iter().fold(0.0, |total, number| total + number)),
            Self::Average if numbers.is_empty() => None,
            Self::Average => {
                // Scale before summing so a finite average is possible when the sum overflows.
                let scale = numbers.iter().fold(0.0_f64, |scale, n| scale.max(n.abs()));
                if scale == 0.0 {
                    Some(0.0)
                } else {
                    let scaled: f64 = numbers.iter().map(|n| n / scale).sum();
                    Some((scaled / numbers.len() as f64) * scale)
                }
            }
            Self::Min => numbers.iter().copied().reduce(f64::min),
            Self::Max => numbers.iter().copied().reduce(f64::max),
            Self::CountLinked | Self::CountFilled => unreachable!(),
        };
        if value.is_some_and(|number| !number.is_finite()) {
            return Err(EvaluationError::failed(
                "Rollup result exceeds the numeric range",
            ));
        }
        Ok(value.map(Value::Number))
    }
}

#[derive(Default)]
pub struct ComputedValues {
    results: BTreeMap<(Id, Id), Result<Option<Value>, String>>,
    // Only retained views need invalidation. Record IDs are workspace-unique.
    dependents: Option<BTreeMap<Key, BTreeSet<Key>>>,
}

impl ComputedValues {
    pub fn for_collection(workspace: &Workspace, collection: Id, hidden: &BTreeSet<Id>) -> Self {
        let Some(collection) = workspace.collections.get(&collection) else {
            return Self::default();
        };
        let mut values = Self::default();
        values.populate(
            workspace,
            collection,
            hidden,
            collection.records.keys().copied(),
            |_| true,
        );
        values
    }

    pub fn for_record(
        workspace: &Workspace,
        collection: Id,
        page: Id,
        hidden: &BTreeSet<Id>,
    ) -> Self {
        let Some(collection) = workspace
            .collections
            .get(&collection)
            .filter(|db| db.records.contains_key(&page))
        else {
            return Self::default();
        };
        let mut values = Self::default();
        values.populate(workspace, collection, hidden, std::iter::once(page), |_| {
            true
        });
        values
    }

    /// Evaluate only fields which determine the view's row set, ordering
    /// or totals. A board also needs the occupied lines to size its cards.
    /// Other display values can wait for the scroll viewport.
    pub fn for_view_query(
        workspace: &Workspace,
        collection: &Collection,
        hidden: &BTreeSet<Id>,
        view: &View,
        searching: bool,
    ) -> Self {
        let mut values = Self::default();
        values.populate_query(
            workspace,
            collection,
            hidden,
            view,
            searching,
            collection.records.keys().copied(),
        );
        values
    }

    /// A retained view records which rows read each linked record, including
    /// nested rollups. Ordinary one-shot calculations pay no indexing cost.
    pub fn for_cached_view(
        workspace: &Workspace,
        collection: &Collection,
        hidden: &BTreeSet<Id>,
        view: &View,
        searching: bool,
    ) -> Self {
        let mut values = Self {
            dependents: Some(BTreeMap::new()),
            ..Default::default()
        };
        values.populate_query(
            workspace,
            collection,
            hidden,
            view,
            searching,
            collection.records.keys().copied(),
        );
        values
    }

    /// Refresh a retained view after edits which preserve the schema, record
    /// set, titles and visibility. Changes are (database, record, property)
    /// triples. Return the affected row IDs and field IDs in this collection.
    pub fn refresh_rows(
        &mut self,
        workspace: &Workspace,
        collection: &Collection,
        hidden: &BTreeSet<Id>,
        view: &View,
        searching: bool,
        changes: &BTreeSet<Key>,
    ) -> (BTreeSet<Id>, BTreeSet<Id>) {
        let mut affected = BTreeSet::new();
        let mut fields = BTreeSet::new();
        let Some(deps) = self.dependents.as_mut() else {
            // A one-shot query has no dependency graph yet.
            *self = Self::for_cached_view(workspace, collection, hidden, view, searching);
            return (
                collection
                    .records
                    .keys()
                    .copied()
                    .filter(|id| !hidden.contains(id))
                    .collect(),
                collection.properties.iter().map(|p| p.id).collect(),
            );
        };
        // When a relation changes, forget its former targets. The next
        // evaluation records its current links. This bounds the graph even
        // after repeated reassignments within one long-lived view.
        if changes.iter().any(|&(db, _, prop)| {
            workspace.collections[&db]
                .property(prop)
                .is_some_and(|p| p.kind == PropertyKind::Relation)
        }) {
            deps.retain(|_, users| {
                users.retain(|&(db, row, field)| {
                    !workspace.collections[&db]
                        .property(field)
                        .and_then(|p| p.rollup)
                        .is_some_and(|r| changes.contains(&(db, row, r.relation)))
                });
                !users.is_empty()
            });
        }
        let mut pending: Vec<_> = changes.iter().copied().collect();
        let mut seen = BTreeSet::new();
        // Formula inputs and local rollup columns are shared by all records.
        // Only links between different records need a retained reverse index.
        let mut local = BTreeMap::new();
        while let Some(key @ (db, row, field)) = pending.pop() {
            if !seen.insert(key) {
                continue;
            }
            if let Some(users) = deps.remove(&key) {
                pending.extend(users);
            }
            let consumers = local.entry((db, field)).or_insert_with(|| {
                workspace.collections[&db]
                    .properties
                    .iter()
                    .filter(|p| {
                        p.formula
                            .as_ref()
                            .is_some_and(|f| f.references().contains(&field))
                            || p.rollup.is_some_and(|r| r.relation == field)
                    })
                    .map(|p| p.id)
                    .collect::<Vec<_>>()
            });
            pending.extend(consumers.iter().map(|&p| (db, row, p)));
            if db == collection.id && !hidden.contains(&row) {
                affected.insert(row);
                fields.insert(field);
                self.results.remove(&(row, field));
            }
        }
        if !affected.is_empty() {
            self.populate_query(
                workspace,
                collection,
                hidden,
                view,
                searching,
                affected.iter().copied(),
            );
        }
        (affected, fields)
    }

    fn populate_query(
        &mut self,
        workspace: &Workspace,
        collection: &Collection,
        hidden: &BTreeSet<Id>,
        view: &View,
        searching: bool,
        rows: impl Iterator<Item = Id> + Clone,
    ) {
        let all = self.dependents.is_some()
            && !matches!(
                view.layout,
                super::Layout::Table
                    | super::Layout::List
                    | super::Layout::Gallery
                    | super::Layout::Board
            );
        self.populate(
            workspace,
            collection,
            hidden,
            rows.filter(|id| !hidden.contains(id)),
            |p| {
                let field = Field::Property(p.id);
                all || (searching && !p.archived)
                    || view.sorts.iter().any(|sort| sort.field == field)
                    || view
                        .configured_filters()
                        .any(|filter| filter.field == field)
                    || (match view.layout {
                        super::Layout::Board => !p.archived,
                        super::Layout::Table => view.calculations.contains_key(&p.id),
                        _ => false,
                    } && view.columns.contains(&p.id))
            },
        );
    }

    /// Reuse results only within one immutable render snapshot. Dependencies
    /// (including hidden formula inputs and cross-database rollups) are still
    /// traversed by the evaluator, irrespective of the visible columns.
    pub fn populate(
        &mut self,
        workspace: &Workspace,
        collection: &Collection,
        hidden: &BTreeSet<Id>,
        rows: impl Iterator<Item = Id> + Clone,
        include: impl Fn(&Property) -> bool,
    ) {
        let mut evaluator = Evaluator {
            workspace,
            hidden,
            results: BTreeMap::new(),
            active: BTreeSet::new(),
            dependency_heights: Vec::new(),
            kinds: BTreeMap::new(),
            dependents: self.dependents.as_mut(),
        };
        for property in collection
            .properties
            .iter()
            .filter(|p| p.kind.is_computed() && include(p))
        {
            for page in rows.clone() {
                self.results.entry((page, property.id)).or_insert_with(|| {
                    evaluator
                        .evaluate(collection, page, property)
                        .map_err(|error| error.message().to_owned())
                });
            }
        }
    }

    pub fn value<'a>(
        &'a self,
        cells: &'a BTreeMap<Id, Value>,
        page: Id,
        property: Id,
    ) -> Option<&'a Value> {
        match self.results.get(&(page, property)) {
            Some(Ok(value)) => value.as_ref(),
            Some(Err(_)) => None,
            None => cells.get(&property),
        }
    }

    pub fn error(&self, page: Id, property: Id) -> Option<&str> {
        self.results
            .get(&(page, property))?
            .as_ref()
            .err()
            .map(String::as_str)
    }
}

fn related_collection<'a>(
    workspace: &'a Workspace,
    collection: &Collection,
    relation: Id,
) -> Option<&'a Collection> {
    let relation = collection.property(relation)?;
    if relation.kind != PropertyKind::Relation {
        return None;
    }
    workspace.collections.get(&relation.relation_target?)
}

pub(super) fn validate_property(
    workspace: &Workspace,
    collection: &Collection,
    property: &Property,
) -> Result<()> {
    if let Some(formula) = &property.formula {
        ensure!(
            property.kind == PropertyKind::Formula,
            "Unexpected formula configuration"
        );
        formula.validate().map_err(anyhow::Error::msg)?;
        for id in formula.references() {
            ensure!(
                collection.property(id).is_some(),
                "Formula references a missing property"
            );
        }
    }
    if let Some(rollup) = property.rollup {
        ensure!(
            property.kind == PropertyKind::Rollup,
            "Unexpected rollup configuration"
        );
        let related = related_collection(workspace, collection, rollup.relation)
            .context("Rollup requires a relation to a database")?;
        if rollup.operation.requires_target() {
            let target = rollup
                .target
                .and_then(|id| related.property(id))
                .context("Rollup references a missing property in the related database")?;
            ensure!(
                !rollup.operation.requires_numeric() || target.kind.is_numeric(),
                "Rollup requires a numeric property"
            );
        } else {
            ensure!(
                rollup.target.is_none(),
                "Count linked does not take a property"
            );
        }
    }
    Ok(())
}

#[derive(Clone)]
enum EvaluationError {
    DepthLimit,
    CircularReference,
    Failed(String),
}

impl EvaluationError {
    fn failed(message: &str) -> Self {
        Self::Failed(message.to_owned())
    }

    fn message(&self) -> &str {
        match self {
            Self::DepthLimit => "Computed properties are nested too deeply",
            Self::CircularReference => "Circular computed property reference",
            Self::Failed(message) => message,
        }
    }
}

type Key = (Id, Id, Id);
type Evaluation = Result<Option<Value>, EvaluationError>;

struct Evaluator<'a> {
    dependents: Option<&'a mut BTreeMap<Key, BTreeSet<Key>>>,
    workspace: &'a Workspace,
    hidden: &'a BTreeSet<Id>,
    results: BTreeMap<Key, (Evaluation, usize)>,
    active: BTreeSet<Key>,
    dependency_heights: Vec<usize>,
    kinds: BTreeMap<(Id, Id), PropertyKind>,
}

impl Evaluator<'_> {
    fn evaluate(&mut self, collection: &Collection, page: Id, property: &Property) -> Evaluation {
        if !property.kind.is_computed() {
            let Some(value) = collection
                .records
                .get(&page)
                .and_then(|cells| cells.get(&property.id))
            else {
                return Ok(None);
            };
            // A formula returns a scalar. Expose choices, files and links by
            // their display text, and timed events by their start date.
            return match value {
                Value::Number(n) if !n.is_finite() => Err(EvaluationError::failed(
                    "Referenced value is not a finite number",
                )),
                Value::Number(_) | Value::Checkbox(_) | Value::Text(_) | Value::Date(_) => {
                    Ok(Some(value.clone()))
                }
                Value::Schedule(_) => Ok(value.date().map(Value::Date)),
                _ => Ok(Some(Value::Text(
                    value.display_with_pages(&property.options, &self.workspace.pages),
                ))),
            };
        }
        let key = (collection.id, page, property.id);
        if self.active.contains(&key) {
            return Err(EvaluationError::CircularReference);
        }
        let remaining_depth = MAX_DEPENDENCY_DEPTH - self.dependency_heights.len();
        if remaining_depth == 0 {
            return Err(EvaluationError::DepthLimit);
        }
        if let Some((result, height)) = self.results.get(&key).cloned() {
            if height > remaining_depth {
                return Err(EvaluationError::DepthLimit);
            }
            self.include_child_height(height);
            return result;
        }
        self.active.insert(key);
        self.dependency_heights.push(1);
        let result = match property.kind {
            PropertyKind::Formula => self.formula(collection, page, property),
            PropertyKind::Rollup => match property.rollup {
                Some(rollup) => self.rollup(collection, page, property.id, rollup),
                None => Ok(None),
            },
            _ => unreachable!(),
        };
        let height = self.dependency_heights.pop().unwrap();
        self.active.remove(&key);
        // These errors depend on the active path and may differ on a later visit.
        if !matches!(
            result,
            Err(EvaluationError::DepthLimit | EvaluationError::CircularReference)
        ) {
            self.results.insert(key, (result.clone(), height));
            self.include_child_height(height);
        }
        result
    }

    fn include_child_height(&mut self, child_height: usize) {
        if let Some(height) = self.dependency_heights.last_mut() {
            *height = (*height).max(child_height + 1);
        }
    }

    fn formula(&mut self, collection: &Collection, page: Id, property: &Property) -> Evaluation {
        let Some(formula) = &property.formula else {
            return Ok(None);
        };
        let mut dependency_error = None;
        let title = self
            .workspace
            .pages
            .get(&page)
            .map_or("", |p| p.title.as_str());
        let result = formula.evaluate_typed(title, |id| {
            let property = collection
                .property(id)
                .ok_or_else(|| "Referenced property is missing".to_owned())?;
            self.evaluate(collection, page, property).map_err(|error| {
                let message = error.message().to_owned();
                dependency_error = Some(error);
                message
            })
        });
        if let Some(error) = dependency_error {
            return Err(error);
        }
        let value = result.map_err(EvaluationError::Failed)?;
        let kind = self
            .kinds
            .entry((collection.id, property.id))
            .or_insert_with(|| property.formula_kind(&collection.properties));
        match value {
            Some(value) if *kind == PropertyKind::Text && !matches!(value, Value::Text(_)) => {
                Ok(Some(Value::Text(value.display(&[]))))
            }
            other => Ok(other),
        }
    }

    fn rollup(
        &mut self,
        collection: &Collection,
        page: Id,
        field: Id,
        rollup: Rollup,
    ) -> Evaluation {
        let workspace = self.workspace;
        let related = related_collection(workspace, collection, rollup.relation)
            .ok_or_else(|| EvaluationError::failed("Related database is missing"))?;
        let links = match collection
            .records
            .get(&page)
            .and_then(|cells| cells.get(&rollup.relation))
        {
            Some(Value::Relation(ids)) => ids.as_slice(),
            None => &[],
            _ => return Err(EvaluationError::failed("Rollup requires a relation")),
        };
        if let Some(deps) = &mut self.dependents
            && let Some(source) = rollup.target
        {
            for &target in links {
                deps.entry((related.id, target, source))
                    .or_default()
                    .insert((collection.id, page, field));
            }
        }
        let hidden = self.hidden;
        let mut live_links = links.iter().filter(|id| !hidden.contains(*id)).map(|id| {
            related
                .records
                .get(id)
                .map(|cells| (*id, cells))
                .ok_or_else(|| EvaluationError::failed("Related record is missing"))
        });
        if rollup.operation == RollupOperation::CountLinked {
            let count = live_links.try_fold(0.0, |count, record| record.map(|_| count + 1.0))?;
            return Ok(Some(Value::Number(count)));
        }

        let property = rollup
            .target
            .and_then(|id| related.property(id))
            .ok_or_else(|| EvaluationError::failed("Related property is missing"))?;
        if rollup.operation == RollupOperation::CountFilled {
            let mut count = 0;
            for record in live_links {
                let (id, cells) = record?;
                let filled = if property.kind.is_computed() {
                    self.evaluate(related, id, property)?
                        .as_ref()
                        .is_some_and(Value::is_filled)
                } else {
                    cells.get(&property.id).is_some_and(Value::is_filled)
                };
                count += filled as usize;
            }
            return Ok(Some(Value::Number(count as f64)));
        }

        let mut numbers = Vec::new();
        for record in live_links {
            let (id, _) = record?;
            match self.evaluate(related, id, property)? {
                Some(Value::Number(number)) => numbers.push(number),
                None => {}
                _ => return Err(EvaluationError::failed("Rollup requires a numeric result")),
            }
        }
        rollup.operation.summarize(&numbers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::formula::Formula;

    #[test]
    fn table_queries_evaluate_visible_and_hidden_dependencies_without_stale_results() {
        use crate::database::{Filter, Operator, Sort};
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Items");
        let collection = db.id;
        let row = db.add_record(&mut workspace.pages, "First");
        let cost = db.add_property("Price", PropertyKind::Number);
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(cost, Value::Number(5.));
        let derived = db.add_property("Double", PropertyKind::Formula);
        property_mut(&mut db, derived).formula =
            Some(Formula::parse("[Price]*2", |_| Ok(cost)).unwrap());
        let mut view = db.views[0].clone();
        view.columns.clear();
        workspace.collections.insert(collection, db);
        let hidden = workspace.hidden_pages();
        let query = |workspace: &Workspace, view: &View, search| {
            let db = &workspace.collections[&collection];
            let computed = ComputedValues::for_view_query(workspace, db, &hidden, view, search);
            computed.value(&db.records[&row], row, derived).cloned()
        };
        assert_eq!(query(&workspace, &view, false), None);
        assert_eq!(query(&workspace, &view, true), Some(Value::Number(10.)));
        view.filters.push(Filter {
            field: Field::Property(derived),
            op: Operator::IsSet,
            value: None,
        });
        assert_eq!(query(&workspace, &view, false), Some(Value::Number(10.)));
        view.filters.clear();
        view.sorts.push(Sort {
            field: Field::Property(derived),
            descending: true,
        });
        workspace
            .collections
            .get_mut(&collection)
            .unwrap()
            .records
            .get_mut(&row)
            .unwrap()
            .insert(cost, Value::Number(7.));
        assert_eq!(query(&workspace, &view, false), Some(Value::Number(14.)));
    }

    fn property_mut(collection: &mut Collection, id: Id) -> &mut Property {
        collection
            .properties
            .iter_mut()
            .find(|p| p.id == id)
            .unwrap()
    }

    fn add_rollup(
        collection: &mut Collection,
        name: &str,
        relation: Id,
        target: Option<Id>,
        operation: RollupOperation,
    ) -> Id {
        let id = collection.add_property(name, PropertyKind::Rollup);
        property_mut(collection, id).rollup = Some(Rollup {
            relation,
            target,
            operation,
        });
        id
    }

    #[test]
    fn typed_formula_dependencies_keep_identifiers_and_skip_unselected_cycles() {
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Café");
        let id = db.id;
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        let active = db.add_property("Active", PropertyKind::Checkbox);
        let due = db.add_property("Due", PropertyKind::Date);
        let memo = db.add_property("Memo", PropertyKind::Text);
        let state = db.add_property("Ready", PropertyKind::Formula);
        let info = db.add_property("Info", PropertyKind::Formula);
        let next = db.add_property("Next", PropertyKind::Formula);
        let page = db.add_record(&mut workspace.pages, "Tea");
        let cells = db.records.get_mut(&page).unwrap();
        cells.insert(status, Value::Select(done));
        cells.insert(active, Value::Checkbox(true));
        cells.insert(
            due,
            Value::Date(chrono::NaiveDate::from_ymd_opt(2024, 2, 28).unwrap()),
        );
        cells.insert(memo, Value::Text("mint".into()));
        for (field, expr) in [
            (state, r#"[Active] && [Status] == "Done""#),
            (info, r#"if([Ready], concat(title(), " ", [Memo]), [Info])"#),
            (next, r#"dateAdd([Due], 1)"#),
        ] {
            let formula = Formula::parse(expr, |name| {
                db.properties
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| p.id)
                    .ok_or_else(|| name.to_owned())
            })
            .unwrap();
            property_mut(&mut db, field).formula = Some(formula);
        }
        property_mut(&mut db, memo).name = "Details".into();
        workspace.collections.insert(id, db);
        workspace.validate().unwrap();
        let db = &workspace.collections[&id];
        let computed = ComputedValues::for_collection(&workspace, id, &workspace.hidden_pages());
        for (field, kind, value) in [
            (state, PropertyKind::Checkbox, Value::Checkbox(true)),
            (info, PropertyKind::Text, Value::Text("Tea mint".into())),
            (
                next,
                PropertyKind::Date,
                Value::Date(chrono::NaiveDate::from_ymd_opt(2024, 2, 29).unwrap()),
            ),
        ] {
            assert_eq!(
                db.property(field).unwrap().result_kind(&db.properties),
                kind
            );
            assert_eq!(
                computed.value(&db.records[&page], page, field),
                Some(&value)
            );
        }
        workspace
            .collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&page)
            .unwrap()
            .remove(&active);
        let computed = ComputedValues::for_record(&workspace, id, page, &workspace.hidden_pages());
        assert_eq!(
            computed.error(page, info),
            Some("Circular computed property reference")
        );
    }

    #[test]
    fn mixed_results_sort_as_text_and_blank_branches_keep_numeric_types() {
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Travel");
        let id = db.id;
        let field = db.add_property("Label", PropertyKind::Formula);
        let child = db.add_property("Forward", PropertyKind::Formula);
        let cost = db.add_property("Cost", PropertyKind::Formula);
        let a = db.add_record(&mut workspace.pages, "Pass");
        let b = db.add_record(&mut workspace.pages, "Ticket");
        property_mut(&mut db, field).formula = Some(
            Formula::parse(r#"if(title() == "Pass", "Free", 5)"#, |_| unreachable!()).unwrap(),
        );
        property_mut(&mut db, child).formula =
            Some(Formula::parse("[Label]", |_| Ok(field)).unwrap());
        property_mut(&mut db, cost).formula =
            Some(Formula::parse(r#"if(title() == "Pass", blank, 5)"#, |_| unreachable!()).unwrap());
        workspace.collections.insert(id, db);
        let db = &workspace.collections[&id];
        let computed = ComputedValues::for_collection(&workspace, id, &workspace.hidden_pages());
        for p in [field, child] {
            assert_eq!(
                db.property(p).unwrap().result_kind(&db.properties),
                PropertyKind::Text
            );
            assert_eq!(
                computed.value(&db.records[&a], a, p),
                Some(&Value::Text("Free".into()))
            );
            assert_eq!(
                computed.value(&db.records[&b], b, p),
                Some(&Value::Text("5".into()))
            );
        }
        assert_eq!(
            db.property(cost).unwrap().result_kind(&db.properties),
            PropertyKind::Number
        );
        assert_eq!(computed.value(&db.records[&a], a, cost), None);
        assert_eq!(
            computed.value(&db.records[&b], b, cost),
            Some(&Value::Number(5.0))
        );
    }

    #[test]
    fn rolls_up_computed_values_across_databases_and_skips_hidden_records() {
        let mut workspace = Workspace::default();
        let mut tasks = Collection::new("Tasks");
        let mut projects = Collection::new("Projects");
        let estimate = tasks.add_property("Estimate", PropertyKind::Number);
        let adjusted = tasks.add_property("Adjusted", PropertyKind::Formula);
        property_mut(&mut tasks, adjusted).formula =
            Some(Formula::parse("[Estimate] * 2", |_| Ok(estimate)).unwrap());
        let ready = tasks.add_record(&mut workspace.pages, "Ready");
        let blank = tasks.add_record(&mut workspace.pages, "Blank");
        let hidden_parent = workspace.add_page("Hidden parent", None);
        let hidden = tasks.add_record(&mut workspace.pages, "Hidden");
        workspace.pages.get_mut(&hidden_parent).unwrap().trashed = true;
        workspace.pages.get_mut(&hidden).unwrap().parent = Some(hidden_parent);
        for (page, value) in [(ready, 3.0), (hidden, 99.0)] {
            tasks
                .records
                .get_mut(&page)
                .unwrap()
                .insert(estimate, Value::Number(value));
        }

        let project = projects.add_record(&mut workspace.pages, "Release");
        let relation = projects.add_relation("Tasks", tasks.id);
        projects
            .records
            .get_mut(&project)
            .unwrap()
            .insert(relation, Value::Relation(vec![ready, blank, hidden]));
        let linked = add_rollup(
            &mut projects,
            "Linked",
            relation,
            None,
            RollupOperation::CountLinked,
        );
        let filled = add_rollup(
            &mut projects,
            "Filled",
            relation,
            Some(adjusted),
            RollupOperation::CountFilled,
        );
        let total = add_rollup(
            &mut projects,
            "Total",
            relation,
            Some(adjusted),
            RollupOperation::Sum,
        );
        let final_estimate = projects.add_property("Final", PropertyKind::Formula);
        property_mut(&mut projects, final_estimate).formula =
            Some(Formula::parse("[Total] + 1", |_| Ok(total)).unwrap());
        let projects_id = projects.id;
        workspace.collections.insert(projects_id, projects);
        workspace.collections.insert(tasks.id, tasks);
        assert!(workspace.validate().is_ok());

        let values =
            ComputedValues::for_collection(&workspace, projects_id, &workspace.hidden_pages());
        let cells = &workspace.collections[&projects_id].records[&project];
        for (property, expected) in [
            (linked, 2.0),
            (filled, 1.0),
            (total, 6.0),
            (final_estimate, 7.0),
        ] {
            assert_eq!(
                values.value(cells, project, property),
                Some(&Value::Number(expected))
            );
        }
    }

    #[test]
    fn cross_database_cycles_surface_as_cell_errors() {
        let mut workspace = Workspace::default();
        let mut first = Collection::new("First");
        let mut second = Collection::new("Second");
        let first_page = first.add_record(&mut workspace.pages, "First record");
        let second_page = second.add_record(&mut workspace.pages, "Second record");
        let unlinked = first.add_record(&mut workspace.pages, "Unlinked");
        let first_relation = first.add_relation("Second", second.id);
        let second_relation = second.add_relation("First", first.id);
        let formula = second.add_property("Forecast", PropertyKind::Formula);
        let first_rollup = add_rollup(
            &mut first,
            "Load",
            first_relation,
            Some(formula),
            RollupOperation::Sum,
        );
        let second_rollup = add_rollup(
            &mut second,
            "Load",
            second_relation,
            Some(first_rollup),
            RollupOperation::Sum,
        );
        property_mut(&mut second, formula).formula =
            Some(Formula::parse("[Load] + 1", |_| Ok(second_rollup)).unwrap());
        first
            .records
            .get_mut(&first_page)
            .unwrap()
            .insert(first_relation, Value::Relation(vec![second_page]));
        second
            .records
            .get_mut(&second_page)
            .unwrap()
            .insert(second_relation, Value::Relation(vec![first_page]));
        let first_id = first.id;
        workspace.collections.insert(first_id, first);
        workspace.collections.insert(second.id, second);
        assert!(workspace.validate().is_ok());

        let values =
            ComputedValues::for_collection(&workspace, first_id, &workspace.hidden_pages());
        let records = &workspace.collections[&first_id].records;
        assert_eq!(
            values.value(&records[&first_page], first_page, first_rollup),
            None
        );
        assert_eq!(
            values.error(first_page, first_rollup),
            Some("Circular computed property reference")
        );
        assert_eq!(
            values.value(&records[&unlinked], unlinked, first_rollup),
            Some(&Value::Number(0.0))
        );

        let single =
            ComputedValues::for_record(&workspace, first_id, unlinked, &workspace.hidden_pages());
        assert_eq!(single.error(first_page, first_rollup), None);
        assert_eq!(
            single.value(&records[&unlinked], unlinked, first_rollup),
            Some(&Value::Number(0.0))
        );
    }

    #[test]
    fn depth_limits_do_not_invalidate_shallower_calculations() {
        let mut workspace = Workspace::default();
        let mut collection = Collection::new("Database");
        let page = collection.add_record(&mut workspace.pages, "Record");
        let chain: Vec<_> = (0..=MAX_DEPENDENCY_DEPTH)
            .map(|_| collection.add_property("Formula", PropertyKind::Formula))
            .collect();
        for pair in chain.windows(2) {
            property_mut(&mut collection, pair[0]).formula =
                Some(Formula::parse("[Next]", |_| Ok(pair[1])).unwrap());
        }
        property_mut(&mut collection, *chain.last().unwrap()).formula =
            Some(Formula::parse("1", |_| unreachable!()).unwrap());
        let id = collection.id;
        workspace.collections.insert(id, collection);

        let assert_depth_results = |workspace: &Workspace| {
            let values = ComputedValues::for_collection(workspace, id, &workspace.hidden_pages());
            let cells = &workspace.collections[&id].records[&page];
            assert_eq!(
                values.error(page, chain[0]),
                Some("Computed properties are nested too deeply")
            );
            assert_eq!(
                values.value(cells, page, chain[1]),
                Some(&Value::Number(1.0))
            );
        };
        assert_depth_results(&workspace);
        workspace
            .collections
            .get_mut(&id)
            .unwrap()
            .properties
            .reverse();
        assert_depth_results(&workspace);
    }
}
