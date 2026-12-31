//! A user-initiated list of local operations. Stage the entire run on one
//! snapshot so a changed schema or removed template can never leave half a run.
use crate::{
    database::{Collection, Property, PropertyKind, Value},
    model::{Block, BlockKind, Id, Link, Workspace},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_STEPS: usize = 32;

#[derive(Debug)]
pub struct FailedStep {
    pub index: usize,
    label: &'static str,
}

impl std::fmt::Display for FailedStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Step {} · {}", self.index + 1, self.label)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub label: String,
    pub steps: Vec<Step>,
    pub open_created: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Step {
    Create {
        database: Option<Id>,
        title: String,
    },
    Template {
        id: Option<Id>,
        insert: bool,
    },
    Set {
        target: Target,
        property: Option<Id>,
        value: Input,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Current,
    Latest,
    Record(Id),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Input {
    Clear,
    Text(String),
    Check(bool),
    Choice(Option<Id>),
    Many(Vec<Id>),
    Today,
}

pub fn database_of(workspace: &Workspace, id: Id) -> Option<&Collection> {
    workspace
        .collections
        .values()
        .find(|db| db.records.contains_key(&id))
}

impl State {
    pub fn search_text(&self) -> String {
        self.label.clone()
    }

    pub fn remap(&mut self, map: impl Fn(Id) -> Id + Copy) {
        for step in &mut self.steps {
            match step {
                Step::Create { database, .. } => *database = database.map(map),
                Step::Set {
                    target,
                    property,
                    value,
                } => {
                    if let Target::Record(id) = target {
                        *id = map(*id);
                    }
                    *property = property.map(map);
                    match value {
                        Input::Choice(choice) => *choice = choice.map(map),
                        Input::Many(ids) => {
                            for id in ids {
                                *id = map(*id);
                            }
                        }
                        _ => {}
                    }
                }
                Step::Template { id, .. } => *id = id.map(map),
            }
        }
    }

    pub fn run(&self, workspace: &mut Workspace, owner: Id, button: Id) -> Result<Option<Id>> {
        ensure!(
            !workspace.pages.get(&owner).is_some_and(|page| page.locked),
            "Unlock the page before running its actions"
        );
        ensure!(
            !workspace.is_hidden(owner),
            "The button’s page is unavailable"
        );
        ensure!(
            (1..=MAX_STEPS).contains(&self.steps.len()),
            "A button needs between 1 and {MAX_STEPS} steps"
        );
        let mut next = workspace.clone();
        let mut last_created = None;
        let mut latest_record = None;
        let mut blocks = Vec::new();
        for (i, step) in self.steps.iter().enumerate() {
            let created = step
                .apply(&mut next, owner, latest_record, &mut blocks)
                .with_context(|| FailedStep {
                    index: i,
                    label: step.name(),
                })?;
            if let Some(id) = created {
                last_created = Some(id);
                if database_of(&next, id).is_some() {
                    latest_record = Some(id);
                }
            }
        }
        if !blocks.is_empty() {
            let page = next
                .pages
                .get_mut(&owner)
                .and_then(|p| p.containing(button))
                .context("The button was removed")?;
            let i = page
                .blocks
                .iter()
                .position(|b| b.id == button)
                .context("Missing button")?;
            let depth = page.blocks[i].depth;
            let owner = page.mind_map.as_ref().map(|map| map.owner(button));
            let pos = i
                + 1
                + page.blocks[i + 1..]
                    .iter()
                    .take_while(|b| {
                        b.depth > depth
                            && page.mind_map.as_ref().map(|map| map.owner(b.id)) == owner
                    })
                    .count();
            if let Some(map) = &mut page.mind_map
                && let Some(node) = owner.filter(|id| *id != map.root)
            {
                map.owners.extend(blocks.iter().map(|b| (b.id, node)));
            }
            for block in &mut blocks {
                block.depth = block
                    .depth
                    .checked_add(depth)
                    .context("Template nesting is too deep")?;
            }
            page.blocks.splice(pos..pos, blocks);
        }
        next.reconcile_relations(workspace);
        next.validate()
            .context("A property or link has changed. Check the button steps")?;
        *workspace = next;
        Ok(last_created.filter(|_| self.open_created))
    }
}

impl Step {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Create { .. } => "Create record",
            Self::Template { insert: false, .. } => "Create from template",
            Self::Template { insert: true, .. } => "Insert template here",
            Self::Set { .. } => "Set property",
        }
    }

    fn apply(
        &self,
        w: &mut Workspace,
        owner: Id,
        latest: Option<Id>,
        blocks: &mut Vec<Block>,
    ) -> Result<Option<Id>> {
        match self {
            Step::Create { database, title } => {
                let db = database.context("Choose a database")?;
                ensure!(!w.is_hidden(db), "Restore the database or choose another");
                let db = w
                    .collections
                    .get_mut(&db)
                    .context("Database no longer exists")?;
                Ok(Some(db.add_record(&mut w.pages, title)))
            }
            Step::Template { id, insert } => {
                let id = id.context("Choose a template")?;
                if !insert {
                    return w.use_template(id, None).map(Some);
                }
                let template = w
                    .library
                    .templates
                    .get(&id)
                    .context("Template was removed")?;
                ensure!(
                    template.record_collection().is_none() && !template.database(),
                    "Choose a page template to insert"
                );
                // Keep a map's topology intact by embedding the new map in place.
                if template
                    .bundle
                    .pages
                    .get(&template.source)
                    .is_some_and(|p| p.mind_map.is_some())
                {
                    let root = w.use_template(id, Some(owner))?;
                    blocks.push(Block::of(BlockKind::PageEmbed { page: Some(root) }));
                    return Ok(None);
                }
                // Instantiate normally, then adopt the new root's children and
                // redirect its self-links before moving its blocks into this page.
                let existing: std::collections::BTreeSet<_> = w.pages.keys().copied().collect();
                let root = w.use_template(id, None)?;
                let map = |id| if id == root { owner } else { id };
                for page in w
                    .pages
                    .values_mut()
                    .filter(|page| !existing.contains(&page.id))
                {
                    page.parent = page.parent.map(map);
                    page.visit_blocks_mut(&mut |block| {
                        if let BlockKind::PageLink { page: Some(target) }
                        | BlockKind::PageEmbed { page: Some(target) } = &mut block.kind
                        {
                            *target = map(*target);
                        }
                        for run in &mut block.text.runs {
                            if let Some(Link::Page(target)) = &mut run.marks.link {
                                *target = map(*target);
                            }
                        }
                        if let Some(widget) = &mut block.widget
                            && widget.panels().is_empty()
                        {
                            Arc::make_mut(widget).remap(map);
                        }
                    });
                }
                for db in w.collections.values_mut() {
                    db.parent = db.parent.map(map);
                }
                blocks.extend(
                    w.pages
                        .remove(&root)
                        .context("Missing template content")?
                        .blocks,
                );
                Ok(None)
            }
            Step::Set {
                target,
                property,
                value,
            } => {
                let record = match target {
                    Target::Current => owner,
                    Target::Latest => latest.context("Add a create record step above this step")?,
                    Target::Record(page) => *page,
                };
                ensure!(!w.is_hidden(record), "Restore the record or choose another");
                let id = property.context("Choose a property")?;
                let db = database_of(w, record).context("The target is not a database record")?;
                let prop = db
                    .property(id)
                    .filter(|p| {
                        !p.archived && !p.kind.is_read_only() && p.kind != PropertyKind::Files
                    })
                    .context("Choose an editable property")?;
                let next = value.resolve(prop)?;
                if let Some(Value::Relation(ids)) = &next {
                    ensure!(
                        ids.iter().all(|id| !w.is_hidden(*id)),
                        "A linked record is in Trash"
                    );
                }
                let cells = w
                    .collections
                    .values_mut()
                    .find_map(|db| db.records.get_mut(&record))
                    .context("Missing record")?;
                if let Some(next) = next {
                    cells.insert(id, next);
                } else {
                    cells.remove(&id);
                }
                Ok(None)
            }
        }
    }
}

impl Input {
    pub fn initial(kind: PropertyKind) -> Self {
        match kind {
            PropertyKind::Checkbox => Self::Check(true),
            PropertyKind::Select => Self::Choice(None),
            PropertyKind::MultiSelect | PropertyKind::Relation => Self::Many(vec![]),
            PropertyKind::Date => Self::Today,
            _ => Self::Text(String::new()),
        }
    }

    fn resolve(&self, prop: &Property) -> Result<Option<Value>> {
        let v = match (self, prop.kind) {
            (Self::Clear, _) => return Ok(None),
            (Self::Check(b), PropertyKind::Checkbox) => Value::Checkbox(*b),
            (Self::Choice(id), PropertyKind::Select) => {
                Value::Select(id.context("Choose an option")?)
            }
            (Self::Many(ids), PropertyKind::MultiSelect) => Value::MultiSelect(ids.clone()),
            (Self::Many(ids), PropertyKind::Relation) => Value::Relation(ids.clone()),
            (Self::Today, PropertyKind::Date) => Value::Date(chrono::Local::now().date_naive()),
            (Self::Text(s), kind) => {
                Value::parse(kind, s).context("Enter a valid property value")?
            }
            _ => bail!("Property type changed. Choose a new value"),
        };
        Ok(Some(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RichText;

    #[test]
    fn create_then_set_is_atomic_including_invalid_targets() -> Result<()> {
        let mut w = Workspace::default();
        let page = w.add_page("Home", None);
        let button = w.pages[&page].blocks[0].id;
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let done = db.add_property("Done", PropertyKind::Checkbox);
        w.collections.insert(id, db);
        let mut action = State {
            label: "Make coffee".into(),
            open_created: true,
            steps: vec![
                Step::Create {
                    database: Some(id),
                    title: "Brew".into(),
                },
                Step::Set {
                    target: Target::Latest,
                    property: Some(done),
                    value: Input::Check(true),
                },
            ],
        };
        let record = action.run(&mut w, page, button)?.unwrap();
        assert_eq!(
            w.collections[&id].records[&record][&done],
            Value::Checkbox(true)
        );
        let before = w.clone();
        action.steps.push(Step::Set {
            target: Target::Current,
            property: Some(done),
            value: Input::Clear,
        });
        assert!(action.run(&mut w, page, button).is_err());
        assert_eq!(w, before);
        Ok(())
    }

    #[test]
    fn record_template_sets_the_latest_target_without_editing_the_original() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let source = db.add_record(&mut w.pages, "Review");
        let button = w.pages[&source].blocks[0].id;
        let database = db.id;
        let done = db.add_property("Done", PropertyKind::Checkbox);
        w.collections.insert(database, db);
        let template = w.save_template(source, "Task", true)?;
        let action = State {
            label: "Duplicate and finish".into(),
            steps: vec![
                Step::Template {
                    id: Some(template),
                    insert: false,
                },
                Step::Set {
                    target: Target::Latest,
                    property: Some(done),
                    value: Input::Check(true),
                },
            ],
            open_created: true,
        };
        let original = w.collections[&database].records[&source].clone();
        let new = action.run(&mut w, source, button)?.unwrap();
        let records = &w.collections[&database].records;
        assert_ne!(source, new);
        assert_eq!(records[&source], original);
        assert_eq!(records[&new][&done], Value::Checkbox(true));
        w.validate()
    }

    #[test]
    fn inserting_a_mind_map_template_keeps_its_tree_and_the_buttons_node() -> Result<()> {
        let mut w = Workspace::default();
        let mut page = crate::model::Page::new_mind_map("Outline");
        let owner = page.id;
        let root = page.mind_map.as_ref().unwrap().root;
        let block = Block::of(BlockKind::Paragraph);
        let button = block.id;
        let node = page.add_map_node(root, block).unwrap();
        w.pages.insert(owner, page);
        let template = w.save_template(owner, "Map", true)?;
        let action = State {
            steps: vec![Step::Template {
                id: Some(template),
                insert: true,
            }],
            ..State::default()
        };
        action.run(&mut w, owner, button)?;
        let page = &w.pages[&owner];
        let embed = &page.blocks[2];
        assert_eq!(page.mind_map.as_ref().unwrap().owner(embed.id), node);
        let BlockKind::PageEmbed { page: Some(target) } = embed.kind else {
            panic!("missing map")
        };
        assert_eq!(w.parent(target), Some(owner));
        assert_eq!(w.pages[&target].mind_map.as_ref().unwrap().nodes.len(), 2);
        w.validate()
    }

    #[test]
    fn inserted_template_adopts_subpages_and_preserves_insertion_order() -> Result<()> {
        let mut w = Workspace::default();
        let owner = w.add_page("Home", None);
        let button = w.pages[&owner].blocks[0].id;
        let source = w.add_page("Routine", None);
        let child = w.add_page("Nested", Some(source));
        let page = w.pages.get_mut(&source).unwrap();
        page.blocks[0].text = RichText::from_plain("Write");
        page.blocks
            .push(Block::of(BlockKind::ChildPage { page: child }));
        let t = w.save_template(source, "Routine", true)?;
        let step = Step::Template {
            id: Some(t),
            insert: true,
        };
        let action = State {
            label: "Add".into(),
            steps: vec![step.clone(), step],
            open_created: false,
        };
        action.run(&mut w, owner, button)?;
        let body = &w.pages[&owner].blocks;
        assert_eq!(body.len(), 5);
        assert_eq!(body[1].text.plain(), "Write");
        assert_eq!(body[3].text.plain(), "Write");
        assert_ne!(body[2].kind, body[4].kind);
        // The source and its original child are intact alongside the two copies.
        assert_eq!(w.pages[&child].parent, Some(source));
        assert_eq!(
            w.pages.values().filter(|p| p.parent == Some(owner)).count(),
            2
        );
        assert_eq!(w.pages.len(), 5);
        w.validate()
    }
}
