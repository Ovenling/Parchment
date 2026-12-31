//! Add the active contents of an independent workspace to a linked copy.
//! Unlike page duplication, all roots form a single reference namespace.
use super::*;
use crate::{
    automations::{Action, Rule, Trigger},
    widgets::Widget,
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergePreview {
    pub pages: usize,
    pub records: usize,
    pub databases: usize,
    pub attachments: usize,
    pub templates: usize,
    pub searches: usize,
    pub automations: usize,
    pub reminders: usize,
    pub trash: usize,
}

impl MergePreview {
    fn page(&mut self, page: &Page, active: bool) {
        self.attachments += usize::from(page.cover.is_some());
        page.visit_blocks(&mut |block| {
            self.attachments +=
                usize::from(block.attachment.is_some()) + usize::from(block.secondary.is_some());
            if let Some(Widget::Gallery(gallery)) = block.widget.as_deref() {
                self.attachments += gallery.images.len();
            }
            if active
                && block
                    .reminder
                    .is_some_and(|date| date.remind_minutes.is_some())
            {
                self.reminders += 1;
            }
        });
    }

    fn value(&mut self, value: &Value, active: bool) {
        match value {
            Value::Files(files) => self.attachments += files.len(),
            Value::Schedule(s) if active && s.remind_minutes.is_some() => self.reminders += 1,
            _ => {}
        }
    }
}

impl Workspace {
    /// Count the items being shared without copying any pages or reading files.
    pub fn merge_preview(&self) -> MergePreview {
        let hidden = self.hidden_pages();
        let trash = &self.library.trashed_databases;
        let mut info = MergePreview {
            searches: self.library.searches.len(),
            trash: hidden.len() + trash.len(),
            ..Default::default()
        };
        for page in self.pages.values().filter(|p| !hidden.contains(&p.id)) {
            info.page(page, true);
        }
        for db in self
            .collections
            .values()
            .filter(|db| !trash.contains(&db.id))
        {
            info.databases += 1;
            for (id, cells) in &db.records {
                if hidden.contains(id) {
                    continue;
                }
                info.records += 1;
                for v in cells.values() {
                    info.value(v, true);
                }
            }
        }
        info.pages = self.pages.len().saturating_sub(hidden.len() + info.records);
        for template in self.library.templates.values() {
            if template
                .record_collection()
                .is_some_and(|db| trash.contains(&db))
            {
                continue;
            }
            info.templates += 1;
            let bundle = &template.bundle;
            for page in bundle.pages.values() {
                info.page(page, false);
            }
            for cells in bundle
                .collections
                .values()
                .flat_map(|db| db.records.values())
                .chain(bundle.record.iter().map(|(_, cells)| cells))
            {
                for v in cells.values() {
                    info.value(v, false);
                }
            }
        }
        for rule in &self.library.automations.rules {
            if trash.contains(&rule.database) {
                continue;
            }
            info.automations += 1;
            for action in &rule.actions {
                if let Action::Set { value: Some(v), .. } = action {
                    info.value(v, false);
                }
            }
        }
        info
    }

    pub fn check_merge_source(&self, source_id: Id) -> Result<()> {
        self.validate()?;
        ensure!(
            !source_id.is_nil()
                && self.library.workspace_id == Some(source_id)
                && !self.library.merged_sources.contains(&source_id),
            "The source workspace identity changed."
        );
        if self.trash_items().next().is_some() {
            self.deletion(None).context("A relation still uses a database in Trash. Restore the database or remove the relation before merging.")?;
        }
        Ok(())
    }

    pub fn check_merge_identity(&self, source_id: Id, prior_sources: &BTreeSet<Id>) -> Result<()> {
        let seen =
            |id| self.library.workspace_id == Some(id) || self.library.merged_sources.contains(&id);
        ensure!(
            !source_id.is_nil() && !seen(source_id),
            "This workspace is already included in the linked workspace."
        );
        ensure!(
            !prior_sources.iter().copied().any(seen),
            "These workspaces already share an earlier import. Keep them separate to avoid duplicates."
        );
        Ok(())
    }

    /// The source stays intact. Only publish a candidate after checking the
    /// full graph, including links between independent top-level databases.
    pub fn merge_from(&mut self, source: &Workspace, source_id: Id) -> Result<()> {
        self.check_merge_identity(source_id, &source.library.merged_sources)?;
        source.check_merge_source(source_id)?;
        let mut incoming = source.clone();
        if incoming.trash_items().next().is_some() {
            redact_trashed_mentions(&mut incoming);
            incoming.delete_forever(None)?;
        }
        let mut next = self.clone();
        append_roots(&next, &mut incoming)?;
        // Stable, source-scoped identities also prevent dangling links from
        // attaching to a destination item with the same pre-import ID.
        let map = |id| imported_id(source_id, id);
        for mut page in incoming.pages.into_values() {
            remap_page(&mut page, map);
            ensure!(
                next.pages.insert(page.id, page).is_none(),
                "Page already imported"
            );
        }
        for mut db in incoming.collections.into_values() {
            remap_database(&mut db, map);
            ensure!(
                next.collections.insert(db.id, db).is_none(),
                "Database already imported"
            );
        }
        let lib = &mut next.library;
        lib.merged_sources.insert(source_id);
        lib.merged_sources.extend(incoming.library.merged_sources);
        lib.favorites
            .extend(incoming.library.favorites.into_iter().map(map));
        for (id, mut template) in incoming.library.templates {
            template.source = map(template.source);
            let bundle = Arc::make_mut(&mut template.bundle);
            bundle.pages = std::mem::take(&mut bundle.pages)
                .into_values()
                .map(|mut p| {
                    remap_page(&mut p, map);
                    (p.id, p)
                })
                .collect();
            bundle.collections = std::mem::take(&mut bundle.collections)
                .into_values()
                .map(|mut db| {
                    remap_database(&mut db, map);
                    (db.id, db)
                })
                .collect();
            if let Some((owner, cells)) = &mut bundle.record {
                *owner = map(*owner);
                remap_cells(cells, map);
            }
            ensure!(
                lib.templates.insert(map(id), template).is_none(),
                "Template already imported"
            );
        }
        let mut names: BTreeSet<_> = lib
            .searches
            .values()
            .map(|s| s.name.trim().to_lowercase())
            .collect();
        for (id, mut search) in incoming.library.searches {
            let base = search.name.trim().to_owned();
            let mut suffix = 2;
            while !names.insert(search.name.trim().to_lowercase()) {
                search.name = format!("{base} ({suffix})");
                suffix += 1;
            }
            search.query = remap_locations(&search.query, map);
            ensure!(
                lib.searches.insert(map(id), search).is_none(),
                "Search already imported"
            );
        }
        for mut rule in incoming.library.automations.rules {
            remap_rule(&mut rule, map);
            lib.automations.rules.push(rule);
        }
        // Existing journal routes, inbox and AI prompt remain authoritative.
        next.validate()
            .context("Could not preserve the imported workspace links")?;
        *self = next;
        Ok(())
    }
}

// The mapping is deterministic for the same import on two separate peers.
// SHA-256 with a distinct domain yields namespaced UUIDv8 identifiers.
fn imported_id(source: Id, id: Id) -> Id {
    let digest = Sha256::new()
        .chain_update(b"Parchment/workspace-merge/v1")
        .chain_update(source.as_bytes())
        .chain_update(id.as_bytes())
        .finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

fn append_roots(destination: &Workspace, source: &mut Workspace) -> Result<()> {
    let records: BTreeSet<_> = source
        .collections
        .values()
        .flat_map(|db| db.records.keys().copied())
        .collect();
    let mut roots: Vec<_> = source
        .pages
        .values()
        .filter(|p| p.parent.is_none() && !records.contains(&p.id))
        .map(|p| (p.position, p.display_title().to_lowercase(), p.id))
        .chain(
            source
                .collections
                .values()
                .filter(|db| db.parent.is_none_or(|p| records.contains(&p)))
                .map(|db| (db.position, source.item_name(db.id).to_lowercase(), db.id)),
        )
        .collect();
    roots.sort_unstable();
    let mut position = destination
        .pages
        .values()
        .map(|p| p.position)
        .chain(destination.collections.values().map(|db| db.position))
        .max()
        .unwrap_or(0);
    for (_, _, id) in roots {
        position = position
            .checked_add(1)
            .context("Not enough space for imported workspace items")?;
        if let Some(page) = source.pages.get_mut(&id) {
            page.position = position;
        } else if let Some(db) = source.collections.get_mut(&id) {
            db.position = position;
        }
    }
    Ok(())
}

// Page deletion leaves the text of inline mentions on surviving pages. The
// copy must not disclose a deleted item's title through such a mention.
fn redact_trashed_mentions(source: &mut Workspace) {
    let pages = source.hidden_pages();
    let databases = &source.library.trashed_databases;
    let mut blocks = BTreeSet::new();
    for page in source.pages.values().filter(|p| pages.contains(&p.id)) {
        page.visit_blocks(&mut |b| {
            blocks.insert(b.id);
        });
    }
    let redact = |page: &mut Page, owned: &BTreeSet<Id>| {
        page.visit_blocks_mut(&mut |block| {
            for run in &mut block.text.runs {
                let hidden = match run.marks.link {
                    Some(Link::Page(id)) => pages.contains(&id) && !owned.contains(&id),
                    Some(Link::Database(id)) => databases.contains(&id) && !owned.contains(&id),
                    Some(Link::Block(id)) => blocks.contains(&id) && !owned.contains(&id),
                    _ => false,
                };
                if hidden {
                    run.text = "[Removed]".into();
                    run.marks.link = None;
                }
            }
        });
    };
    let empty = BTreeSet::new();
    for page in source.pages.values_mut().filter(|p| !pages.contains(&p.id)) {
        redact(page, &empty);
    }
    for template in source.library.templates.values_mut() {
        let bundle = Arc::make_mut(&mut template.bundle);
        let mut owned: BTreeSet<_> = bundle.collections.keys().copied().collect();
        for page in bundle.pages.values() {
            owned.insert(page.id);
            page.visit_blocks(&mut |b| {
                owned.insert(b.id);
            });
        }
        for page in bundle.pages.values_mut() {
            redact(page, &owned);
        }
    }
}

fn remap_page(page: &mut Page, map: impl Fn(Id) -> Id + Copy) {
    page.id = map(page.id);
    page.parent = page.parent.map(map);
    page.remap_content(map);
}

fn remap_value(value: &mut Value, map: impl Fn(Id) -> Id + Copy) {
    if let Value::Relation(links) = value {
        for id in links {
            *id = map(*id);
        }
    } else {
        remap_choice(value, map);
    }
}

fn remap_cells(cells: &mut BTreeMap<Id, Value>, map: impl Fn(Id) -> Id + Copy) {
    *cells = std::mem::take(cells)
        .into_iter()
        .map(|(property, mut value)| {
            remap_value(&mut value, map);
            (map(property), value)
        })
        .collect();
}

fn remap_database(db: &mut Collection, map: impl Fn(Id) -> Id + Copy) {
    db.id = map(db.id);
    db.parent = db.parent.map(map);
    for view in &mut db.views {
        view.remap_board_orders(map, &db.records);
        remap_view(view, map);
    }
    for property in &mut db.properties {
        remap_property(property, map);
    }
    db.records = std::mem::take(&mut db.records)
        .into_iter()
        .map(|(row, mut cells)| {
            remap_cells(&mut cells, map);
            (map(row), cells)
        })
        .collect();
    // Preserve creation and edit stamps, automatic IDs and the next counter.
    let tracking = &mut db.tracking;
    for property in &mut tracking.layout.order {
        *property = map(*property);
    }
    tracking.stamps = std::mem::take(&mut tracking.stamps)
        .into_iter()
        .map(|(row, stamp)| (map(row), stamp))
        .collect();
    tracking.parents = std::mem::take(&mut tracking.parents)
        .into_iter()
        .map(|(row, parent)| (map(row), map(parent)))
        .collect();
}

fn remap_rule(rule: &mut Rule, map: impl Fn(Id) -> Id + Copy) {
    rule.enabled = false;
    rule.last.clear();
    rule.id = map(rule.id);
    rule.database = map(rule.database);
    if let Trigger::Changed(id) | Trigger::Date(id) = &mut rule.trigger {
        *id = map(*id);
    }
    for filter in &mut rule.conditions {
        if let Field::Property(id) = &mut filter.field {
            *id = map(*id);
        }
        if let Some(value) = &mut filter.value {
            remap_value(value, map);
        }
    }
    for action in &mut rule.actions {
        match action {
            Action::Set { property, value } => {
                *property = map(*property);
                if let Some(value) = value {
                    remap_value(value, map);
                }
            }
            Action::Create { database, .. } => *database = map(*database),
            Action::Template(id) => *id = map(*id),
        }
    }
}

// Location filters may use unquoted UUIDs to disambiguate identical page
// titles. Preserve literal terms and quoted searches verbatim.
pub(crate) fn remap_locations(query: &str, map: impl Fn(Id) -> Id + Copy) -> String {
    let mut out = String::with_capacity(query.len());
    let mut quoted = false;
    let mut escaped = false;
    let mut start = 0;
    let mut boundary = true;
    for (i, c) in query.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if !quoted
            && boundary
            && query[i..]
                .get(..3)
                .is_some_and(|k| k.eq_ignore_ascii_case("in:"))
        {
            let tail = query[i + 3..].trim_start();
            let token = tail
                .split(|c: char| c.is_whitespace() || c == ')')
                .next()
                .unwrap_or_default();
            if let Ok(id) = Id::parse_str(token) {
                let value = query.len() - tail.len();
                out.push_str(&query[start..value]);
                out.push_str(&map(id).to_string());
                start = value + token.len();
            }
        }
        boundary = c.is_whitespace() || matches!(c, '(' | ')');
    }
    out.push_str(&query[start..]);
    out
}

#[cfg(test)]
mod tests;
