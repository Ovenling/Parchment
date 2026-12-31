//! Duplication and templates share an immutable snapshot of the owned subtree.
//! A link, relation or database embed alone never expands the copy boundary.
use super::*;
use crate::database::{Field, Value, View};
use anyhow::Context;

mod merge;
pub use merge::MergePreview;
pub(crate) use merge::remap_locations;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bundle {
    pub pages: BTreeMap<Id, Page>,
    pub collections: BTreeMap<Id, Collection>,
    /// A record copied on its own stays in its original database.
    pub record: Option<(Id, BTreeMap<Id, Value>)>,
}

/// Build the hierarchy once even when a selection contains many records.
struct Capture<'a> {
    workspace: &'a Workspace,
    children: BTreeMap<Id, Vec<Id>>,
    hidden: BTreeSet<Id>,
    owner: Option<&'a Collection>,
}

impl<'a> Capture<'a> {
    fn new(workspace: &'a Workspace, owner: Option<&'a Collection>) -> Self {
        let mut children = BTreeMap::<Id, Vec<Id>>::new();
        for page in workspace.pages.values() {
            if let Some(parent) = page.parent {
                children.entry(parent).or_default().push(page.id);
            }
        }
        for db in workspace.collections.values() {
            if let Some(parent) = db.parent {
                children.entry(parent).or_default().push(db.id);
            }
        }
        Self {
            workspace,
            children,
            hidden: workspace.hidden_pages(),
            owner,
        }
    }

    fn items(&self, source: Id, with_records: bool, include_trash: bool) -> BTreeSet<Id> {
        let mut pending = vec![source];
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !include_trash
                && (self.hidden.contains(&id)
                    || self.workspace.library.trashed_databases.contains(&id))
            {
                continue;
            }
            if !visited.insert(id) {
                continue;
            }
            if let Some(children) = self.children.get(&id) {
                pending.extend(children);
            }
            if with_records && let Some(db) = self.workspace.collections.get(&id) {
                pending.extend(db.records.keys().copied());
            }
        }
        visited
    }

    fn bundle(&self, source: Id, with_records: bool) -> Result<Bundle> {
        let hidden = &self.hidden;
        let mut bundle = Bundle {
            record: self.owner.map(|db| (db.id, db.records[&source].clone())),
            ..Default::default()
        };
        for id in self.items(source, with_records, false) {
            if let Some(page) = self.workspace.pages.get(&id) {
                let mut page = page.clone();
                page.remove_blocks(
                    |kind| matches!(kind, BlockKind::ChildPage { page } if hidden.contains(&page)),
                );
                bundle.pages.insert(id, page);
            } else if let Some(db) = self.workspace.collections.get(&id) {
                let mut db = db.clone();
                db.records
                    .retain(|record, _| with_records && !hidden.contains(record));
                db.tracking.retain(&db.records);
                bundle.collections.insert(id, db);
            }
        }
        ensure!(
            bundle.pages.contains_key(&source) || bundle.collections.contains_key(&source),
            "The source is unavailable"
        );
        Ok(bundle)
    }
}

impl Workspace {
    /// The source and its owned pages, including records in nested databases.
    /// Copies omit trash, but cycle checks must follow even hidden branches.
    pub fn owned_pages(&self, source: Id, include_trash: bool) -> impl Iterator<Item = &Page> {
        Capture::new(self, None)
            .items(source, true, include_trash)
            .into_iter()
            .filter_map(|id| self.pages.get(&id))
    }

    fn record_owner(&self, source: Id) -> Option<&Collection> {
        self.collections
            .values()
            .find(|db| db.records.contains_key(&source))
    }

    pub(crate) fn capture(&self, source: Id, with_records: bool) -> Result<Bundle> {
        ensure!(!self.is_hidden(source), "Choose an item outside Trash");
        Capture::new(self, self.record_owner(source)).bundle(source, with_records)
    }

    pub fn duplicate(&mut self, source: Id, with_records: bool) -> Result<Id> {
        ensure!(
            !self.is_hidden(source),
            "Restore this item before copying it"
        );
        let owner = self.record_owner(source).map(|db| db.id);
        let id = self.duplicate_items(&[source], with_records, owner)?[0];
        // Record pages are ordered by the database view itself.
        if owner.is_none() {
            self.move_item(id, DropPosition::After(source));
        }
        Ok(id)
    }

    /// Copy a page tree directly to a destination without reordering existing
    /// sidebar items. A record copy retains its database and record hierarchy.
    pub fn copy_page_to(
        &mut self,
        source: Id,
        parent: Option<Id>,
        title: Option<String>,
    ) -> Result<Id> {
        ensure!(self.pages.contains_key(&source), "Page not found");
        ensure!(
            parent.is_none_or(|id| self.pages.contains_key(&id) && !self.is_hidden(id)),
            "The destination page is unavailable"
        );
        let owner = self.record_owner(source).map(|db| db.id);
        ensure!(
            owner.is_none() || parent == self.parent(source),
            "A record belongs to its database"
        );
        let id = self.duplicate_items(&[source], true, owner)?[0];
        // The root is fresh and has no inbound child placement. Attaching it
        // to an existing page cannot create a cycle, even inside the original.
        let copy = self.pages.get_mut(&id).unwrap();
        copy.parent = parent;
        if let Some(title) = title {
            copy.title = title;
        }
        Ok(id)
    }

    pub fn duplicate_records(&mut self, collection: Id, rows: &[Id]) -> Result<Vec<Id>> {
        self.check_records(collection, rows)?;
        self.duplicate_items(rows, true, Some(collection))
    }

    fn duplicate_items(
        &mut self,
        sources: &[Id],
        with_records: bool,
        owner: Option<Id>,
    ) -> Result<Vec<Id>> {
        let capture = Capture::new(self, owner.map(|id| &self.collections[&id]));
        let used: BTreeSet<_> = self
            .pages
            .values()
            .map(|p| p.title.as_str())
            .chain(self.collections.values().map(|db| db.name.as_str()))
            .collect();
        let mut suffixes = BTreeMap::new();
        let mut next = self.clone();
        let mut copies = Vec::with_capacity(sources.len());
        for &source in sources {
            // Each row uses the same copy boundary as Duplicate on that record.
            // External relations retain their targets even if the other row is
            // selected too. Owned child pages and databases get fresh IDs.
            let bundle = capture.bundle(source, with_records)?;
            let parent = self
                .parent(source)
                .or_else(|| self.collections.get(&source).and_then(|c| c.parent))
                .filter(|parent| !self.is_hidden(*parent));
            let title = self.item_name(source);
            let n = suffixes.entry(title).or_insert(0usize);
            let name = loop {
                *n += 1;
                let name = if *n == 1 {
                    format!("{title} copy")
                } else {
                    format!("{title} copy {n}")
                };
                if !used.contains(name.as_str()) {
                    break name;
                }
            };
            copies.push(self.stage_copy(&mut next, &bundle, source, parent, &name)?);
        }
        if let Some(database) = owner {
            // A batch keeps its internal tree. A copied child whose parent was
            // not selected is a sibling of the original.
            let copied: BTreeMap<_, _> = sources
                .iter()
                .copied()
                .zip(copies.iter().copied())
                .collect();
            let db = next
                .collections
                .get_mut(&database)
                .context("Missing record database")?;
            for (&source, &copy) in &copied {
                if let Some(&parent) = self.collections[&database].tracking.parents.get(&source) {
                    db.set_parent_record(
                        copy,
                        Some(copied.get(&parent).copied().unwrap_or(parent)),
                    );
                }
            }
        }
        next.reconcile_relations(self);
        next.validate()
            .context("The copy no longer matches the workspace")?;
        *self = next;
        Ok(copies)
    }

    pub(crate) fn instantiate(
        &mut self,
        bundle: &Bundle,
        source: Id,
        parent: Option<Id>,
        name: &str,
    ) -> Result<Id> {
        // Templates may outlive the external properties and records they use.
        // Validate the entire candidate before changing anything in the notebook.
        let mut next = self.clone();
        let root = self.stage_copy(&mut next, bundle, source, parent, name)?;
        next.reconcile_relations(self);
        next.validate()
            .context("The copy no longer matches the workspace")?;
        *self = next;
        Ok(root)
    }

    fn stage_copy(
        &self,
        next: &mut Workspace,
        bundle: &Bundle,
        source: Id,
        parent: Option<Id>,
        name: &str,
    ) -> Result<Id> {
        ensure!(
            parent.is_none_or(|id| self.pages.contains_key(&id) && !self.is_hidden(id)),
            "The destination page is unavailable"
        );
        ensure!(
            bundle.pages.contains_key(&source) || bundle.collections.contains_key(&source),
            "The template is missing its source"
        );
        // Allocate every ID before visiting references. This also handles
        // mutually linked records and formulas that reference later columns.
        let ids = bundle.new_ids();
        let map = |id| ids.get(&id).copied().unwrap_or(id);
        let root = map(source);

        for db in bundle.collections.values() {
            let mut copy = db.clone();
            if db.id == source {
                copy.name = name.to_owned();
                copy.parent = parent;
            } else {
                copy.parent = db.parent.map(map);
            }
            bundle.remap_collection(&mut copy, source, map);
            next.collections.insert(copy.id, copy);
        }
        for page in bundle.pages.values() {
            let mut copy = page.clone();
            copy.id = map(page.id);
            copy.locked = false;
            if page.id == source {
                copy.title = name.to_owned();
                copy.parent = parent;
            } else {
                copy.parent = page.parent.and_then(|id| ids.get(&id).copied());
            }
            copy.remap_content(map);
            ensure!(
                copy.find_block(|block| matches!(block.kind, BlockKind::DatabaseView { view }
                    if !next.collections.values().any(|db| db.views.iter().any(|v| v.id == view))
                )).is_none(),
                "An embedded database view is no longer available"
            );
            crate::widgets::refresh_synced(&mut copy, self);
            next.pages.insert(copy.id, copy);
        }
        if let Some((owner, values)) = &bundle.record {
            ensure!(
                bundle.pages.contains_key(&source) && !self.is_hidden(*owner),
                "Restore the record’s database before using this template"
            );
            let db = next
                .collections
                .get_mut(owner)
                .context("Record database no longer exists")?;
            db.records.insert(root, values.clone());
            db.register_record(root);
        }
        Ok(root)
    }
}

impl Page {
    fn remap_content(&mut self, map: impl Fn(Id) -> Id + Copy) {
        if let Some(layout) = &mut self.mind_map {
            // Node IDs are scoped to the page. Only block IDs change on copy.
            layout.owners = std::mem::take(&mut layout.owners)
                .into_iter()
                .map(|(id, node)| (map(id), node))
                .collect();
        }
        for block in &mut self.blocks {
            block.remap(map);
        }
    }
}

impl Block {
    pub(crate) fn remap(&mut self, map: impl Fn(Id) -> Id + Copy) {
        self.id = map(self.id);
        if let Some(widget) = &mut self.widget {
            Arc::make_mut(widget).remap(map);
        }
        if let Some(source) = &mut self.progress {
            source.remap(map);
        }
        match &mut self.kind {
            BlockKind::ChildPage { page }
            | BlockKind::PageLink { page: Some(page) }
            | BlockKind::PageEmbed { page: Some(page) } => *page = map(*page),
            BlockKind::DatabaseView { view } => *view = map(*view),
            _ => {}
        }
        for target in &mut self.embedded_blocks {
            *target = map(*target);
        }
        for run in &mut self.text.runs {
            run.marks.footnote = run.marks.footnote.map(map);
            if let Some(Link::Page(id) | Link::Block(id) | Link::Database(id)) = &mut run.marks.link
            {
                *id = map(*id);
            }
        }
    }
}

fn allocate_block_ids(blocks: &[Block], ids: &mut BTreeMap<Id, Id>) {
    for block in blocks {
        ids.insert(block.id, new_id());
        if let Some(widget) = &block.widget {
            for panel in widget.panels() {
                ids.insert(panel.id, new_id());
                allocate_block_ids(&panel.blocks, ids);
            }
        }
    }
}

/// When pasting editable text, the first copied line joins an existing block.
/// All other copied targets get new IDs, including targets in nested layouts.
pub fn remap_blocks(blocks: &mut [Block], first: Option<Id>) {
    let mut ids = BTreeMap::new();
    allocate_block_ids(blocks, &mut ids);
    if let (Some(block), Some(id)) = (blocks.first(), first) {
        ids.insert(block.id, id);
    }
    for block in blocks {
        block.remap(|id| ids.get(&id).copied().unwrap_or(id));
    }
}

impl Bundle {
    fn new_ids(&self) -> BTreeMap<Id, Id> {
        let mut ids = BTreeMap::new();
        for id in self.pages.keys().chain(self.collections.keys()) {
            ids.insert(*id, new_id());
        }
        for page in self.pages.values() {
            allocate_block_ids(&page.blocks, &mut ids);
        }
        for db in self.collections.values() {
            for p in &db.properties {
                ids.insert(p.id, new_id());
                for option in &p.options {
                    ids.insert(option.id, new_id());
                }
            }
            for view in &db.views {
                ids.insert(view.id, new_id());
            }
        }
        ids
    }

    fn remap_collection(&self, db: &mut Collection, source: Id, map: impl Fn(Id) -> Id + Copy) {
        db.id = map(db.id);
        for view in &mut db.views {
            view.remap_board_orders(map, &db.records);
            remap_view(view, map);
        }
        let mut rows = BTreeMap::new();
        for (record, cells) in std::mem::take(&mut db.records) {
            let mut values = BTreeMap::new();
            for (property, mut value) in cells {
                if let Value::Relation(links) = &mut value {
                    let target = db.property(property).and_then(|p| p.relation_target);
                    if let Some(copied) = target.and_then(|id| self.collections.get(&id)) {
                        // A record in Trash was deliberately omitted from this copy.
                        links.retain(|id| copied.records.contains_key(id));
                        for id in links {
                            *id = map(*id);
                        }
                    } else if self
                        .record
                        .as_ref()
                        .is_some_and(|(owner, _)| Some(*owner) == target)
                        && let Some(id) = links.iter_mut().find(|id| **id == source)
                    {
                        // A nested database can link back to its owning record.
                        *id = map(*id);
                    }
                } else {
                    remap_choice(&mut value, map);
                }
                values.insert(map(property), value);
            }
            rows.insert(map(record), values);
        }
        db.records = rows;
        for p in &mut db.properties {
            // A copied database cannot take over an external property's pairing.
            p.inverse = p.inverse.filter(|_| {
                p.relation_target
                    .is_some_and(|target| self.collections.contains_key(&target))
            });
            remap_property(p, map);
        }
        let mut old = std::mem::take(&mut db.tracking);
        for property in &mut old.layout.order {
            *property = map(*property);
        }
        db.tracking.layout = old.layout;
        db.tracking.parents = old
            .parents
            .into_iter()
            .map(|(a, b)| (map(a), map(b)))
            .collect();
        db.initialize_automatic();
    }
}

fn remap_property(p: &mut crate::database::Property, map: impl Fn(Id) -> Id + Copy) {
    p.id = map(p.id);
    p.inverse = p.inverse.map(map);
    p.relation_target = p.relation_target.map(map);
    for option in &mut p.options {
        option.id = map(option.id);
    }
    if let Some(formula) = &mut p.formula {
        formula.remap_references(map);
    }
    if let Some(rollup) = &mut p.rollup {
        rollup.relation = map(rollup.relation);
        rollup.target = rollup.target.map(map);
    }
}

fn remap_choice(value: &mut Value, map: impl Fn(Id) -> Id) {
    match value {
        Value::Select(id) => *id = map(*id),
        Value::MultiSelect(ids) => {
            for id in ids {
                *id = map(*id);
            }
        }
        _ => {}
    }
}

fn remap_view(view: &mut View, map: impl Fn(Id) -> Id + Copy) {
    view.id = map(view.id);
    view.group_by = view.group_by.map(map);
    view.section_by = view.section_by.map(map);
    view.subgroup_by = view.subgroup_by.map(map);
    view.visual.remap(map);
    view.calendar_by = view.calendar_by.map(map);
    for id in &mut view.columns {
        *id = map(*id);
    }
    view.calculations = view
        .calculations
        .iter()
        .map(|(&id, &c)| (map(id), c))
        .collect();
    view.remap_widths(map);
    for rule in &mut view.formatting {
        if let Some(Field::Property(id)) = &mut rule.column {
            *id = map(*id);
        }
    }
    for field in view.sorts.iter_mut().map(|s| &mut s.field) {
        if let Field::Property(id) = field {
            *id = map(*id);
        }
    }
    view.visit_filters_mut(|filter| {
        if let Field::Property(id) = &mut filter.field {
            *id = map(*id);
        }
        if let Some(value) = &mut filter.value {
            remap_choice(value, map);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{
        Calculation, Filter, Operator, PropertyKind,
        computed::{ComputedValues, Rollup, RollupOperation},
        formula::Formula,
    };

    #[test]
    fn advanced_view_settings_use_the_copied_properties_and_options() -> Result<()> {
        use crate::database::{CalendarPeriod, FilterGroup, FilterMode, Layout, visual::Chart};
        let mut w = Workspace::default();
        let mut db = Collection::new("Work");
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        let priority = db.add_property("Priority", PropertyKind::Select);
        let due = db.add_property("Due", PropertyKind::Date);
        let cost = db.add_property("Amount", PropertyKind::Number);
        let dependency = db.add_relation("Needs", db.id);
        db.add_view("Days", Layout::Calendar);
        db.add_view("Costs", Layout::Chart);
        db.add_view("Order", Layout::Timeline);
        db.views[0].section_by = Some(priority);
        db.views[0].groups.push(FilterGroup {
            mode: FilterMode::All,
            filters: vec![Filter {
                field: Field::Property(status),
                op: Operator::Is,
                value: Some(Value::Select(done)),
            }],
            groups: vec![],
        });
        db.views[1].subgroup_by = Some(priority);
        db.views[2].period = CalendarPeriod::Week;
        db.views[3].visual.chart = Chart::Line;
        db.views[3].visual.measure = Some((cost, Calculation::Sum));
        db.views[3].visual.axis_date = Some(due);
        db.views[4].visual.dependency = Some(dependency);
        let source = db.id;
        w.collections.insert(source, db);
        let copy = w.duplicate(source, true)?;
        let duplicate = &w.collections[&copy];
        let fields = &duplicate.properties;
        let views = &duplicate.views;
        assert_eq!(views[0].section_by, Some(fields[1].id));
        assert_eq!(views[1].subgroup_by, Some(fields[1].id));
        assert_eq!(views[2].period, CalendarPeriod::Week);
        assert_eq!(views[3].visual.chart, Chart::Line);
        assert_eq!(views[3].visual.axis_date, Some(fields[2].id));
        assert_eq!(
            views[3].visual.measure,
            Some((fields[3].id, Calculation::Sum))
        );
        assert_eq!(views[4].visual.dependency, Some(fields[4].id));
        let rule = &views[0].groups[0].filters[0];
        assert_eq!(rule.field, Field::Property(fields[0].id));
        assert_eq!(rule.value, Some(Value::Select(fields[0].options[2].id)));
        let new_status = fields[0].id;
        w.delete_property(copy, new_status)?;
        assert!(w.collections[&copy].views[0].groups.is_empty());
        assert_eq!(w.collections[&source].views[0].groups.len(), 1);
        w.validate()
    }

    #[test]
    fn batch_copy_uses_input_order_and_preserves_individual_record_boundaries() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Recipes");
        let id = db.id;
        let a = db.add_record(&mut w.pages, "Cake");
        let b = db.add_record(&mut w.pages, "Cake");
        w.add_page("Cake copy", None);
        let link = db.add_relation("Inspired by", id);
        db.records
            .get_mut(&a)
            .unwrap()
            .insert(link, Value::Relation(vec![b]));
        w.collections.insert(id, db);
        let child = w.add_page("Ingredients", Some(a));
        let mut nested = Collection::new("Supplies");
        nested.parent = Some(a);
        nested.add_record(&mut w.pages, "Flour");
        let view = nested.views[0].id;
        w.collections.insert(nested.id, nested);
        let file = Arc::new(Attachment {
            name: "cake.png".into(),
            bytes: vec![1, 2, 3].into(),
        });
        let mut attachment = Block::of(BlockKind::File);
        attachment.attachment = Some(file.clone());
        w.pages.get_mut(&a).unwrap().blocks = vec![Block::in_layout(vec![
            attachment,
            Block::of(BlockKind::ChildPage { page: child }),
            Block::of(BlockKind::DatabaseView { view }),
        ])];
        w.validate()?;
        let copies = w.duplicate_records(id, &[b, a])?;
        assert_eq!(copies.len(), 2);
        let (b2, a2) = (copies[0], copies[1]);
        assert_eq!(w.item_name(b2), "Cake copy 2");
        assert_eq!(w.item_name(a2), "Cake copy 3");
        let records = &w.collections[&id].records;
        assert_eq!(records.len(), 4);
        assert_eq!(records[&a2][&link], Value::Relation(vec![b]));
        assert_eq!(records[&b2], records[&b]);
        let child2 = w.pages.values().find(|p| p.parent == Some(a2)).unwrap().id;
        assert_ne!(child2, child);
        let nested2 = w
            .collections
            .values()
            .find(|db| db.parent == Some(a2))
            .unwrap();
        assert_eq!(nested2.records.len(), 1);
        let view2 = nested2.views[0].id;
        assert_ne!(view2, view);
        let copy = &w.pages[&a2];
        assert!(
            copy.find_block(|b| b.attachment.as_ref() == Some(&file))
                .is_some()
        );
        assert!(
            copy.find_block(|b| b.kind == BlockKind::ChildPage { page: child2 })
                .is_some()
        );
        assert!(
            copy.find_block(|b| b.kind == BlockKind::DatabaseView { view: view2 })
                .is_some()
        );
        w.validate()
    }

    #[test]
    fn an_unavailable_embed_in_a_later_record_rolls_back_all_copies() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let a = db.add_record(&mut w.pages, "A");
        let b = db.add_record(&mut w.pages, "B");
        w.collections.insert(id, db);
        w.pages
            .get_mut(&b)
            .unwrap()
            .blocks
            .push(Block::of(BlockKind::DatabaseView { view: new_id() }));
        let before = w.clone();
        assert!(w.duplicate_records(id, &[a, b]).is_err());
        assert_eq!(w, before);
    }

    #[test]
    fn nested_copy_rewires_internal_links_while_preserving_external_records() -> Result<()> {
        let mut w = Workspace::default();
        let root = w.add_page("Projects", None);
        let child = w.add_page("Notes", Some(root));
        let deleted = w.add_page("Deleted", Some(root));
        w.pages.get_mut(&deleted).unwrap().trashed = true;
        let mut outside = Collection::new("Suppliers");
        let supplier = outside.add_record(&mut w.pages, "Printer");
        let mut db = Collection::new("Jobs");
        db.parent = Some(root);
        let cost = db.add_property("Cost", PropertyKind::Number);
        let related = db.add_relation("Related", db.id);
        let vendor = db.add_relation("Supplier", outside.id);
        let rollup = db.add_property("Sum", PropertyKind::Rollup);
        db.properties.last_mut().unwrap().rollup = Some(Rollup {
            relation: related,
            target: Some(cost),
            operation: RollupOperation::Sum,
        });
        db.add_property("Total", PropertyKind::Formula);
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("[Sum] * 2", |_| Ok(rollup)).unwrap());
        let a = db.add_record(&mut w.pages, "A");
        let b = db.add_record(&mut w.pages, "B");
        let c = db.add_record(&mut w.pages, "C");
        w.pages.get_mut(&c).unwrap().trashed = true;
        db.records
            .get_mut(&a)
            .unwrap()
            .insert(related, Value::Relation(vec![b, c]));
        db.records
            .get_mut(&a)
            .unwrap()
            .insert(vendor, Value::Relation(vec![supplier]));
        db.records
            .get_mut(&b)
            .unwrap()
            .insert(cost, Value::Number(5.0));
        let record_child = w.add_page("Record note", Some(a));
        let page = w.pages.get_mut(&root).unwrap();
        page.blocks[0].text = RichText::with_marks(
            "Notes",
            Marks {
                link: Some(Link::Page(child)),
                ..Default::default()
            },
        );
        page.blocks.extend([
            Block::of(BlockKind::ChildPage { page: child }),
            Block::of(BlockKind::ChildPage { page: deleted }),
            Block::of(BlockKind::DatabaseView {
                view: db.views[0].id,
            }),
            Block::of(BlockKind::PageLink {
                page: Some(supplier),
            }),
        ]);
        let original_db = db.id;
        w.collections.insert(db.id, db);
        w.collections.insert(outside.id, outside);
        w.validate()?;
        let bundle = w.capture(root, true)?;
        let copy = w.instantiate(&bundle, root, None, "Projects copy")?;
        let blocks = &w.pages[&copy].blocks;
        assert_eq!(blocks.len(), 4);
        let BlockKind::ChildPage { page: note } = blocks[1].kind else {
            panic!()
        };
        assert_ne!(note, child);
        assert_eq!(w.parent(note), Some(copy));
        assert_eq!(blocks[0].text.runs[0].marks.link, Some(Link::Page(note)));
        assert_eq!(
            blocks[3].kind,
            BlockKind::PageLink {
                page: Some(supplier)
            }
        );
        let new = w
            .collections
            .values()
            .find(|db| db.parent == Some(copy))
            .unwrap();
        assert_ne!(new.id, original_db);
        assert_eq!(
            blocks[2].kind,
            BlockKind::DatabaseView {
                view: new.views[0].id
            }
        );
        assert_eq!(new.records.len(), 2);
        let new_a = *new
            .records
            .keys()
            .find(|&id| w.pages[id].title == "A")
            .unwrap();
        assert!(
            w.pages
                .values()
                .any(|p| p.id != record_child && p.parent == Some(new_a))
        );
        assert_eq!(
            new.records[&new_a][&new.properties[3].id],
            Value::Relation(vec![supplier])
        );
        let computed = ComputedValues::for_collection(&w, new.id, &w.hidden_pages());
        assert_eq!(
            computed.value(&new.records[&new_a], new_a, new.properties[5].id),
            Some(&Value::Number(10.0))
        );
        Ok(())
    }

    #[test]
    fn database_templates_recreate_views_even_if_the_source_was_deleted() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let status = db.properties[0].id;
        let todo = db.properties[0].options[0].id;
        let a = db.add_record(&mut w.pages, "A");
        let b = db.add_record(&mut w.pages, "B");
        let board = db.views[1].id;
        assert!(db.move_board_group(board, None, Some(Some(todo))));
        assert!(db.move_board_card(board, &[a, b], b, None, Some(a)));
        let table = &mut db.views[0];
        table.set_column_width(Field::Property(status), 145.0);
        table.calculations.insert(status, Calculation::CountFilled);
        table.sorts[0].field = Field::Property(status);
        table.filters.push(Filter {
            field: Field::Property(status),
            op: Operator::Is,
            value: Some(Value::Select(todo)),
        });
        w.collections.insert(id, db);
        let empty = w.capture(id, false)?;
        let snapshot = w.capture(id, true)?;
        w = Workspace::default();
        for (bundle, has_rows) in [(empty, false), (snapshot, true)] {
            let copy = w.instantiate(&bundle, id, None, "Template")?;
            assert_ne!(copy, id);
            let db = &w.collections[&copy];
            let new_status = &db.properties[0];
            let field = Field::Property(new_status.id);
            assert_ne!(new_status.id, status);
            assert_ne!(new_status.options[0].id, todo);
            assert_ne!(db.views[1].id, board);
            assert_eq!(db.views[0].column_width(field), Some(145.0));
            assert_eq!(db.views[0].sorts[0].field, field);
            assert_eq!(
                db.views[0].filters[0].value,
                Some(Value::Select(new_status.options[0].id))
            );
            assert_eq!(
                db.views[0].calculations[&new_status.id],
                Calculation::CountFilled
            );
            assert_eq!(db.views[1].board_groups(&new_status.options)[0], None);
            assert_eq!(db.views[1].manual_order(), has_rows);
            let rows = db.rows(&w.pages, &db.views[1], &ComputedValues::default());
            if has_rows {
                assert_eq!(w.pages[&rows[0]].title, "B");
                assert_eq!(w.pages[&rows[1]].title, "A");
            } else {
                assert!(rows.is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn a_removed_external_relation_cannot_leave_a_partial_copy() -> Result<()> {
        let mut w = Workspace::default();
        let mut vendors = Collection::new("Suppliers");
        let supplier = vendors.add_record(&mut w.pages, "Printer");
        let mut jobs = Collection::new("Jobs");
        let relation = jobs.add_relation("Vendor", vendors.id);
        let job = jobs.add_record(&mut w.pages, "Proof");
        jobs.records
            .get_mut(&job)
            .unwrap()
            .insert(relation, Value::Relation(vec![supplier]));
        let source = jobs.id;
        w.collections.insert(vendors.id, vendors);
        w.collections.insert(source, jobs);
        let bundle = w.capture(source, true)?;
        w.pages.get_mut(&supplier).unwrap().trashed = true;
        w.delete_forever(Some(supplier))?;
        let before = w.clone();
        assert!(w.instantiate(&bundle, source, None, "Jobs copy").is_err());
        assert_eq!(w, before);
        Ok(())
    }

    #[test]
    fn record_templates_use_saved_values_and_reject_stale_properties_atomically() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("People");
        let id = db.id;
        let text = db.add_property("Team", PropertyKind::Text);
        let original = db.add_record(&mut w.pages, "Person");
        let default = Value::Text("Design".into());
        db.records
            .get_mut(&original)
            .unwrap()
            .insert(text, default.clone());
        w.collections.insert(id, db);
        let bundle = w.capture(original, true)?;
        w.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&original)
            .unwrap()
            .clear();
        let copy = w.instantiate(&bundle, original, None, "New person")?;
        assert_eq!(w.collections[&id].records[&copy][&text], default);
        assert_eq!(w.pages[&copy].title, "New person");
        w.delete_property(id, text)?;
        let before = w.clone();
        assert!(w.instantiate(&bundle, original, None, "Another").is_err());
        assert_eq!(w, before);
        Ok(())
    }
}
