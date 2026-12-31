use crate::{
    database::{
        Collection, Layout, PropertyKind, Value,
        computed::{Rollup, RollupOperation},
        formula::Formula,
    },
    model::{Block, BlockKind, CalloutTone, Id, Page, RichText, Workspace},
};

fn text(kind: BlockKind, content: &str) -> Block {
    let mut block = Block::of(kind);
    block.text = RichText::from_plain(content);
    block
}

pub(super) fn populate(workspace: &mut Workspace) -> Id {
    let mut winter = None;
    for (position, (name, icon)) in [
        ("Home", "house"),
        ("Winter projects", "folder"),
        ("Recipes", "chef-hat"),
        ("Reading list", "book-open"),
        ("Ideas", "lightbulb"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = workspace.add_page(name, None);
        let page = workspace.pages.get_mut(&id).unwrap();
        page.icon = Some(icon.into());
        page.position = position as i64;
        if name == "Winter projects" {
            winter = Some(id);
        }
    }

    let mut suppliers = Collection::new("Suppliers");
    suppliers.icon = Some("truck".into());
    suppliers.parent = winter;
    suppliers.position = 1;
    let invoice = suppliers.add_property("Invoice", PropertyKind::Number);
    suppliers.properties.last_mut().unwrap().currency = Some("€".into());

    let mut projects = Collection::new("Projects");
    projects.parent = winter;
    let status = projects.properties[0].id;
    projects.properties[0].options[0].name = "Planned".into();
    let budget = projects.add_property("Budget", PropertyKind::Number);
    let relation = projects.add_relation("Suppliers", suppliers.id);
    projects.properties.last_mut().unwrap().hidden_in_record = true;
    let spent = projects.add_property("Spent", PropertyKind::Rollup);
    projects.properties.last_mut().unwrap().rollup = Some(Rollup {
        relation,
        target: Some(invoice),
        operation: RollupOperation::Sum,
    });
    let left = projects.add_property("Left", PropertyKind::Formula);
    projects.properties.last_mut().unwrap().formula = Some(
        Formula::parse("[Budget] - [Spent]", |name| match name {
            "Budget" => Ok(budget),
            "Spent" => Ok(spent),
            _ => Err("Unknown property".to_owned()),
        })
        .expect("built-in example formula"),
    );
    for property in &mut projects.properties {
        if property.kind.is_numeric() {
            property.currency = Some("€".into());
        }
    }
    let date = projects.add_property("Due", PropertyKind::Date);
    projects.properties.last_mut().unwrap().hidden_in_record = true;
    projects.add_view("Calendar", Layout::Calendar);
    for view in &mut projects.views {
        view.columns = vec![status, spent, left];
        view.sorts.clear();
    }

    let mut recipe = None;
    let today = chrono::Local::now().date_naive();
    for (position, (name, state, amount, paid, supplier)) in [
        ("Recipe notebook", 1, 80., 48., "The Bindery"),
        ("Kitchen shelves", 0, 120., 0., "Timber yard"),
        ("Holiday photos", 1, 40., 22., "Photo lab"),
        ("Linen curtains", 0, 60., 0., "Fabric shop"),
        ("Desk lamp", 2, 40., 35., "Lamp repair"),
        ("Herb planters", 2, 30., 24., "Garden centre"),
        ("Winter wreath", 2, 20., 18., "Florist"),
        ("Print storage", 0, 45., 0., "Art supplies"),
    ]
    .into_iter()
    .enumerate()
    {
        let vendor = suppliers.add_record(&mut workspace.pages, supplier);
        suppliers
            .records
            .get_mut(&vendor)
            .unwrap()
            .insert(invoice, Value::Number(paid));
        let id = projects.add_record(&mut workspace.pages, name);
        let values = projects.records.get_mut(&id).unwrap();
        values.insert(
            status,
            Value::Select(projects.properties[0].options[state].id),
        );
        values.insert(budget, Value::Number(amount));
        values.insert(relation, Value::Relation(vec![vendor]));
        values.insert(
            date,
            Value::Date(today + chrono::Days::new(position as u64)),
        );
        let page = workspace.pages.get_mut(&id).unwrap();
        page.position = position as i64;
        if position == 0 {
            recipe = Some(id);
            page.cover = Some(
                include_bytes!("../../assets/recipe-notebook.png")
                    .as_slice()
                    .into(),
            );
            page.blocks = [
                (BlockKind::Heading2, "Binding notes"),
                (BlockKind::Paragraph, "Keep the handwritten cards intact. Bind the scans into a book that opens flat on the kitchen counter."),
                (BlockKind::Checklist { checked: true }, "Choose the cover cloth"),
                (BlockKind::Checklist { checked: false }, "Print a test spread"),
                (BlockKind::Checklist { checked: false }, "Punch the binding holes"),
            ].into_iter().map(|(kind, content)| text(kind, content)).collect();
        }
    }
    workspace.collections.insert(projects.id, projects);
    workspace.collections.insert(suppliers.id, suppliers);
    add_mind_map(workspace);
    recipe.expect("example has a first record")
}

/// A fixed identity lets an existing example receive the same page once.
/// Renaming it or moving it to Trash must not create a second copy.
pub(super) fn add_mind_map(workspace: &mut Workspace) -> Id {
    use BlockKind::*;
    const ID: Id = Id::from_u128(0xe7e45987_a9d4464c_9bd44e3d_8b589373);
    if workspace.pages.contains_key(&ID) {
        return ID;
    }

    let projects = workspace
        .collections
        .values()
        .find(|db| db.name == "Projects" && !workspace.is_hidden(db.id));
    let record = |name: &str| {
        let page = projects?.records.keys().copied().find(|id| {
            workspace.pages.get(id).is_some_and(|p| p.title == name) && !workspace.is_hidden(*id)
        })?;
        Some(Block::of(PageEmbed { page: Some(page) }))
    };
    let done = Checklist { checked: true };
    let todo = Checklist { checked: false };
    let tip = Callout {
        tone: CalloutTone::Tip,
    };
    let mut page = Page::new_mind_map("Winter open house");
    page.id = ID;
    page.icon = Some("git-fork".into());
    page.position = 5;
    page.blocks = vec![
        text(Heading1, &page.title),
        text(Paragraph, "Saturday · 4–8 pm"),
    ];
    let map = page.mind_map.as_mut().unwrap();
    let root = map.root;
    map.nodes[0].size = Some([236, 80]);

    // First-level branches alternate between the right and left of the topic.
    let mut branch = |parent, first, more: Vec<Block>| {
        let id = page.add_map_node(parent, first).unwrap();
        let map = page.mind_map.as_mut().unwrap();
        for block in more {
            map.owners.insert(block.id, id);
            page.blocks.push(block);
        }
        id
    };
    let kitchen = branch(
        root,
        text(Heading2, "From the kitchen"),
        vec![
            text(Bullet, "Cardamom buns"),
            text(Bullet, "Spiced pear cider"),
        ],
    );
    let guests = branch(
        root,
        text(Heading2, "Guest list"),
        vec![
            text(Paragraph, "10 yes · 2 maybe"),
            text(todo, "Check with Jo"),
        ],
    );
    let door = branch(
        root,
        text(Heading2, "At the door"),
        vec![
            text(done, "Clear the coat rack"),
            text(todo, "Light the lanterns"),
        ],
    );
    let table = branch(
        root,
        text(Heading2, "Around the table"),
        vec![
            text(done, "Borrow two chairs"),
            text(todo, "Write place cards"),
        ],
    );

    if let Some(recipe) = record("Recipe notebook") {
        branch(kitchen, recipe, vec![]);
    }
    branch(
        kitchen,
        text(Heading3, "Cider for twelve"),
        vec![
            text(Numbered, "Slice two oranges"),
            text(Numbered, "Simmer for 20 min"),
        ],
    );
    branch(
        guests,
        text(Heading3, "Invitation"),
        vec![text(Quote, "Bring a family recipe.")],
    );
    branch(
        guests,
        text(Heading3, "Recipe swap"),
        vec![
            text(tip, "One card per guest"),
            text(todo, "Set out ink pens"),
        ],
    );
    if let Some(wreath) = record("Winter wreath") {
        branch(door, wreath, vec![text(Paragraph, "Tie on a velvet bow")]);
    }
    if let Some(herbs) = record("Herb planters") {
        branch(table, herbs, vec![text(Paragraph, "Rosemary at each seat")]);
    }
    if let Some(view) = projects.and_then(|db| db.views.first()) {
        branch(
            table,
            text(Heading3, "Budget & receipts"),
            vec![Block::of(DatabaseView { view: view.id })],
        );
    }
    workspace.pages.insert(ID, page);
    ID
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::computed::ComputedValues, storage::Store};

    #[test]
    fn adding_the_map_preserves_existing_notes_and_respects_renames_and_trash() -> anyhow::Result<()>
    {
        let mut workspace = Workspace::default();
        populate(&mut workspace);
        let sample = add_mind_map(&mut workspace);
        workspace.pages.remove(&sample);
        let user_map = Page::new_mind_map("Winter open house");
        workspace.pages.insert(user_map.id, user_map);
        let before = workspace.clone();

        assert_eq!(add_mind_map(&mut workspace), sample);
        workspace.validate()?;
        let mut without_sample = workspace.clone();
        without_sample.pages.remove(&sample);
        assert_eq!(without_sample, before);

        let page = workspace.pages.get_mut(&sample).unwrap();
        page.title = "My party".into();
        page.trashed = true;
        let edited = workspace.clone();
        assert_eq!(add_mind_map(&mut workspace), sample);
        assert_eq!(workspace, edited);
        Ok(())
    }

    #[test]
    fn example_reopens_with_the_cover_and_live_totals() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("projects.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut workspace = Workspace::default();
        let recipe = populate(&mut workspace);
        store.save(&empty, &workspace, Some(recipe))?;
        let (_, reopened, page) = Store::open(&path)?;
        assert_eq!(page, Some(recipe));
        assert_eq!(reopened, workspace);
        let projects = reopened
            .collections
            .values()
            .find(|db| db.name == "Projects")
            .unwrap();
        let sample = reopened
            .pages
            .values()
            .find(|p| p.title == "Winter open house")
            .unwrap();
        let map = sample.mind_map.as_ref().unwrap();
        assert_eq!(map.nodes.len(), 12);
        let embeds: Vec<_> = sample
            .blocks
            .iter()
            .filter_map(|block| {
                if let BlockKind::PageEmbed { page: Some(target) } = block.kind {
                    assert_ne!(map.owner(block.id), map.root);
                    Some(target)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(embeds.len(), 3);
        assert!(embeds.contains(&recipe));
        assert!(embeds.iter().all(|id| projects.records.contains_key(id)));
        assert!(sample.blocks.iter().any(|b| matches!(b.kind,
            BlockKind::DatabaseView { view } if view == projects.views[0].id)));
        let computed =
            ComputedValues::for_collection(&reopened, projects.id, &reopened.hidden_pages());
        let rows = projects.rows(&reopened.pages, &projects.views[0], &computed);
        assert_eq!(rows[0], recipe);
        assert_eq!(rows.len(), 8);
        let left = projects
            .properties
            .iter()
            .find(|p| p.name == "Left")
            .unwrap();
        assert_eq!(
            computed.value(&projects.records[&recipe], recipe, left.id),
            Some(&Value::Number(32.))
        );
        Ok(())
    }
}
