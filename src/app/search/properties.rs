//! Property values can depend on other records, edited formulas and renamed
//! options. Index their current labels once per open search instead of saving
//! a second, potentially stale copy of the computed data in the workspace.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use rusqlite::{Connection, params};

use crate::{
    database::{Property, Value, computed::ComputedValues},
    database_ui::display_value,
    model::{Id, Workspace},
    storage::{SEARCH_LIMIT, SearchHit, search_terms},
};

pub(super) struct Index(Connection);

pub(super) fn display(
    w: &Workspace,
    hidden: &BTreeSet<Id>,
    field: &Property,
    value: &Value,
) -> String {
    match value {
        Value::Relation(ids) => ids
            .iter()
            .filter(|id| !hidden.contains(*id))
            .filter_map(|id| w.pages.get(id))
            .map(|p| p.display_title())
            .collect::<Vec<_>>()
            .join(", "),
        _ => display_value(field, value, &w.pages),
    }
}

impl Index {
    pub(super) fn new(workspace: &Workspace, hidden: &BTreeSet<Id>) -> Result<Self> {
        crate::security::initialize()?;
        let mut connection = Connection::open_in_memory()?;
        let tx = connection.transaction()?;
        // One row per field keeps a multi-word query inside a single value.
        // Store labels as context only. Searching for a column name alone
        // should not return every row in its database.
        tx.execute_batch(
            "CREATE VIRTUAL TABLE properties USING fts5(
                value, name UNINDEXED, page UNINDEXED, property UNINDEXED
            )",
        )?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO properties (value, name, page, property) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for db in workspace.collections.values() {
                if workspace.is_hidden(db.id) || db.records.is_empty() {
                    continue;
                }
                let computed = ComputedValues::for_collection(workspace, db.id, hidden);
                let fields: Vec<_> = db.properties.iter().filter(|p| !p.archived).collect();
                for (&page, cells) in &db.records {
                    if hidden.contains(&page) || !workspace.pages.contains_key(&page) {
                        continue;
                    }
                    for &field in &fields {
                        let Some(value) = computed.value(cells, page, field.id) else {
                            continue;
                        };
                        let display = display(workspace, hidden, field, value);
                        if !display.trim().is_empty() {
                            insert.execute(params![
                                display,
                                field.name,
                                page.to_string(),
                                field.id.to_string()
                            ])?;
                        }
                    }
                }
            }
        }
        tx.commit()?;
        Ok(Self(connection))
    }

    #[cfg(test)]
    fn merge(&self, query: &str, hits: &mut Vec<SearchHit>) -> Result<()> {
        self.merge_filtered(query, hits, |_| true)
    }

    pub(super) fn merge_filtered(
        &self,
        query: &str,
        hits: &mut Vec<SearchHit>,
        allowed: impl Fn(Id) -> bool,
    ) -> Result<()> {
        let terms = search_terms(query);
        if terms.is_empty() {
            return Ok(());
        }
        let mut statement = self.0.prepare(
            "SELECT page, property, name, snippet(properties, 0, '', '', '…', 12)
             FROM properties WHERE properties MATCH ?1 ORDER BY rank",
        )?;
        let mut rows = statement.query([terms])?;
        let titles: BTreeMap<_, _> = hits
            .iter()
            .take_while(|hit| hit.block.is_none())
            .enumerate()
            .map(|(i, hit)| (hit.page, i))
            .collect();
        let mut seen = BTreeSet::new();
        let mut fields = Vec::new();
        while let Some(row) = rows.next()? {
            let page = Id::parse_str(&row.get::<_, String>(0)?)?;
            // Keep just the strongest field per page. Enrich a matching
            // title in its existing position instead of repeating it.
            if !allowed(page) || !seen.insert(page) {
                continue;
            }
            let property = Id::parse_str(&row.get::<_, String>(1)?)?;
            let name: String = row.get(2)?;
            let value: String = row.get(3)?;
            let label = if name.trim().is_empty() {
                "Property"
            } else {
                name.trim()
            };
            let hit = SearchHit {
                page,
                block: None,
                property: Some(property),
                preview: format!("{label} · {value}"),
            };
            if let Some(&i) = titles.get(&page) {
                hits[i] = hit;
            } else {
                fields.push(hit);
            }
            if seen.len() == SEARCH_LIMIT {
                break;
            }
        }
        // Preserve the title order and leave space for both kinds of detail
        // when a common prefix fills the result list.
        let available = SEARCH_LIMIT - titles.len();
        let body_count = hits.len() - titles.len();
        fields.truncate(available - body_count.min(available / 2));
        hits.truncate(SEARCH_LIMIT - fields.len());
        hits.extend(fields);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::{Choice, Collection, PropertyKind},
        model::Attachment,
    };
    use std::sync::Arc;

    #[test]
    fn labels_and_filenames_match_by_word_prefix_without_archived_or_trashed_values() -> Result<()>
    {
        let mut w = Workspace::default();
        let mut db = Collection::new("Resources");
        let tags = db.add_property("Tags", PropertyKind::MultiSelect);
        let tag = Choice::new("Café supplies");
        let selected = tag.id;
        db.properties.last_mut().unwrap().options.push(tag);
        let files = db.add_property("Files", PropertyKind::Files);
        let archived = db.add_property("Old", PropertyKind::Text);
        db.properties.last_mut().unwrap().archived = true;
        let mut vendors = Collection::new("Vendors");
        let link = db.add_relation("Supplier", vendors.id);
        let trashed = vendors.add_record(&mut w.pages, "Violet");
        w.pages.get_mut(&trashed).unwrap().trashed = true;
        let page = db.add_record(&mut w.pages, "Coffee");
        let values = db.records.get_mut(&page).unwrap();
        values.insert(tags, Value::MultiSelect(vec![selected]));
        values.insert(link, Value::Relation(vec![trashed]));
        values.insert(archived, Value::Text("Secret".into()));
        values.insert(
            files,
            Value::Files(vec![Arc::new(Attachment {
                name: "receipt.png".into(),
                bytes: (&b"binary"[..]).into(),
            })]),
        );
        w.collections.insert(vendors.id, vendors);
        let id = db.id;
        w.collections.insert(id, db);
        let index = Index::new(&w, &w.hidden_pages())?;
        for (query, field) in [("supp cafe", tags), ("receipt.p", files)] {
            let mut hits = Vec::new();
            index.merge(query, &mut hits)?;
            assert_eq!(hits.len(), 1);
            assert_eq!((hits[0].page, hits[0].property), (page, Some(field)));
        }
        for query in ["violet", "secret", "binary", "tags", "cspl", "cafe receipt"] {
            let mut hits = Vec::new();
            index.merge(query, &mut hits)?;
            assert!(hits.is_empty(), "{query}");
        }
        w.library.trashed_databases.insert(id);
        let index = Index::new(&w, &w.hidden_pages())?;
        let mut hits = Vec::new();
        index.merge("cafe", &mut hits)?;
        assert!(hits.is_empty());
        Ok(())
    }

    #[test]
    fn matching_fields_share_one_result_with_their_title() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let first = db.add_property("Team", PropertyKind::Text);
        let second = db.add_property("Owner", PropertyKind::Text);
        let page = db.add_record(&mut w.pages, "Juniper");
        for id in [first, second] {
            db.records
                .get_mut(&page)
                .unwrap()
                .insert(id, Value::Text("Juniper".into()));
        }
        w.collections.insert(db.id, db);
        let index = Index::new(&w, &w.hidden_pages())?;
        let mut hits = vec![SearchHit {
            page,
            property: None,
            block: None,
            preview: "Juniper".into(),
        }];
        index.merge("Jun", &mut hits)?;
        assert_eq!(hits.len(), 1);
        let property = hits[0].property.unwrap();
        assert!([first, second].contains(&property));
        assert_eq!(
            hits[0].preview,
            if property == first {
                "Team · Juniper"
            } else {
                "Owner · Juniper"
            }
        );
        Ok(())
    }
}
