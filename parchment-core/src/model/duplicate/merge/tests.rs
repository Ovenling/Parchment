use super::*;
use crate::{
    database::{
        PropertyKind, Schedule,
        computed::{ComputedValues, Rollup, RollupOperation},
        formula::Formula,
    },
    widgets::{Kind, connected::Synced},
};

fn workspace(name: &str) -> Workspace {
    let mut w = Workspace::default();
    w.library.workspace_id = Some(new_id());
    w.rename(name).unwrap();
    w
}

#[test]
fn keeps_duplicate_names_preserves_roots_and_excludes_trash_from_mentions_and_templates()
-> Result<()> {
    let mut dest = workspace("Team");
    let original = dest.add_page("Home", None);
    dest.library.ai_prompt = Some(original);
    dest.library.inbox = Some(original);
    dest.library.journal.folder = Some(original);
    let mut local = workspace("Private");
    let origin = local.library.workspace_id.unwrap();
    let map = |id| imported_id(origin, id);
    let root = local.add_page("Home", None);
    let child = local.add_page("Notes", Some(root));
    let secret = local.add_page("Secret", None);
    let mut task = Block::of(BlockKind::Checklist { checked: false });
    let schedule = Schedule {
        remind_minutes: Some(5),
        ..Schedule::new(chrono::NaiveDate::from_ymd_opt(2030, 1, 1).unwrap())
    };
    task.reminder = Some(schedule);
    task.text = RichText::with_marks(
        "Secret",
        Marks {
            link: Some(Link::Page(secret)),
            ..Default::default()
        },
    );
    let mut file = Block::of(BlockKind::File);
    file.attachment = Some(Arc::new(Attachment {
        name: "file".into(),
        bytes: vec![42].into(),
    }));
    local.pages.get_mut(&root).unwrap().blocks = vec![Block::in_layout(vec![
        task,
        file,
        Block::of(BlockKind::ChildPage { page: child }),
        Block::of(BlockKind::PageLink { page: Some(secret) }),
    ])];
    let template = local.save_template(root, "Daily", false)?;
    local.pages.get_mut(&secret).unwrap().trashed = true;
    local.library.ai_prompt = Some(root);
    local.library.inbox = Some(root);
    local.library.journal.folder = Some(root);
    local.library.favorites.extend([root, secret]);
    let preview = local.merge_preview();
    assert_eq!(
        preview,
        MergePreview {
            pages: 2,
            templates: 1,
            attachments: 2,
            reminders: 1,
            trash: 1,
            ..Default::default()
        }
    );
    let before = local.clone();
    let mut peer = dest.clone();
    dest.merge_from(&local, origin)?;
    peer.merge_from(&local, origin)?;
    assert_eq!(dest, peer);
    assert_eq!(local, before);
    assert_eq!(dest.name(), "Team");
    assert_eq!(dest.pages.len(), 3);
    assert_eq!(dest.item_name(original), "Home");
    assert_eq!(dest.item_name(map(root)), "Home");
    assert!(dest.pages[&original].position < dest.pages[&map(root)].position);
    assert_eq!(dest.parent(map(child)), Some(map(root)));
    assert_eq!(dest.library.ai_prompt, Some(original));
    assert_eq!(dest.library.inbox, Some(original));
    assert_eq!(dest.library.journal.folder, Some(original));
    assert_eq!(dest.library.favorites, BTreeSet::from([map(root)]));
    let page = &dest.pages[&map(root)];
    assert!(page.find_block(|b| b.reminder == Some(schedule)).is_some());
    assert!(
        page.find_block(|b| b.attachment.as_ref().is_some_and(|f| f
            .bytes
            .load()
            .unwrap()
            .as_ref()
            == [42]))
            .is_some()
    );
    assert!(!serde_json::to_string(&dest)?.contains("Secret"));
    let copy = dest.use_template(map(template), None)?;
    assert!(
        dest.pages[&copy]
            .find_block(|b| b.reminder == Some(schedule))
            .is_some()
    );
    dest.validate()
}

#[test]
fn transfers_cross_database_rollups_formulas_embeds_templates_and_disabled_rules() -> Result<()> {
    let mut source = workspace("Phone");
    let origin = source.library.workspace_id.unwrap();
    let map = |id| imported_id(origin, id);
    let mut projects = Collection::new("Projects");
    let mut costs = Collection::new("Costs");
    let total = costs.add_property("Amount", PropertyKind::Number);
    let line = costs.add_record(&mut source.pages, "Chair");
    let gone = costs.add_record(&mut source.pages, "Lamp");
    costs
        .records
        .get_mut(&line)
        .unwrap()
        .insert(total, Value::Number(3.));
    let relation = projects.add_relation("Items", costs.id);
    let reverse = costs.add_relation("Project", projects.id);
    costs.properties.last_mut().unwrap().inverse = Some(relation);
    projects.properties.last_mut().unwrap().inverse = Some(reverse);
    let rollup = projects.add_property("Spent", PropertyKind::Rollup);
    projects.properties.last_mut().unwrap().rollup = Some(Rollup {
        relation,
        target: Some(total),
        operation: RollupOperation::Sum,
    });
    let formula = projects.add_property("Double", PropertyKind::Formula);
    projects.properties.last_mut().unwrap().formula =
        Some(Formula::parse("[Spent]*2", |_| Ok(rollup)).unwrap());
    let record = projects.add_record(&mut source.pages, "Furniture");
    projects
        .records
        .get_mut(&record)
        .unwrap()
        .insert(relation, Value::Relation(vec![line, gone]));
    for id in [line, gone] {
        costs
            .records
            .get_mut(&id)
            .unwrap()
            .insert(reverse, Value::Relation(vec![record]));
    }
    let project_id = projects.id;
    let cost_id = costs.id;
    let stamp = projects.tracking.stamps[&record];
    let view = costs.views[0].id;
    source.pages.get_mut(&record).unwrap().blocks =
        vec![Block::of(BlockKind::DatabaseView { view })];
    source.collections.insert(project_id, projects);
    source.collections.insert(cost_id, costs);
    let template = source.save_template(record, "New project", false)?;
    let mut rule = Rule::new(project_id, chrono::Local::now().naive_local());
    rule.name = "Review".to_owned();
    rule.actions = vec![
        Action::Template(template),
        Action::Create {
            database: cost_id,
            title: "Pencil".into(),
        },
    ];
    source.library.automations.rules.push(rule);
    source.pages.get_mut(&gone).unwrap().trashed = true;
    assert_eq!(
        source.merge_preview(),
        MergePreview {
            databases: 2,
            records: 2,
            automations: 1,
            templates: 1,
            trash: 1,
            ..Default::default()
        }
    );
    let mut dest = workspace("Desktop");
    dest.merge_from(&source, origin)?;
    let projects = &dest.collections[&map(project_id)];
    let row = map(record);
    assert_eq!(projects.tracking.stamps[&row], stamp);
    assert_eq!(
        projects.property(map(relation)).unwrap().inverse,
        Some(map(reverse))
    );
    assert_eq!(
        projects.records[&row][&map(relation)],
        Value::Relation(vec![map(line)])
    );
    assert_eq!(
        dest.pages[&row].blocks[0].kind,
        BlockKind::DatabaseView { view: map(view) }
    );
    let computed = ComputedValues::for_collection(&dest, projects.id, &dest.hidden_pages());
    assert_eq!(
        computed.value(&projects.records[&row], row, map(formula)),
        Some(&Value::Number(6.))
    );
    let rule = &dest.library.automations.rules[0];
    assert!(!rule.enabled);
    rule.validate(&dest)?;
    let new_record = dest.use_template(map(template), None)?;
    assert_eq!(
        dest.collections[&map(project_id)].records[&new_record][&map(relation)],
        Value::Relation(vec![map(line)])
    );
    dest.validate()
}

#[test]
fn remaps_stale_targets_shared_groups_and_scoped_searches_without_affecting_local_notes()
-> Result<()> {
    let mut dest = workspace("Desktop");
    let existing = dest.add_page("Only on desktop", None);
    let mut source = workspace("Tablet");
    let origin = source.library.workspace_id.unwrap();
    let remote = source.add_page("Tablet", None);
    let state = Synced::default();
    let group = state.group;
    let mut synced = Block::of(BlockKind::Widget(Kind::Synced));
    synced.widget = Some(Arc::new(Widget::Synced(state)));
    dest.pages.get_mut(&existing).unwrap().blocks = vec![synced.clone()];
    source.pages.get_mut(&remote).unwrap().blocks = vec![
        synced,
        Block::of(BlockKind::PageLink {
            page: Some(existing),
        }),
    ];
    let query = format!("in:{remote} cake");
    let search = SavedSearch {
        name: "Baking".into(),
        query: query.clone(),
    };
    source.library.searches.insert(new_id(), search.clone());
    dest.library.searches.insert(new_id(), search);
    dest.merge_from(&source, origin)?;
    let moved = imported_id(origin, remote);
    let first = &dest.pages[&moved].blocks;
    assert_ne!(
        first[1].kind,
        BlockKind::PageLink {
            page: Some(existing)
        }
    );
    assert!(matches!(first[0].widget.as_deref(),Some(Widget::Synced(s)) if s.group!=group));
    assert!(
        dest.library
            .searches
            .values()
            .any(|s| s.name == "Baking (2)" && s.query == format!("in:{moved} cake"))
    );
    assert_eq!(
        remap_locations(&format!("\"in:{remote}\""), |_| existing),
        format!("\"in:{remote}\"")
    );
    assert_eq!(
        remap_locations(&format!("(IN:  {remote})"), |_| existing),
        format!("(IN:  {existing})")
    );
    Ok(())
}

#[test]
fn rejects_self_repeat_and_overlapping_imports_atomically() -> Result<()> {
    let mut dest = workspace("Main");
    let mut source = workspace("Phone");
    let common = workspace("Tablet");
    let tablet = common.library.workspace_id.unwrap();
    let phone = source.library.workspace_id.unwrap();
    let main = dest.library.workspace_id.unwrap();
    assert!(dest.merge_from(&dest.clone(), main).is_err());
    source.merge_from(&common, tablet)?;
    dest.merge_from(&source, phone)?;
    let before = dest.clone();
    assert!(dest.merge_from(&source, phone).is_err());
    assert!(dest.merge_from(&common, tablet).is_err());
    let mut another = workspace("Another");
    another.merge_from(&common, tablet)?;
    assert!(
        dest.merge_from(&another, another.library.workspace_id.unwrap())
            .is_err()
    );
    let mut bad = workspace("Broken");
    let hidden = Collection::new("Secret");
    let mut visible = Collection::new("Available");
    visible.add_relation("Reference", hidden.id);
    bad.library.trashed_databases.insert(hidden.id);
    bad.collections.insert(hidden.id, hidden);
    bad.collections.insert(visible.id, visible);
    assert!(
        dest.merge_from(&bad, bad.library.workspace_id.unwrap())
            .is_err()
    );
    assert_eq!(dest, before);
    Ok(())
}
