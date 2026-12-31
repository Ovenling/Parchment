//! Optional alternatives to a progress block's nested checklist.
use crate::{
    database::{Collection, PropertyKind, Value, View, computed::ComputedValues},
    model::{Id, Workspace},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Manual {
        value: f64,
        target: f64,
    },
    Database {
        view: Option<Id>,
        property: Option<Id>,
        status: Option<Id>,
        /// Numeric sums use a target. Checkbox and status goals use row count.
        target: f64,
    },
}

impl Source {
    pub(crate) fn valid(&self) -> bool {
        let target = match *self {
            Self::Manual { value, target } => {
                if !value.is_finite() || value < 0. {
                    return false;
                }
                target
            }
            Self::Database { target, .. } => target,
        };
        target.is_finite() && target > 0.
    }

    pub(crate) fn remap(&mut self, map: impl Fn(Id) -> Id + Copy) {
        if let Self::Database {
            view,
            property,
            status,
            ..
        } = self
        {
            *view = view.map(map);
            *property = property.map(map);
            *status = status.map(map);
        }
    }
}

impl Source {
    pub fn view<'a>(&self, w: &'a Workspace) -> Option<(&'a Collection, &'a View)> {
        let Self::Database {
            view: Some(view), ..
        } = self
        else {
            return None;
        };
        w.collections
            .values()
            .filter(|db| !w.is_hidden(db.id))
            .find_map(|db| db.views.iter().find(|v| v.id == *view).map(|v| (db, v)))
    }

    /// Used for static output. Interactive pages supply cached view rows.
    pub fn read(&self, w: &Workspace) -> Option<(f64, f64)> {
        if let Self::Manual { value, target } = *self {
            return Some((value, target));
        }
        let (db, view) = self.view(w)?;
        let hidden = w.hidden_pages();
        let mut computed = ComputedValues::for_view_query(w, db, &hidden, view, false);
        let mut rows = db.rows(&w.pages, view, &computed);
        rows.retain(|id| !hidden.contains(id));
        self.measure(w, db, &rows, &mut computed, &hidden)
    }

    /// Missing views, properties, options or calculation errors must never
    /// silently turn into a different goal.
    pub fn measure(
        &self,
        w: &Workspace,
        db: &Collection,
        rows: &[Id],
        computed: &mut ComputedValues,
        hidden: &BTreeSet<Id>,
    ) -> Option<(f64, f64)> {
        let Self::Database {
            property,
            status,
            target,
            ..
        } = *self
        else {
            return None;
        };
        let Some(field) = property else {
            return Some((rows.len() as f64, target));
        };
        let prop = db.property(field).filter(|p| !p.archived)?;
        computed.populate(w, db, hidden, rows.iter().copied(), |p| p.id == field);
        if prop.kind.is_computed() && rows.iter().any(|&id| computed.error(id, field).is_some()) {
            return None;
        }
        let values = rows
            .iter()
            .filter_map(|&id| computed.value(db.records.get(&id)?, id, field));
        let expected = match prop.result_kind(&db.properties) {
            PropertyKind::Checkbox => Value::Checkbox(true),
            PropertyKind::Select => Value::Select(
                prop.options
                    .iter()
                    .find(|option| Some(option.id) == status)?
                    .id,
            ),
            kind if kind.is_numeric() => {
                let value: f64 = values
                    .filter_map(|v| match v {
                        Value::Number(n) => Some(n),
                        _ => None,
                    })
                    .sum();
                return value.is_finite().then_some((value, target));
            }
            _ => return None,
        };
        Some((
            values.filter(|&v| v == &expected).count() as f64,
            rows.len() as f64,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Field, Filter, Operator};

    #[test]
    fn goals_follow_view_filters_status_changes_and_trash() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Recipes");
        let price = db.add_property("Price", PropertyKind::Number);
        let baked = db.add_property("Baked", PropertyKind::Checkbox);
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        let [a, b, c] = ["Apple", "Apricot", "Pear"].map(|name| db.add_record(&mut w.pages, name));
        for (page, amount, checked) in [(a, 3.5, true), (b, 5., false), (c, 15., true)] {
            let cells = db.records.get_mut(&page).unwrap();
            cells.insert(price, Value::Number(amount));
            cells.insert(baked, Value::Checkbox(checked));
            if checked {
                cells.insert(status, Value::Select(done));
            }
        }
        db.views[0].filters.push(Filter {
            field: Field::Title,
            op: Operator::Contains,
            value: Some(Value::Text("Ap".into())),
        });
        let view = db.views[0].id;
        let id = db.id;
        w.collections.insert(id, db);
        let goal = |property, status| Source::Database {
            view: Some(view),
            property,
            status,
            target: 10.,
        };
        assert_eq!(goal(Some(price), None).read(&w), Some((8.5, 10.)));
        assert_eq!(goal(Some(baked), None).read(&w), Some((1., 2.)));
        assert_eq!(goal(Some(status), Some(done)).read(&w), Some((1., 2.)));
        w.pages.get_mut(&b).unwrap().trashed = true;
        assert_eq!(goal(Some(baked), None).read(&w), Some((1., 1.)));
        assert_eq!(goal(Some(price), None).read(&w), Some((3.5, 10.)));
        w.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&a)
            .unwrap()
            .remove(&status);
        assert_eq!(goal(Some(status), Some(done)).read(&w), Some((0., 1.)));
        w.library.trashed_databases.insert(id);
        assert_eq!(goal(Some(price), None).read(&w), None);
    }
}
