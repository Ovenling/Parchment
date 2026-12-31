use super::*;
use crate::storage::Store;

#[test]
fn batch_trash_preserves_record_contents_and_previous_child_trash_state() -> Result<()> {
    let mut w = Workspace::default();
    let mut db = Collection::new("Tasks");
    let id = db.id;
    let a = db.add_record(&mut w.pages, "A");
    let b = db.add_record(&mut w.pages, "B");
    let c = db.add_record(&mut w.pages, "C");
    let child = w.add_page("Notes", Some(a));
    let deleted = w.add_page("Deleted", Some(a));
    w.pages.get_mut(&deleted).unwrap().trashed = true;
    w.library.favorites.insert(a);
    let related = db.add_relation("Related", id);
    db.records
        .get_mut(&c)
        .unwrap()
        .insert(related, Value::Relation(vec![a, b]));
    w.collections.insert(id, db);
    let original = w.clone();
    w.trash_records(id, &[b, a])?;
    assert_eq!(w.hidden_pages(), BTreeSet::from([a, b, child, deleted]));
    assert_eq!(w.collections[&id], original.collections[&id]);
    w.restore_item(a);
    assert_eq!(w.hidden_pages(), BTreeSet::from([b, deleted]));
    w.restore_item(b);
    assert_eq!(w, original);
    Ok(())
}

#[test]
fn both_batch_actions_reject_invalid_selections_before_mutating_any_record() {
    let mut w = Workspace::default();
    let mut db = Collection::new("Tasks");
    let mut other = Collection::new("Recipes");
    let id = db.id;
    let a = db.add_record(&mut w.pages, "Task");
    let hidden = db.add_record(&mut w.pages, "Old task");
    let foreign = other.add_record(&mut w.pages, "Bread");
    w.pages.get_mut(&hidden).unwrap().trashed = true;
    w.collections.insert(id, db);
    w.collections.insert(other.id, other);
    let before = w.clone();
    for selection in [
        vec![],
        vec![a, a],
        vec![a, foreign],
        vec![a, hidden],
        vec![a, new_id()],
    ] {
        assert!(w.trash_records(id, &selection).is_err());
        assert!(w.duplicate_records(id, &selection).is_err());
        assert_eq!(w, before);
    }
    w.library.trashed_databases.insert(id);
    assert!(w.trash_records(id, &[a]).is_err());
    assert!(w.duplicate_records(id, &[a]).is_err());
}

#[test]
fn snapshots_keep_their_own_media_and_survive_source_deletion_and_backup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut store, empty, _) = Store::open(&dir.path().join("notes.sqlite3"))?;
    let mut w = Workspace::default();
    let id = w.add_page("Brief", None);
    let sub = w.add_page("Plan", Some(id));
    let mut file = Block::of(BlockKind::File);
    file.attachment = Some(Arc::new(Attachment {
        name: "brief.pdf".into(),
        bytes: vec![10, 0, 255].into(),
    }));
    w.pages.get_mut(&id).unwrap().cover = Some(vec![0, 2].into());
    w.pages.get_mut(&sub).unwrap().blocks.push(file);
    let t = w.save_template(id, "New brief", true)?;
    w.library.favorites.insert(id);
    store.save(&empty, &w, Some(id))?;
    let previous = w.clone();
    w.pages.get_mut(&id).unwrap().trashed = true;
    w.delete_forever(Some(id))?;
    assert!(w.pages.is_empty() && w.library.favorites.is_empty());
    w.library.templates.get_mut(&t).unwrap().name = "Weekly brief".into();
    store.save(&previous, &w, None)?;
    let backup = dir.path().join("backup");
    let copy = dir.path().join("copy");
    store.backup_to(&backup)?;
    Store::restore_to(&backup, &copy)?;
    let (mut store, mut reopened, _) = Store::open(&copy)?;
    assert_eq!(w, reopened);
    let root = reopened.use_template(t, None)?;
    let child = reopened
        .pages
        .values()
        .find(|p| p.parent == Some(root))
        .unwrap();
    assert_eq!(reopened.item_name(root), "Weekly brief");
    assert_eq!(reopened.pages[&root].cover, previous.pages[&id].cover);
    assert_eq!(
        child.blocks[1].attachment,
        previous.pages[&sub].blocks[1].attachment
    );
    reopened.library.templates.remove(&t);
    store.save(&w, &reopened, Some(root))?;
    drop(store);
    assert_eq!(Store::open(&copy)?.1, reopened);
    Ok(())
}

#[test]
fn trashing_databases_preserves_individually_deleted_records_and_favorites() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("workspace");
    let (mut store, empty, _) = Store::open(&path)?;
    let mut w = Workspace::default();
    let mut db = Collection::new("Activities");
    let id = db.id;
    let a = db.add_record(&mut w.pages, "Bake");
    let child = w.add_page("Recipe", Some(a));
    let b = db.add_record(&mut w.pages, "Wash");
    w.pages.get_mut(&b).unwrap().trashed = true;
    w.collections.insert(id, db);
    let template = w.save_template(a, "Routine", true)?;
    w.library.favorites.extend([id, a, child]);
    w.library.trashed_databases.insert(id);
    assert!(w.use_template(template, None).is_err());
    assert!(w.duplicate(id, true).is_err());
    assert_eq!(w.hidden_pages(), BTreeSet::from([a, b, child]));
    store.save(&empty, &w, None)?;
    drop(store);
    let (_, mut reopened, _) = Store::open(&path)?;
    assert_eq!(w, reopened);
    reopened.restore_item(id);
    assert_eq!(reopened.hidden_pages(), BTreeSet::from([b]));
    let record = reopened.use_template(template, None)?;
    assert!(reopened.collections[&id].records.contains_key(&record));
    assert_eq!(reopened.library.favorites, BTreeSet::from([id, a, child]));
    w.delete_forever(None)?;
    assert_eq!(w, Workspace::default());
    Ok(())
}

#[test]
fn permanent_deletion_cleans_live_and_snapshot_links_but_keeps_owned_data() -> Result<()> {
    let mut w = Workspace::default();
    let home = w.add_page("Index", None);
    let mut a = Collection::new("Projects");
    let mut b = Collection::new("Suppliers");
    let supplier = b.add_record(&mut w.pages, "Lamp repair");
    let relation = a.add_relation("Vendors", b.id);
    let project = a.add_record(&mut w.pages, "Lamp");
    a.records
        .get_mut(&project)
        .unwrap()
        .insert(relation, Value::Relation(vec![supplier]));
    let projects = a.id;
    let suppliers = b.id;
    w.pages
        .get_mut(&home)
        .unwrap()
        .blocks
        .push(Block::of(BlockKind::DatabaseView {
            view: b.views[0].id,
        }));
    w.collections.insert(a.id, a);
    w.collections.insert(b.id, b);
    let owned = w.save_template(suppliers, "Directory", true)?;
    let external = w.save_template(home, "Dashboard", true)?;
    let task = w.save_template(project, "Make", true)?;
    w.pages.get_mut(&supplier).unwrap().trashed = true;
    w.delete_forever(Some(supplier))?;
    assert!(w.collections[&projects].records[&project].is_empty());
    let created = w.use_template(task, None)?;
    assert!(w.collections[&projects].records[&created].is_empty());
    w.library.trashed_databases.insert(suppliers);
    let before = w.clone();
    assert!(w.delete_forever(Some(suppliers)).is_err());
    assert_eq!(w, before);
    w.delete_property(projects, relation)?;
    w.delete_forever(Some(suppliers))?;
    assert_eq!(w.pages[&home].blocks.len(), 1);
    let new_home = w.use_template(external, None)?;
    assert_eq!(w.pages[&new_home].blocks.len(), 1);
    let new_db = w.use_template(owned, None)?;
    assert_eq!(w.collections[&new_db].records.len(), 1);
    w.validate()
}
