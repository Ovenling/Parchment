//! A two-way relation is a pair of ordinary relation properties. Both cells
//! remain editable, and each retains its own ordering. Apply only changed
//! links so replacing one selection never overwrites unrelated reverse links.
use super::*;

#[derive(Default)]
pub(crate) struct Changes {
    // Target (database, property, record) -> source record -> add or remove.
    edits: BTreeMap<(Id, Id, Id), BTreeMap<Id, bool>>,
}

fn links(value: Option<&Value>) -> &[Id] {
    match value {
        Some(Value::Relation(ids)) => ids,
        _ => &[],
    }
}

impl Changes {
    pub(crate) fn collect(
        &mut self,
        field: &Property,
        row: Id,
        old: Option<&Value>,
        new: Option<&Value>,
    ) {
        let (Some(db), Some(peer)) = (field.relation_target, field.inverse) else {
            return;
        };
        let old = links(old);
        let new = links(new);
        if old == new {
            return;
        }
        let old: BTreeSet<_> = old.iter().copied().collect();
        let new: BTreeSet<_> = new.iter().copied().collect();
        for &target in old.symmetric_difference(&new) {
            if row != target {
                self.edits
                    .entry((db, peer, target))
                    .or_default()
                    .insert(row, new.contains(&target));
            }
        }
    }

    pub(crate) fn apply(self, w: &mut Workspace) {
        for ((db, property, target), mut pending) in self.edits {
            let Some(cells) = w
                .collections
                .get_mut(&db)
                .and_then(|db| db.records.get_mut(&target))
            else {
                continue;
            };
            let Value::Relation(values) = cells
                .entry(property)
                .or_insert_with(|| Value::Relation(Vec::new()))
            else {
                continue;
            };
            values.retain(|id| pending.remove(id).unwrap_or(true));
            values.extend(
                pending
                    .into_iter()
                    .filter_map(|(id, add)| add.then_some(id)),
            );
            if values.is_empty() {
                cells.remove(&property);
            }
        }
    }

    fn scan(&mut self, db: &Collection, property: &Property, previous: Option<&Collection>) {
        for (&row, cells) in &db.records {
            let old = previous
                .and_then(|db| db.records.get(&row))
                .and_then(|cells| cells.get(&property.id));
            self.collect(property, row, old, cells.get(&property.id));
        }
    }
}

impl Workspace {
    /// Only valid when the database schemas and record sets are unchanged.
    /// Report the reverse rows too so undo and formula caches see both sides.
    pub fn reconcile_row_relations(&mut self, before: &Workspace, rows: &mut BTreeSet<(Id, Id)>) {
        let mut changes = Changes::default();
        for &(collection, row) in rows.iter() {
            let db = &self.collections[&collection];
            let old = &before.collections[&collection].records[&row];
            let cells = &db.records[&row];
            for field in db.properties.iter().filter(|p| p.inverse.is_some()) {
                changes.collect(field, row, old.get(&field.id), cells.get(&field.id));
            }
        }
        rows.extend(changes.edits.keys().map(|&(db, _, id)| (db, id)));
        changes.apply(self);
    }

    /// Capture both directions before mutating either, including self-relations.
    /// Multiple editor panes can change the same pair in one frame.
    pub fn reconcile_relations(&mut self, before: &Workspace) {
        let mut changes = Changes::default();
        for db in self.collections.values() {
            for field in db.properties.iter().filter(|p| p.inverse.is_some()) {
                let previous = before.collections.get(&db.id).filter(|old| {
                    old.property(field.id)
                        .is_some_and(|p| p.inverse == field.inverse)
                });
                changes.scan(db, field, previous);
            }
        }
        changes.apply(self);
    }

    /// Pair with an existing independent reverse column, or create one.
    /// Matching takes the union of both columns so existing links survive.
    pub fn pair_relation(&mut self, source: Id, property: Id, existing: Option<Id>) -> Option<Id> {
        let db = self.collections.get(&source)?;
        let field = db.property(property)?;
        let target = field.relation_target?;
        if field.inverse.is_some()
            || field.archived
            || self.is_hidden(source)
            || self.is_hidden(target)
        {
            return None;
        }
        let reverse = if let Some(id) = existing {
            let other = self.collections.get(&target)?.property(id)?;
            if other.archived
                || other.id == property
                || other.inverse.is_some()
                || other.relation_target != Some(source)
            {
                return None;
            }
            id
        } else {
            let base = if db.name.trim().is_empty() {
                "Related records".to_owned()
            } else {
                db.name.trim().to_owned()
            };
            let destination = self.collections.get_mut(&target)?;
            let mut name = base.clone();
            let mut suffix = 2;
            while destination.properties.iter().any(|p| p.name == name) {
                name = format!("{base} {suffix}");
                suffix += 1;
            }
            destination.add_relation(name, source)
        };
        let mut edits = Changes::default();
        for (db_id, field, peer) in [(source, property, reverse), (target, reverse, property)] {
            let db = self.collections.get_mut(&db_id)?;
            db.properties.iter_mut().find(|p| p.id == field)?.inverse = Some(peer);
            edits.scan(db, db.property(field)?, None);
        }
        edits.apply(self);
        Some(reverse)
    }

    /// Turning off synchronization never drops the reverse column or its data.
    pub fn unpair_relation(&mut self, source: Id, property: Id) {
        let Some(field) = self
            .collections
            .get_mut(&source)
            .and_then(|db| db.properties.iter_mut().find(|p| p.id == property))
        else {
            return;
        };
        if let (Some(db), Some(peer)) = (field.relation_target, field.inverse.take())
            && let Some(other) = self.collections.get_mut(&db).and_then(|db| {
                db.properties
                    .iter_mut()
                    .find(|p| p.id == peer && p.inverse == Some(property))
            })
        {
            other.inverse = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::{Action, Rule};
    use crate::database::sheet::Sheet;
    use crate::storage::Store;
    use anyhow::Result;

    #[test]
    fn targeted_reconciliation_and_edit_stamps_match_a_full_pass() {
        let mut w = Workspace::default();
        let mut authors = Collection::new("Authors");
        let mut books = Collection::new("Books");
        let (a, b) = (authors.id, books.id);
        let wrote = authors.add_relation("Wrote", b);
        let by = books.add_relation("By", a);
        books.add_property("Edited", PropertyKind::Edited);
        let author = authors.add_record(&mut w.pages, "Author");
        let [first, second, unchanged] =
            ["First", "Second", "Other"].map(|v| books.add_record(&mut w.pages, v));
        authors
            .records
            .get_mut(&author)
            .unwrap()
            .insert(wrote, Value::Relation(vec![first]));
        w.collections.insert(a, authors);
        w.collections.insert(b, books);
        assert_eq!(w.pair_relation(a, wrote, Some(by)), Some(by));
        let before = w.clone();
        w.collections
            .get_mut(&a)
            .unwrap()
            .records
            .get_mut(&author)
            .unwrap()
            .insert(wrote, Value::Relation(vec![second]));
        let now = "2027-01-12T15:30:00".parse().unwrap();
        let mut full = w.clone();
        full.reconcile_relations(&before);
        full.track_edits(&before, now);
        let mut touched = BTreeSet::from([(a, author)]);
        w.reconcile_row_relations(&before, &mut touched);
        assert_eq!(
            touched,
            BTreeSet::from([(a, author), (b, first), (b, second)])
        );
        w.track_row_edits(&before, now, &touched);
        assert_eq!(w, full);
        assert_eq!(
            w.collections[&b].records[&unchanged],
            before.collections[&b].records[&unchanged]
        );
    }

    #[test]
    fn pair_existing_links_then_edit_from_both_databases_and_unpair() -> Result<()> {
        let mut w = Workspace::default();
        let mut people = Collection::new("People");
        let mut books = Collection::new("Books");
        let a = people.add_record(&mut w.pages, "A");
        let b = people.add_record(&mut w.pages, "B");
        let book = books.add_record(&mut w.pages, "Book");
        let (p, t) = (people.id, books.id);
        let works = people.add_relation("Works", t);
        let authors = books.add_relation("Authors", p);
        people
            .records
            .get_mut(&a)
            .unwrap()
            .insert(works, Value::Relation(vec![book]));
        books
            .records
            .get_mut(&book)
            .unwrap()
            .insert(authors, Value::Relation(vec![b]));
        w.collections.insert(p, people);
        w.collections.insert(t, books);
        assert_eq!(w.pair_relation(p, works, Some(authors)), Some(authors));
        assert_eq!(
            w.collections[&t].records[&book][&authors],
            Value::Relation(vec![b, a])
        );
        assert_eq!(
            w.collections[&p].records[&b][&works],
            Value::Relation(vec![book])
        );
        let before = w.clone();
        w.collections
            .get_mut(&t)
            .unwrap()
            .records
            .get_mut(&book)
            .unwrap()
            .insert(authors, Value::Relation(vec![a]));
        w.collections
            .get_mut(&p)
            .unwrap()
            .records
            .get_mut(&a)
            .unwrap()
            .remove(&works);
        w.reconcile_relations(&before);
        assert!(!w.collections[&t].records[&book].contains_key(&authors));
        assert!(!w.collections[&p].records[&b].contains_key(&works));
        let sheet = Sheet {
            db: p,
            view: &before.collections[&p].views[0],
            rows: &[a, b],
            fields: &[Field::Property(works)],
        };
        sheet.set(
            &mut w,
            Field::Property(works),
            Some(Value::Relation(vec![book])),
        )?;
        assert_eq!(
            links(w.collections[&t].records[&book].get(&authors)).len(),
            2
        );
        w.unpair_relation(t, authors);
        sheet.clear(&mut w)?;
        assert_eq!(
            links(w.collections[&t].records[&book].get(&authors)).len(),
            2
        );
        assert_eq!(w.collections[&p].property(works).unwrap().inverse, None);
        w.validate()
    }

    #[test]
    fn self_relation_reverses_actions_and_survives_copies_and_sqlite() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let field = db.add_relation("Needs", id);
        let parent = db.add_record(&mut w.pages, "Release");
        w.collections.insert(id, db);
        assert!(w.pair_relation(id, field, Some(field)).is_none());
        let peer = w.pair_relation(id, field, None).unwrap();
        let now = chrono::Local::now().naive_local();
        let mut rule = Rule::new(id, now);
        rule.name = "Requires review".to_owned();
        rule.actions.push(Action::Set {
            property: field,
            value: Some(Value::Relation(vec![parent])),
        });
        w.library.automations.rules.push(rule);
        let before = w.clone();
        let task = w
            .collections
            .get_mut(&id)
            .unwrap()
            .add_record(&mut w.pages, "Test");
        assert_eq!(w.run_automations(Some(&before), now, false), 1);
        assert_eq!(
            w.collections[&id].records[&parent][&peer],
            Value::Relation(vec![task])
        );
        let copy = w.duplicate(task, false)?;
        assert_eq!(
            w.collections[&id].records[&parent][&peer],
            Value::Relation(vec![task, copy])
        );
        let copied_db = w.duplicate(id, true)?;
        let other = &w.collections[&copied_db];
        let new_field = other.properties.iter().find(|p| p.name == "Needs").unwrap();
        assert_eq!(new_field.relation_target, Some(copied_db));
        assert_ne!(new_field.inverse, Some(peer));
        let new_peer = other.property(new_field.inverse.unwrap()).unwrap();
        assert_eq!(new_peer.inverse, Some(new_field.id));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("paired");
        let (mut store, empty, _) = Store::open(&path)?;
        store.save(&empty, &w, None)?;
        drop(store);
        let (_, mut w, _) = Store::open(&path)?;
        assert_eq!(
            w.collections[&id].property(peer).unwrap().inverse,
            Some(field)
        );
        w.delete_property(id, peer)?;
        assert_eq!(w.collections[&id].property(field).unwrap().inverse, None);
        assert_eq!(
            w.collections[&id].records[&task][&field],
            Value::Relation(vec![parent])
        );
        w.validate()
    }

    #[test]
    fn external_pair_is_not_claimed_by_a_copy_or_lost_on_conversion() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Orders");
        let mut items = Collection::new("Items");
        let (id, target) = (db.id, items.id);
        let order = db.add_record(&mut w.pages, "Order");
        let item = items.add_record(&mut w.pages, "Cup");
        let field = db.add_relation("Contents", target);
        db.records
            .get_mut(&order)
            .unwrap()
            .insert(field, Value::Relation(vec![item]));
        w.collections.insert(id, db);
        w.collections.insert(target, items);
        let reverse = w.pair_relation(id, field, None).unwrap();
        let copy = w.duplicate(id, true)?;
        assert!(
            w.collections[&copy]
                .properties
                .iter()
                .all(|p| p.inverse.is_none())
        );
        assert_eq!(
            w.collections[&target].property(reverse).unwrap().inverse,
            Some(field)
        );
        w.change_property_type(id, field, PropertyKind::Text, None)?;
        assert_eq!(
            w.collections[&target].property(reverse).unwrap().inverse,
            None
        );
        assert_eq!(
            w.collections[&target].records[&item][&reverse],
            Value::Relation(vec![order])
        );
        w.validate()
    }
}
