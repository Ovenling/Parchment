use super::*;
use crate::model::{Attachment, Marks};
use std::sync::Arc;

fn call(w: &mut Workspace, name: &str, args: Json) -> Result<Json> {
    let mut draft = w.clone();
    let out = execute(&mut draft, name, &args)?;
    draft.reconcile_relations(w);
    draft.validate()?;
    *w = draft;
    Ok(out)
}

#[test]
fn workspace_surface_has_no_shell_or_web_and_validates_parameters() {
    let all = definitions();
    let names = all
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(all.len(), names.len());
    let mut w = Workspace::default();
    for name in [
        "web_search",
        "browse",
        "bash",
        "delete_forever",
        "change_system_prompt",
    ] {
        assert!(!names.contains(name));
        assert!(execute(&mut w, name, &json!({})).is_err());
    }
    for (tool, args) in [
        ("create_page", json!({"title":"Example","path":"/foo"})),
        ("read_page", json!({"page_id":"garbage"})),
        ("list_items", json!({"limit":101})),
        ("search", json!({"query":"x".repeat(129*1024)})),
        ("edit_page", json!({"page_id":Id::new_v4()})),
    ] {
        assert!(execute(&mut w, tool, &args).is_err());
    }
    assert!(w.pages.is_empty());
}

#[test]
fn shared_page_tools_preserve_neighbouring_rich_content_and_follow_trash() -> Result<()> {
    let mut w = Workspace::default();
    let parent = w.add_page("Home", None);
    let page = call(
        &mut w,
        "create_page",
        json!({"title":"Winter projects","parent_id":parent,"text":"Café project"}),
    )?;
    let id = key(&page, "page_id")?;
    let first = w.pages[&id].blocks[0].id;
    let p = w.pages.get_mut(&id).unwrap();
    p.blocks[0].text.format(0..4, |marks| marks.bold = true);
    p.blocks[0].text.append(RichText::with_marks(
        "!",
        Marks {
            italic: true,
            ..Marks::default()
        },
    ));
    let mut file = Block::of(BlockKind::File);
    file.attachment = Some(Arc::new(Attachment {
        name: "notes.txt".into(),
        bytes: b"never export these bytes".as_slice().into(),
    }));
    p.blocks.push(file.clone());
    call(
        &mut w,
        "edit_page",
        json!({"action":"update","page_id":id,"block_id":first,"find":"project","text":"δelta"}),
    )?;
    let edited = &w.pages[&id].blocks[0];
    assert_eq!(edited.text.plain(), "Café δelta!");
    assert!(edited.text.runs[0].marks.bold);
    assert!(edited.text.runs.last().unwrap().marks.italic);
    assert_eq!(w.pages[&id].blocks[1], file);
    let added = call(
        &mut w,
        "edit_page",
        json!({"page_id":id,"action":"insert_after","kind":"checklist","text":"File receipt","block_id":first}),
    )?;
    let task = key(&added, "block_id")?;
    call(
        &mut w,
        "edit_page",
        json!({"page_id":id,"action":"update","block_id":task,"checked":true}),
    )?;
    assert_eq!(
        w.pages[&id].blocks[1].kind,
        BlockKind::Checklist { checked: true }
    );
    let summary = read_page(&w, id)?;
    assert_eq!(summary["blocks"][2]["text"], "notes.txt\n");
    assert!(!summary.to_string().contains("bytes"));
    assert_eq!(search(&w, "wp", 3)[0]["page_id"], id.to_string());
    assert_eq!(
        search(&w, "Where is the receipt?", 3)[0]["block_id"],
        task.to_string()
    );
    assert_eq!(search(&w, "receipt", 3)[0]["block_id"], task.to_string());
    call(&mut w, "trash_page", json!({"page_id":id}))?;
    assert!(read_page(&w, id).is_err());
    assert_eq!(search(&w, "receipt", 3), json!([]));
    assert_eq!(
        call(&mut w, "list_items", json!({"kind":"trash"}))?["items"][0]["id"],
        id.to_string()
    );
    call(&mut w, "restore_page", json!({"page_id":id}))?;
    call(
        &mut w,
        "edit_page",
        json!({"action":"delete_block","page_id":id,"block_id":task}),
    )?;
    assert_eq!(w.pages[&id].blocks[1], file);
    Ok(())
}

#[test]
fn reading_a_partial_embed_returns_references_without_inlining_source_text() -> Result<()> {
    let mut w = Workspace::default();
    let source = w.add_page("Plan", None);
    let target = &mut w.pages.get_mut(&source).unwrap().blocks[0];
    target.text = RichText::from_plain("Source details");
    let block = target.id;
    let owner = w.add_page("Schedule", None);
    let embed = &mut w.pages.get_mut(&owner).unwrap().blocks[0];
    embed.kind = BlockKind::PageEmbed { page: Some(source) };
    embed.embedded_blocks = vec![block];
    let data = read_page(&w, owner)?;
    assert_eq!(data["blocks"][0]["embedded_blocks"], json!([block]));
    assert!(!data.to_string().contains("Source details"));
    w.pages.get_mut(&source).unwrap().trashed = true;
    let data = read_page(&w, owner)?;
    assert!(data["blocks"][0].get("embedded_blocks").is_none());
    Ok(())
}

#[test]
fn copy_remaps_owned_items_and_move_keeps_identity_and_external_links() -> Result<()> {
    let mut w = Workspace::default();
    let parent = w.add_page("Projects", None);
    let source = w.add_page("Plan", Some(parent));
    let child = w.add_page("Step", Some(source));
    let trash = w.add_page("Removed", Some(source));
    w.pages.get_mut(&trash).unwrap().trashed = true;
    let target = w.add_page("Archive", None);
    let blocks = &mut w.pages.get_mut(&source).unwrap().blocks;
    blocks[0].kind = BlockKind::ChildPage { page: child };
    blocks.push(Block::of(BlockKind::PageLink { page: Some(child) }));
    blocks.push(Block::of(BlockKind::PageLink { page: Some(target) }));
    let mut db = Collection::new("Tasks");
    db.parent = Some(child);
    let row = db.add_record(&mut w.pages, "Draft");
    let view = db.views[0].id;
    w.pages
        .get_mut(&source)
        .unwrap()
        .blocks
        .push(Block::of(BlockKind::DatabaseView { view }));
    w.collections.insert(db.id, db);
    let before = w.clone();

    let result = call(
        &mut w,
        "copy_page",
        json!({"page_id":source,"parent_id":target}),
    )?;
    let copy = key(&result, "page_id")?;
    assert_eq!(result["source_page_id"], json!(source));
    assert_eq!(result["title"], "Plan copy");
    assert_eq!(w.parent(copy), Some(target));
    assert_eq!(w.pages.len(), before.pages.len() + 3);
    for (&id, page) in &before.pages {
        assert_eq!(w.pages[&id], *page);
    }
    let blocks = &w.pages[&copy].blocks;
    let BlockKind::ChildPage { page: nested } = blocks[0].kind else {
        panic!("Missing copied child");
    };
    assert_ne!(nested, child);
    assert_eq!(w.parent(nested), Some(copy));
    assert_eq!(blocks[1].kind, BlockKind::PageLink { page: Some(nested) });
    assert_eq!(blocks[2].kind, BlockKind::PageLink { page: Some(target) });
    let copied_db = w
        .collections
        .values()
        .find(|db| db.parent == Some(nested))
        .unwrap();
    assert_eq!(copied_db.records.len(), 1);
    assert!(!copied_db.records.contains_key(&row));
    assert_eq!(
        blocks[3].kind,
        BlockKind::DatabaseView {
            view: copied_db.views[0].id
        }
    );

    let moved = call(
        &mut w,
        "move_page",
        json!({"page_id":nested,"parent_id":parent}),
    )?;
    assert_eq!(moved["previous_parent_id"], json!(copy));
    assert_eq!(w.parent(nested), Some(parent));
    assert_eq!(w.pages[&copy].blocks.len(), 3);
    assert_eq!(
        w.pages[&copy].blocks[0].kind,
        BlockKind::PageLink { page: Some(nested) }
    );
    assert_eq!(w.parent(child), Some(source));
    call(
        &mut w,
        "edit_page",
        json!({"action":"move","page_id":nested,"parent_id":null}),
    )?;
    assert_eq!(w.parent(nested), None);
    let second = call(
        &mut w,
        "copy_page",
        json!({"page_id":source,"parent_id":null}),
    )?;
    assert_eq!(second["title"], "Plan copy 2");
    assert_eq!(w.parent(key(&second, "page_id")?), None);
    Ok(())
}

#[test]
fn page_tools_reject_invalid_destinations_and_cycles_including_through_records() -> Result<()> {
    let mut w = Workspace::default();
    let parent = w.add_page("Folder", None);
    let page = w.add_page("Source", Some(parent));
    let child = w.add_page("Child", Some(page));
    let locked = w.add_page("Locked", None);
    w.pages.get_mut(&locked).unwrap().locked = true;
    let hidden = w.add_page("Hidden", None);
    w.pages.get_mut(&hidden).unwrap().trashed = true;
    let mut db = Collection::new("Items");
    db.parent = Some(child);
    let row = db.add_record(&mut w.pages, "Item");
    w.collections.insert(db.id, db);
    let before = w.clone();
    for target in [locked, hidden, Id::new_v4()] {
        for name in ["copy_page", "move_page"] {
            assert!(execute(&mut w, name, &json!({"page_id":page,"parent_id":target})).is_err());
            assert!(execute(&mut w, name, &json!({"page_id":target,"parent_id":parent})).is_err());
        }
    }
    for target in [parent, page, child, row] {
        assert!(
            execute(
                &mut w,
                "move_page",
                &json!({"page_id":page,"parent_id":target})
            )
            .is_err()
        );
    }
    assert!(execute(&mut w, "move_page", &json!({"page_id":page})).is_err());
    assert!(
        execute(
            &mut w,
            "edit_page",
            &json!({"action":"move","page_id":page})
        )
        .is_err()
    );
    assert!(execute(&mut w, "copy_page", &json!({"page_id":page,"title":"   "})).is_err());
    assert_eq!(w, before);
    // A database can remain visible at root while its parent is in Trash.
    // Moving the ancestor into one of its records must still be rejected.
    w.pages.get_mut(&child).unwrap().trashed = true;
    assert!(!w.is_hidden(row));
    assert!(call(&mut w, "move_page", json!({"page_id":page,"parent_id":row})).is_err());
    let copy = call(&mut w, "copy_page", json!({"page_id":page}))?;
    assert_eq!(w.owned_pages(key(&copy, "page_id")?, true).count(), 1);
    w.pages.get_mut(&child).unwrap().trashed = false;
    w.pages.get_mut(&row).unwrap().locked = true;
    for name in ["copy_page", "move_page"] {
        assert!(execute(&mut w, name, &json!({"page_id":page,"parent_id":null})).is_err());
    }
    w.validate()
}

#[test]
fn record_copies_stay_in_their_database_and_respect_inverse_row_locks() -> Result<()> {
    let mut w = Workspace::default();
    let mut db = Collection::new("Tasks");
    let id = db.id;
    let field = db.add_relation("Needs", id);
    let row = db.add_record(&mut w.pages, "Task");
    let other = db.add_record(&mut w.pages, "Dependency");
    db.records
        .get_mut(&row)
        .unwrap()
        .insert(field, Value::Relation(vec![other]));
    w.collections.insert(id, db);
    let inverse = w.pair_relation(id, field, None).unwrap();
    for name in ["copy_page", "move_page"] {
        assert!(call(&mut w, name, json!({"page_id":row,"parent_id":null})).is_err());
    }
    w.pages.get_mut(&other).unwrap().locked = true;
    assert!(call(&mut w, "copy_page", json!({"page_id":row})).is_err());
    w.pages.get_mut(&other).unwrap().locked = false;
    let result = call(&mut w, "copy_page", json!({"page_id":row}))?;
    assert_eq!(result["database_id"], json!(id));
    let copy = key(&result, "page_id")?;
    let rows = &w.collections[&id].records;
    assert_eq!(rows[&copy], rows[&row]);
    assert_eq!(rows[&other][&inverse], Value::Relation(vec![row, copy]));
    Ok(())
}

#[test]
fn system_prompt_and_locked_pages_cannot_be_modified_even_via_ancestors() -> Result<()> {
    let mut w = Workspace::default();
    let home = w.add_page("Home", None);
    let child = w.add_page("Protected", Some(home));
    for prompt in [false, true] {
        w.library.ai_prompt = prompt.then_some(child);
        w.pages.get_mut(&child).unwrap().locked = !prompt;
        let before = w.clone();
        assert!(
            call(
                &mut w,
                "edit_page",
                json!({"action":"append","page_id":child,"text":"altered"})
            )
            .is_err()
        );
        assert!(call(&mut w, "trash_page", json!({"page_id":home})).is_err());
        for name in ["copy_page", "move_page"] {
            assert!(call(&mut w, name, json!({"page_id":home,"parent_id":null})).is_err());
            assert!(call(&mut w, name, json!({"page_id":child,"parent_id":null})).is_err());
        }
        assert_eq!(w, before);
    }
    w.validate()
}

#[test]
fn database_schema_record_and_computed_field_roundtrip() -> Result<()> {
    let mut w = Workspace::default();
    let db = key(
        &call(&mut w, "create_database", json!({"name":"Invoices"}))?,
        "database_id",
    )?;
    let add = |w: &mut Workspace, name: &str, kind: &str| -> Result<Id> {
        key(
            &call(
                w,
                "edit_database",
                json!({"database_id":db,"action":"add_property","name":name,"type":kind}),
            )?,
            "property_id",
        )
    };
    let price = add(&mut w, "Price", "Number")?;
    let summary = add(&mut w, "Summary", "AI summary")?;
    call(
        &mut w,
        "edit_database",
        json!({"database_id":db,"action":"add_property","name":"Total","type":"Formula","formula":"[Price] * 2"}),
    )?;
    let board = call(
        &mut w,
        "edit_database",
        json!({"database_id":db,"action":"add_view","name":"Prices","layout":"List","columns":[price]}),
    )?;
    assert_eq!(
        w.collections[&db].views.last().unwrap().columns,
        vec![price]
    );
    let id = key(
        &call(
            &mut w,
            "create_record",
            json!({"database_id":db,"title":"Shipping","fields":{"Price":15,"Status":"Done"}}),
        )?,
        "page_id",
    )?;
    let found = search(&w, "Done", 2);
    assert_eq!(found[0]["page_id"], id.to_string());
    let row = read_page(&w, id)?;
    assert_eq!(row["fields"][2]["name"], "Total");
    assert_eq!(row["fields"][2]["value"], "30");
    call(
        &mut w,
        "edit_record",
        json!({"database_id":db,"page_id":id,"fields":{"Price":8}}),
    )?;
    let data = call(&mut w, "read_database", json!({"database_id":db}))?;
    assert_eq!(data["records"][0]["fields"][2]["value"], "16");
    let before = w.clone();
    for fields in [
        json!({"Price":42,"Status":"Invalid choice"}),
        json!({"Total":12}),
        json!({summary.to_string():"fake"}),
    ] {
        assert!(
            call(
                &mut w,
                "edit_record",
                json!({"database_id":db,"page_id":id,"fields":fields})
            )
            .is_err()
        );
        assert_eq!(w, before);
    }
    assert!(
        call(
            &mut w,
            "edit_database",
            json!({"database_id":db,"action":"delete_property","property_id":price})
        )
        .is_err()
    );
    call(
        &mut w,
        "edit_database",
        json!({"database_id":db,"action":"delete_view","view_id":board["view_id"]}),
    )?;
    w.validate()
}
