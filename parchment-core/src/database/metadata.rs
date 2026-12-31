//! Record metadata belongs to the record, even if no automatic column is
//! visible. Adding the same property twice exposes the same underlying value.
use super::*;
use chrono::{Local, NaiveDateTime};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracking {
    pub next: u64,
    pub stamps: BTreeMap<Id, Stamp>,
    #[serde(default)]
    pub parents: BTreeMap<Id, Id>,
    #[serde(default)]
    pub layout: RecordPreferences,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordPreferences {
    pub order: Vec<Id>,
    pub two_columns: bool,
    pub hide_empty: bool,
    pub hide_related: bool,
}

impl RecordPreferences {
    pub fn ordered<'a>(&self, fields: &'a [Property]) -> Vec<&'a Property> {
        let mut properties: Vec<_> = fields.iter().collect();
        properties.sort_by_key(|p| {
            self.order
                .iter()
                .position(|id| *id == p.id)
                .unwrap_or(usize::MAX)
        });
        properties
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    pub number: u64,
    pub created: NaiveDateTime,
    pub edited: NaiveDateTime,
}

impl Tracking {
    pub fn edited(&self, row: Id) -> Option<NaiveDateTime> {
        self.stamps.get(&row).map(|stamp| stamp.edited)
    }

    pub(crate) fn retain(&mut self, records: &BTreeMap<Id, BTreeMap<Id, Value>>) {
        self.stamps.retain(|id, _| records.contains_key(id));
        self.parents
            .retain(|id, parent| records.contains_key(id) && records.contains_key(parent));
    }
    fn new_record(&mut self, row: Id, now: NaiveDateTime) {
        self.next += 1;
        self.stamps.insert(
            row,
            Stamp {
                number: self.next,
                created: now,
                edited: now,
            },
        );
    }
}

impl Collection {
    pub fn set_parent_record(&mut self, child: Id, parent: Option<Id>) -> bool {
        if !self.records.contains_key(&child) {
            return false;
        }
        if let Some(parent) = parent {
            if !self.records.contains_key(&parent) {
                return false;
            }
            let mut current = Some(parent);
            while let Some(id) = current {
                if id == child {
                    return false;
                }
                current = self.tracking.parents.get(&id).copied();
            }
            self.tracking.parents.insert(child, parent);
        } else {
            self.tracking.parents.remove(&child);
        }
        true
    }

    pub(super) fn validate_metadata(&self) -> anyhow::Result<()> {
        let mut done = BTreeSet::new();
        for &start in self.tracking.parents.keys() {
            let mut path = BTreeSet::new();
            let mut id = start;
            while !done.contains(&id) {
                anyhow::ensure!(
                    self.records.contains_key(&id),
                    "Sub-item refers to a missing record"
                );
                anyhow::ensure!(path.insert(id), "A record cannot be its own ancestor");
                let Some(parent) = self.tracking.parents.get(&id) else {
                    break;
                };
                id = *parent;
            }
            done.extend(path);
        }
        let mut seen = BTreeSet::new();
        for &id in &self.tracking.layout.order {
            anyhow::ensure!(
                self.property(id).is_some() && seen.insert(id),
                "Invalid record page layout"
            );
        }
        Ok(())
    }

    fn write_stamp(&mut self, row: Id) {
        let stamp = self.tracking.stamps[&row];
        let cells = self.records.get_mut(&row).expect("registered record");
        for p in &self.properties {
            let value = match p.kind {
                PropertyKind::Created => Value::Schedule(Schedule::at(stamp.created)),
                PropertyKind::Edited => Value::Schedule(Schedule::at(stamp.edited)),
                PropertyKind::AutoId => Value::Number(stamp.number as f64),
                _ => continue,
            };
            if cells.get(&p.id) != Some(&value) {
                cells.insert(p.id, value);
            }
        }
    }
    pub(crate) fn register_record(&mut self, row: Id) {
        self.tracking.new_record(row, Local::now().naive_local());
        self.write_stamp(row);
    }
    pub fn initialize_automatic(&mut self) {
        let now = Local::now().naive_local();
        let mut rows: Vec<_> = self.records.keys().copied().collect();
        rows.sort_by_key(|id| self.tracking.stamps.get(id).map_or(u64::MAX, |s| s.number));
        for row in rows {
            if !self.tracking.stamps.contains_key(&row) {
                self.tracking.new_record(row, now);
            }
            self.write_stamp(row);
        }
    }
}

/// Exposing an automatic column or acknowledging an alert doesn't count
/// as a user edit. Use the same rule for full reconciliation and inline edits.
fn cells_changed(
    properties: &[Property],
    previous: &BTreeMap<Id, Value>,
    values: &BTreeMap<Id, Value>,
) -> bool {
    previous != values
        && properties.iter().any(|p| {
            if p.kind.is_automatic() {
                return false;
            }
            match (previous.get(&p.id), values.get(&p.id)) {
                (Some(Value::Schedule(a)), Some(Value::Schedule(b))) => !a.same_value(*b),
                (a, b) => a != b,
            }
        })
}

impl Workspace {
    pub fn track_page_text_edit(&mut self, collection: Id, row: Id, now: NaiveDateTime) {
        let db = self
            .collections
            .get_mut(&collection)
            .expect("record database");
        if let Some(stamp) = db.tracking.stamps.get_mut(&row) {
            stamp.edited = now;
        } else {
            db.tracking.new_record(row, now);
        }
        db.write_stamp(row);
    }

    /// A known set of inline edits without schema, hierarchy or page changes.
    pub fn track_row_edits(
        &mut self,
        before: &Workspace,
        now: NaiveDateTime,
        rows: &BTreeSet<(Id, Id)>,
    ) {
        for &(id, row) in rows {
            let db = &self.collections[&id];
            let old = &before.collections[&id];
            if cells_changed(&db.properties, &old.records[&row], &db.records[&row]) {
                self.track_page_text_edit(id, row, now);
            }
        }
    }

    /// Called once per editing pass, after the UI has applied all mutations.
    /// Merely viewing, filtering or resizing a table never edits a record.
    pub fn track_edits(&mut self, before: &Workspace, now: NaiveDateTime) {
        for (id, db) in &mut self.collections {
            let Some(old) = before.collections.get(id) else {
                continue;
            };
            db.repair_formula_views(&old.properties);
            let mut touched = Vec::new();
            for (&row, values) in &db.records {
                if !db.tracking.stamps.contains_key(&row) {
                    db.tracking.new_record(row, now);
                    touched.push(row);
                    continue;
                }
                let Some(previous) = old.records.get(&row) else {
                    continue;
                };
                if cells_changed(&db.properties, previous, values)
                    || before.pages.get(&row) != self.pages.get(&row)
                    || old.tracking.parents.get(&row) != db.tracking.parents.get(&row)
                {
                    db.tracking.stamps.get_mut(&row).unwrap().edited = now;
                    touched.push(row);
                }
            }
            for row in touched {
                db.write_stamp(row);
            }
        }
    }
}

#[test]
fn metadata_survives_schema_edits_and_duplicate_and_trash_assign_independent_ids()
-> anyhow::Result<()> {
    let mut w = Workspace::default();
    let mut db = Collection::new("Projects");
    let first = db.add_record(&mut w.pages, "First");
    let id = db.id;
    let created = db.add_property("Created", PropertyKind::Created);
    let edited = db.add_property("Changed", PropertyKind::Edited);
    let number = db.add_property("ID", PropertyKind::AutoId);
    let stamp = db.records[&first][&created].clone();
    w.collections.insert(id, db);
    let old = w.clone();
    let now = Local::now().naive_local() + chrono::Duration::minutes(5);
    w.collections.get_mut(&id).unwrap().views[0].sorts.clear();
    w.collections
        .get_mut(&id)
        .unwrap()
        .add_property("Record number", PropertyKind::AutoId);
    w.track_edits(&old, now);
    assert_eq!(w.collections[&id].records[&first][&edited], stamp);
    w.pages.get_mut(&first).unwrap().title = "Updated".into();
    w.track_edits(&old, now);
    assert_eq!(
        w.collections[&id].records[&first][&edited],
        Value::Schedule(Schedule::at(now))
    );
    assert_eq!(w.collections[&id].records[&first][&created], stamp);
    let copy = w.duplicate(first, true)?;
    assert_eq!(
        w.collections[&id].records[&copy][&number],
        Value::Number(2.0)
    );
    w.trash_records(id, &[copy])?;
    w.delete_forever(Some(copy))?;
    let new = w.duplicate(first, true)?;
    assert_eq!(
        w.collections[&id].records[&new][&number],
        Value::Number(3.0)
    );
    w.validate()
}
