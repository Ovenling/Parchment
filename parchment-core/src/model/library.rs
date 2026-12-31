//! Favorites and templates refer to stable workspace IDs. A saved template
//! owns a snapshot, so edits to its source cannot change future instances.
use super::*;
use crate::database::Value;
use anyhow::{Context, bail};

mod journal;
pub use journal::{DailyNotes, Pattern};

#[cfg(test)]
mod tests;

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.chars().any(char::is_control),
        "Use a single line for the workspace name."
    );
    ensure!(
        (1..=80).contains(&name.trim().chars().count()),
        "Use a workspace name of 1 to 80 characters."
    );
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<Id>,
    /// Origins already added to this workspace, including indirect imports.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub merged_sources: BTreeSet<Id>,
    /// Assigning the role by identity keeps copies and templates ordinary pages.
    #[serde(default)]
    pub ai_prompt: Option<Id>,
    #[serde(default)]
    pub searches: BTreeMap<Id, SavedSearch>,
    #[serde(default)]
    pub journal: DailyNotes,
    #[serde(default)]
    pub inbox: Option<Id>,
    #[serde(default)]
    pub automations: crate::automations::Automations,
    pub favorites: BTreeSet<Id>,
    pub trashed_databases: BTreeSet<Id>,
    pub templates: BTreeMap<Id, Template>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Template {
    pub name: String,
    pub source: Id,
    pub bundle: Arc<Bundle>,
}

impl PartialEq for Template {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.source == other.source
            && (Arc::ptr_eq(&self.bundle, &other.bundle) || self.bundle == other.bundle)
    }
}

impl Template {
    pub fn record_collection(&self) -> Option<Id> {
        self.bundle.record.as_ref().map(|(db, _)| *db)
    }

    pub fn database(&self) -> bool {
        self.bundle.collections.contains_key(&self.source)
    }
}

impl Workspace {
    pub fn name(&self) -> &str {
        if self.library.name.is_empty() {
            "Personal"
        } else {
            &self.library.name
        }
    }

    pub fn rename(&mut self, name: &str) -> Result<()> {
        validate_name(name)?;
        self.library.name = name.trim().to_owned();
        Ok(())
    }

    pub(crate) fn validate_library(&self) -> Result<()> {
        if !self.library.name.is_empty() {
            validate_name(&self.library.name)?;
            ensure!(
                self.library.name.trim() == self.library.name,
                "Invalid workspace name"
            );
        }
        ensure!(
            self.library
                .workspace_id
                .is_none_or(|id| !id.is_nil() && !self.library.merged_sources.contains(&id))
                && !self.library.merged_sources.contains(&Id::nil()),
            "Invalid workspace identity"
        );
        let mut names = BTreeSet::new();
        for item in self.library.searches.values() {
            ensure!(
                !item.name.trim().is_empty()
                    && !item.query.trim().is_empty()
                    && names.insert(item.name.trim().to_lowercase()),
                "Invalid saved search"
            );
        }
        self.library.journal.validate(self)?;
        ensure!(
            self.library
                .ai_prompt
                .is_none_or(|id| self.pages.contains_key(&id)),
            "Missing AI system prompt page"
        );
        ensure!(
            self.library
                .inbox
                .is_none_or(|id| self.pages.contains_key(&id)),
            "Unknown inbox"
        );
        ensure!(
            self.library
                .favorites
                .iter()
                .all(|id| self.pages.contains_key(id) || self.collections.contains_key(id)),
            "Unknown favorite"
        );
        ensure!(
            self.library
                .trashed_databases
                .iter()
                .all(|id| self.collections.contains_key(id)),
            "Unknown database in Trash"
        );
        for template in self.library.templates.values() {
            for page in template.bundle.pages.values() {
                if let Some(map) = &page.mind_map {
                    map.validate(&page.blocks)?;
                }
            }
            ensure!(
                !template.name.trim().is_empty()
                    && (template.database()
                        || template.bundle.pages.contains_key(&template.source)),
                "Invalid template"
            );
            ensure!(
                template
                    .record_collection()
                    .is_none_or(|db| self.collections.contains_key(&db)),
                "Missing database for record template"
            );
        }
        Ok(())
    }

    pub fn item_name(&self, id: Id) -> &str {
        if let Some(page) = self.pages.get(&id) {
            page.display_title()
        } else {
            self.collections
                .get(&id)
                .map(|db| db.name.as_str())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Untitled database")
        }
    }

    pub(crate) fn check_records(&self, collection: Id, rows: &[Id]) -> Result<()> {
        ensure!(!rows.is_empty(), "Select at least one record");
        let db = self
            .collections
            .get(&collection)
            .context("Database no longer exists")?;
        let mut seen = BTreeSet::new();
        for &id in rows {
            ensure!(
                seen.insert(id)
                    && db.records.contains_key(&id)
                    && self.pages.contains_key(&id)
                    && !self.is_hidden(id),
                "The selection changed. Select the records again."
            );
        }
        Ok(())
    }

    pub fn trash_records(&mut self, collection: Id, rows: &[Id]) -> Result<()> {
        self.check_records(collection, rows)?;
        ensure!(
            !rows.iter().any(|id| self.pages[id].locked),
            "Unlock the selected pages before moving them to Trash."
        );
        // Mark only the selected pages. Their descendants inherit visibility,
        // preserving the original flags for individually trashed subpages.
        for id in rows {
            self.pages.get_mut(id).expect("checked record").trashed = true;
        }
        Ok(())
    }

    pub fn save_template(&mut self, source: Id, name: &str, with_records: bool) -> Result<Id> {
        ensure!(
            !self.is_hidden(source),
            "Restore this item before saving it as a template"
        );
        ensure!(!name.trim().is_empty(), "Enter a template name");
        let bundle = Arc::new(self.capture(source, with_records)?);
        let id = new_id();
        self.library.templates.insert(
            id,
            Template {
                name: name.trim().to_owned(),
                source,
                bundle,
            },
        );
        Ok(id)
    }

    pub fn use_template(&mut self, id: Id, parent: Option<Id>) -> Result<Id> {
        let template = self
            .library
            .templates
            .get(&id)
            .context("Template was removed")?
            .clone();
        if let Some(db) = template.record_collection() {
            ensure!(
                !self.is_hidden(db),
                "Restore the database to use this record template"
            );
        }
        let name = if template.record_collection().is_some() {
            ""
        } else {
            &template.name
        };
        self.instantiate(&template.bundle, template.source, parent, name)
    }

    pub fn replace_embedded_view(&mut self, old: Id, replacement: Id) {
        use crate::widgets::progress::Source;
        let from = BlockKind::DatabaseView { view: old };
        let contains = |page: &Page| {
            page.find_block(|block| block.kind == from ||
            matches!(block.progress.as_deref(),Some(Source::Database{view:Some(view),..}) if *view==old)).is_some()
        };
        let replace = |page: &mut Page| {
            page.visit_blocks_mut(&mut |block| {
                if block.kind == from {
                    block.kind = BlockKind::DatabaseView { view: replacement };
                }
                if let Some(Source::Database {
                    view: Some(view), ..
                }) = block.progress.as_deref_mut()
                    && *view == old
                {
                    *view = replacement;
                }
            });
        };
        for page in self.pages.values_mut() {
            if contains(page) {
                replace(page);
            }
        }
        for template in self.library.templates.values_mut() {
            // A snapshot owning the view preserves its original definition.
            if template
                .bundle
                .collections
                .values()
                .any(|db| db.views.iter().any(|v| v.id == old))
                || !template.bundle.pages.values().any(contains)
            {
                continue;
            }
            for page in Arc::make_mut(&mut template.bundle).pages.values_mut() {
                replace(page);
            }
        }
    }

    pub fn restore_item(&mut self, id: Id) {
        self.library.trashed_databases.remove(&id);
        for page in std::iter::once(id).chain(self.ancestors(id)) {
            if let Some(p) = self.pages.get_mut(&page) {
                p.trashed = false;
                self.library
                    .trashed_databases
                    .retain(|db| !self.collections[db].records.contains_key(&page));
            }
        }
    }

    pub fn trash_items(&self) -> impl Iterator<Item = Id> + '_ {
        self.pages
            .values()
            .filter(|page| page.trashed)
            .map(|p| p.id)
            .chain(self.library.trashed_databases.iter().copied())
    }

    /// Preflight permanent deletion. A database targeted by a surviving
    /// relation must remain available to its property definitions and rollups.
    pub fn deletion(&self, only: Option<Id>) -> Result<Deletion> {
        let mut pages = BTreeSet::new();
        let mut databases = BTreeSet::new();
        for id in self
            .trash_items()
            .filter(|&id| only.is_none_or(|item| item == id))
        {
            if let Some(db) = self.collections.get(&id) {
                databases.insert(id);
                pages.extend(db.records.keys().copied());
            } else {
                pages.insert(id);
            }
        }
        ensure!(
            !pages.is_empty() || !databases.is_empty(),
            "This item is no longer in Trash"
        );
        let mut children = BTreeMap::<Id, Vec<Id>>::new();
        for (child, parent) in self.page_parents() {
            children.entry(parent).or_default().push(child);
        }
        let mut pending: Vec<_> = pages.iter().copied().collect();
        while let Some(id) = pending.pop() {
            for &child in children.get(&id).into_iter().flatten() {
                if pages.insert(child) {
                    pending.push(child);
                }
            }
        }
        for db in self
            .collections
            .values()
            .filter(|db| !databases.contains(&db.id))
        {
            for prop in &db.properties {
                if let Some(id) = prop.relation_target.filter(|id| databases.contains(id)) {
                    bail!(
                        "“{}” is still used by the “{}” property in “{}”. Change or remove that relation first.",
                        self.item_name(id),
                        prop.name,
                        self.item_name(db.id)
                    );
                }
            }
        }
        let templates: BTreeSet<_> = self
            .library
            .templates
            .iter()
            .filter(|(_, t)| {
                t.record_collection()
                    .is_some_and(|id| databases.contains(&id))
            })
            .map(|(id, _)| *id)
            .collect();
        for (key, template) in &self.library.templates {
            if templates.contains(key) {
                continue;
            }
            let owned = &template.bundle.collections;
            for db in owned.values() {
                for property in &db.properties {
                    if let Some(id) = property
                        .relation_target
                        .filter(|id| databases.contains(id) && !owned.contains_key(id))
                    {
                        bail!(
                            "“{}” is used by a relation in the template “{}”. Remove that template first.",
                            self.item_name(id),
                            template.name
                        );
                    }
                }
            }
        }
        Ok(Deletion {
            pages,
            databases,
            templates,
        })
    }

    pub fn delete_forever(&mut self, only: Option<Id>) -> Result<()> {
        let Deletion {
            pages,
            databases,
            templates,
        } = self.deletion(only)?;
        let mut next = self.clone();
        next.library.journal.forget(&pages);
        next.library.ai_prompt = next.library.ai_prompt.filter(|id| !pages.contains(id));
        next.library.inbox = next.library.inbox.filter(|id| !pages.contains(id));
        let views: BTreeSet<_> = databases
            .iter()
            .flat_map(|id| self.collections[id].views.iter().map(|v| v.id))
            .collect();
        next.library
            .favorites
            .retain(|id| !pages.contains(id) && !databases.contains(id));
        next.library
            .trashed_databases
            .retain(|id| !databases.contains(id));
        next.library
            .templates
            .retain(|id, _| !templates.contains(id));
        next.library
            .automations
            .rules
            .retain(|r| !databases.contains(&r.database));
        next.library
            .automations
            .history
            .retain(|r| !databases.contains(&r.database));
        for rule in &mut next.library.automations.rules {
            rule.last.retain(|id, _| !pages.contains(id));
        }
        let mut removed_blocks = BTreeSet::new();
        for page in &pages {
            self.pages[page].visit_blocks(&mut |b| {
                removed_blocks.insert(b.id);
            });
        }
        next.collections.retain(|id, _| !databases.contains(id));
        next.pages.retain(|id, _| !pages.contains(id));
        for db in next.collections.values_mut() {
            // A database whose parent page is in Trash is already shown at root.
            db.parent = db.parent.filter(|id| !pages.contains(id));
            db.records.retain(|id, _| !pages.contains(id));
            db.tracking.retain(&db.records);
            for view in &mut db.views {
                view.forget_cards(&pages);
            }
        }
        remove_references(
            &mut next.pages,
            &mut next.collections,
            &pages,
            &databases,
            &views,
            removed_blocks.clone(),
        );
        for template in next.library.templates.values_mut() {
            // The snapshot owns its own pages and database views, even when
            // their IDs match originals that are now being permanently removed.
            let bundle = Arc::make_mut(&mut template.bundle);
            let external_pages = pages
                .iter()
                .copied()
                .filter(|id| !bundle.pages.contains_key(id))
                .collect();
            let mut external_views = views.clone();
            let mut external_blocks = removed_blocks.clone();
            for page in bundle.pages.values() {
                page.visit_blocks(&mut |b| {
                    external_blocks.remove(&b.id);
                });
            }
            for db in bundle.collections.values() {
                for view in &db.views {
                    external_views.remove(&view.id);
                }
            }
            if let Some((_, cells)) = &mut bundle.record {
                forget_links(cells, &external_pages);
            }
            remove_references(
                &mut bundle.pages,
                &mut bundle.collections,
                &external_pages,
                &databases,
                &external_views,
                external_blocks,
            );
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}

fn forget_links(cells: &mut BTreeMap<Id, Value>, removed: &BTreeSet<Id>) {
    cells.retain(|_, value| {
        if let Value::Relation(ids) = value {
            ids.retain(|id| !removed.contains(id));
            !ids.is_empty()
        } else {
            true
        }
    });
}

fn remove_references(
    notes: &mut BTreeMap<Id, Page>,
    collections: &mut BTreeMap<Id, Collection>,
    pages: &BTreeSet<Id>,
    databases: &BTreeSet<Id>,
    views: &BTreeSet<Id>,
    mut removed_blocks: BTreeSet<Id>,
) {
    for db in collections.values_mut() {
        for cells in db.records.values_mut() {
            forget_links(cells, pages);
        }
    }
    let remove = |kind| {
        matches!(kind, BlockKind::ChildPage { page } if pages.contains(&page))
            || matches!(kind, BlockKind::DatabaseView { view } if views.contains(&view))
    };
    for page in notes.values_mut() {
        page.visit_blocks(&mut |b| {
            if remove(b.kind) {
                removed_blocks.insert(b.id);
            }
        });
        page.remove_blocks(remove);
    }
    for page in notes.values_mut() {
        page.visit_blocks_mut(&mut |block| {
            if let BlockKind::PageLink { page } | BlockKind::PageEmbed { page } = &mut block.kind
                && page.is_some_and(|id| pages.contains(&id))
            {
                *page = None;
                block.embedded_blocks.clear();
            }
            for run in &mut block.text.runs {
                if matches!(run.marks.link, Some(Link::Page(id)) if pages.contains(&id))
                    || matches!(run.marks.link, Some(Link::Database(id)) if databases.contains(&id) && !collections.contains_key(&id))
                    || matches!(run.marks.link, Some(Link::Block(id)) if removed_blocks.contains(&id)) {
                    run.marks.link = None;
                }
            }
        });
    }
}

pub struct Deletion {
    pub pages: BTreeSet<Id>,
    pub databases: BTreeSet<Id>,
    pub templates: BTreeSet<Id>,
}
