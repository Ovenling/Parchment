use super::*;
use crate::model::RichText as Body;

#[test]
fn proposed_cards_roundtrip_and_never_write_until_confirmed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = Notebook::open(&tmp.path().join("workspace"), None, false)?;
    let w = app.workspace.clone();
    let mut cards = vec![];
    let draft = json!({"kind":"generated","format":"page","title":"Packing list","text":"- **Shoes**\n- Shirts"});
    present(&app.workspace, &mut cards, &draft)?;
    assert_eq!(cards.len(), 1);
    let doc = markdown::parse(&format!("Here's a draft.\n\n{}", cards[0].fence()));
    assert_eq!(doc.embeds().next(), Some(&cards[0]));
    assert_eq!(app.workspace, w);
    let ctx = egui::Context::default();
    app.chat_action(&ctx, Action::Generate(Box::new(cards.pop().unwrap())))?;
    let page = app
        .workspace
        .pages
        .values()
        .find(|p| p.title == "Packing list")
        .unwrap();
    assert_eq!(page.blocks[0].text.plain(), "Shoes");
    assert!(app.ai.changes.is_empty());
    app.history(false);
    assert_eq!(app.workspace, w);
    Ok(())
}

#[test]
fn structured_database_and_template_drafts_are_created_locally() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = Notebook::open(&tmp.path().join("workspace"), None, false)?;
    let ctx = egui::Context::default();
    let notes = app.workspace.pages.len();
    let template = parse(
        r###"{"kind":"generated","title":"Meeting","format":"template","text":"## Minutes"}"###,
    )?;
    app.chat_action(&ctx, Action::Generate(Box::new(template)))?;
    assert_eq!(app.workspace.library.templates.len(), 1);
    assert_eq!(app.workspace.pages.len(), notes);
    let db = parse(
        r#"{"kind":"generated","format":"database","title":"Menu","columns":["Stage"],"rows":[["Pie","Baking"],["Fruit","Ready"]]}"#,
    )?;
    app.chat_action(&ctx, Action::Generate(Box::new(db)))?;
    let db = app.workspace.collections.values().next().unwrap();
    let id = db.id;
    let old = db.clone();
    let spec=parse(&json!({"kind":"database","id":id,"filters":[{"property":"Stage","op":"is","value":"Ready"}]}).to_string())?;
    let mut cards = Vec::new();
    let preview = present(&app.workspace, &mut cards, &serde_json::to_value(&spec)?)?;
    assert_eq!(preview["count"], 1);
    assert_eq!(preview["records"][0]["title"], "Fruit");
    assert_eq!(app.workspace.collections[&id], old);
    let home = app.recent_page.unwrap();
    app.navigate(Route::Page(home));
    app.chat_action(&ctx, Action::Insert(Box::new(spec)))?;
    let db = &app.workspace.collections[&id];
    let v = db.views.last().unwrap();
    assert_eq!(db.views.len(), old.views.len() + 1);
    assert_eq!(v.filters.len(), 1);
    assert!(
        matches!(app.workspace.pages[&home].blocks.last().unwrap().kind,BlockKind::DatabaseView{view} if view==v.id)
    );
    app.workspace.validate()
}

#[test]
fn editing_a_task_updates_only_its_source_and_reverts_normally() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = Notebook::open(&tmp.path().join("workspace"), None, false)?;
    let page = app.recent_page.unwrap();
    let mut task = Block::of(BlockKind::Checklist { checked: false });
    task.text = Body::from_plain("Pack socks");
    let block = task.id;
    app.workspace
        .pages
        .get_mut(&page)
        .unwrap()
        .blocks
        .push(task);
    let original = app.workspace.clone();
    let ctx = egui::Context::default();
    app.chat_action(&ctx, Action::Task(block, true))?;
    let delta = diff(&original, &app.workspace);
    assert!(delta.0.contains("[ ] Pack socks") && delta.1.contains("[x] Pack socks"));
    app.history(false);
    assert_eq!(app.workspace, original);
    app.workspace.pages.get_mut(&page).unwrap().locked = true;
    assert!(app.chat_action(&ctx, Action::Task(block, true)).is_err());
    Ok(())
}

#[test]
fn typed_cards_reject_untrusted_actions_and_hidden_ids() -> Result<()> {
    let mut w = Workspace::default();
    let page = w.add_page("Private", None);
    w.pages.get_mut(&page).unwrap().trashed = true;
    for spec in [
        json!({"kind":"bash","text":"cmd"}),
        json!({"kind":"page","id":page}),
        json!({"kind":"page","id":page,"execute":true}),
        json!({"kind":"pdf","region":[0.5,0,0.3,1]}),
    ] {
        assert!(present(&w, &mut vec![], &spec).is_err());
    }
    assert!(
        !tools::definitions()
            .iter()
            .any(|tool| tool["name"] == "show_embed")
    );
    Ok(())
}
