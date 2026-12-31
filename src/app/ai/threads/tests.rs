use super::*;
use list::Command;

fn open(path: &std::path::Path, endpoint: &str) -> Result<Notebook> {
    let mut app = Notebook::open(path, None, false)?;
    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
    app.preferences.ai.chatgpt = false;
    app.preferences.ai.endpoint = endpoint.into();
    app.preferences.ai.model = "local".into();
    Ok(app)
}

const LOCAL: &str = "http://127.0.0.1:8080/v1";

#[test]
fn interrupted_photo_chat_continues_after_reopening_and_backup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos");
    let backup = dir.path().join("copy");
    let ctx = egui::Context::default();
    let mut app = open(&path, LOCAL)?;
    app.rich_line(
        "You",
        "Photo",
        None,
        &["sample-image".to_owned()],
        vec![],
        vec![],
    );
    app.write_chat(true)?;
    let id = app.ai.threads.current().unwrap();
    app.choose_chat(&ctx, Command::Pin(id, true))?;
    drop(app);
    let mut app = open(&path, LOCAL)?;
    app.load_chats(&ctx);
    assert_eq!(app.ai.log.len(), 2);
    assert_eq!(app.ai.log[1].label, "Interrupted");
    app.ai.line("Parchment", "Reply 1", false);
    app.write_chat(false)?;
    let search = app.store.chat_transcript(id, false)?;
    assert!(!search.contains("sample-image"));
    assert_eq!(app.read_chat(id)?.messages.len(), 2);
    app.store.backup_to(&backup)?;
    drop(app);
    let mut app = open(&backup, LOCAL)?;
    app.load_chats(&ctx);
    assert!(app.ai.threads.entries[0].pinned);
    assert_eq!(app.ai.log[0].images, ["sample-image"]);
    assert_eq!(app.ai.log[1].body, "Reply 1");
    app.ai.line("You", "Continue", false);
    app.write_chat(true)?;
    let saved = app.read_chat(id)?;
    assert_eq!(saved.messages.len(), 3);
    assert_eq!(saved.messages[2].body, "Continue");
    assert!(saved.pending);
    Ok(())
}

#[test]
fn pinning_preserves_activity_and_survives_renaming_and_continuing_a_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pins");
    let ctx = egui::Context::default();
    let mut app = open(&path, LOCAL)?;
    app.ai.line("You", "First", false);
    app.write_chat(false)?;
    let first = app.ai.threads.current().unwrap();
    app.new_chat(&ctx);
    app.ai.line("You", "Recent", false);
    app.write_chat(false)?;
    let recent = app.ai.threads.current();
    app.choose_chat(&ctx, Command::Pin(first, true))?;
    assert_eq!(app.ai.threads.current(), recent);
    assert!(app.ai.threads.entries[1].pinned);
    drop(app);

    let mut app = open(&path, LOCAL)?;
    app.load_chats(&ctx);
    assert_eq!(app.ai.threads.current(), recent);
    app.choose_chat(&ctx, Command::Open(first))?;
    app.choose_chat(&ctx, Command::Rename(first, "Favorite".into()))?;
    app.ai.line("You", "What did we decide?", false);
    app.write_chat(true)?;
    app.ai.line("Parchment", "Blue spruce.", false);
    app.write_chat(false)?;
    let pin = &app.ai.threads.entries[0];
    assert_eq!(pin.id, first);
    assert_eq!(pin.title, "Favorite");
    assert!(pin.pinned);
    assert!(app.store.chat_threads()?.iter().any(|t| t == pin));
    app.choose_chat(&ctx, Command::Pin(first, false))?;
    assert!(app.ai.threads.entries.iter().all(|t| !t.pinned));
    assert!(app.store.chat_threads()?.iter().all(|t| !t.pinned));
    Ok(())
}

#[test]
fn chat_page_browses_titles_before_opening_a_filtered_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut app = open(&path, LOCAL)?;
    app.ai.line("You", "Winter projects", false);
    app.write_chat(false)?;
    let winter = app.ai.threads.current();
    app.new_chat(&ctx);
    app.ai.line("You", "Summer recipes", false);
    app.write_chat(false)?;
    drop(app);

    let mut app = open(&path, LOCAL)?;
    let frame = |app: &mut Notebook, events| {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.ai_chat_page(ui),
        )
        .drop_without_applying_deltas();
    };
    app.show_chats_page(&ctx);
    frame(&mut app, vec![]);
    assert_eq!(app.ai.threads.entries.len(), 2);
    assert!(app.ai.log.is_empty() && app.ai.threads.current().is_none());
    frame(&mut app, vec![egui::Event::Text("wnpr".into())]);
    assert!(app.ai_composing(&ctx));
    frame(
        &mut app,
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            modifiers: Modifiers::NONE,
            repeat: false,
        }],
    );
    assert!(app.chat_in_page() && !app.ai.open);
    assert_eq!(app.ai.threads.current(), winter);
    assert_eq!(app.ai.log[0].body, "Winter projects");

    // A second tab has its own search field, never a second live editor.
    let first = app.tabs.active;
    app.tabs.open(Route::Chats);
    assert!(!app.chat_in_page());
    frame(&mut app, vec![]);
    assert!(app.ai.threads.pages[&app.tabs.active].query().is_empty());
    assert_eq!(app.ai.threads.pages[&first].query(), "wnpr");
    app.tabs.activate(first);
    assert!(app.chat_in_page());
    app.show_chats_page(&ctx);
    assert!(!app.chat_in_page());
    assert!(with_bus(&ctx, |b| b.pending.is_empty()));
    Ok(())
}

#[test]
fn reopening_restores_the_transcript_and_working_context_without_tool_logs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    let mut app = open(&path, LOCAL)?;
    let ctx = egui::Context::default();
    let page = app.recent_page.unwrap();
    let question = format!("Discuss [Home](parchment://page/{page})");
    let answer = "Start with the garden.";
    app.ai.line("You", &question, false);
    app.ai.line("Tool", "Private tool result", false);
    app.ai.line("Parchment", answer, false);
    let last = app.ai.log.last_mut().unwrap();
    last.sources.push(page);
    last.change = Some(Id::new_v4());
    let mut window = context::Window::new(
        Default::default(),
        "Private system instructions".into(),
        question.clone(),
        32_768,
    );
    window.tool(
        json!({"arguments":"Raw tool arguments"}),
        json!({"result":"Tool output"}),
    );
    app.ai.history = window.finish(question.clone(), answer.into());
    let usage = app.ai.history.stats();
    app.ai.draft = "A private draft".into();
    app.write_chat(false)?;
    let id = app.ai.threads.current().unwrap();
    let payload = app.store.load_chat(id)?;
    for marker in [
        "Private tool result",
        "Private system instructions",
        "Raw tool arguments",
        "Tool output",
        "A private draft",
    ] {
        assert!(!payload.contains(marker));
    }
    drop(app);

    let mut app = open(&path, LOCAL)?;
    app.load_chats(&ctx);
    assert_eq!(app.ai.threads.current(), Some(id));
    assert_eq!(app.ai.threads.title(), "Discuss Home");
    assert!(app.ai.draft.is_empty());
    assert_eq!(app.ai.log.len(), 2);
    assert_eq!(app.ai.log[0].body, question);
    assert_eq!(app.ai.log[1].body, answer);
    assert_eq!(app.ai.log[1].sources, vec![page]);
    assert_eq!(app.ai.log[1].change, None);
    assert!(app.ai.log.iter().all(|line| line.content.is_some()));
    assert_eq!(app.ai.usage, usage);
    let mut next = context::Window::new(
        app.ai.history.clone(),
        "System".into(),
        "Which garden?".into(),
        32_768,
    );
    next.prepare(
        &provider::Config::default(),
        &[],
        &AtomicBool::new(false),
        &mut |_| {},
    )?;
    assert_eq!(next.messages().len(), 4);
    assert_eq!(next.messages()[1]["content"], question);
    assert_eq!(next.messages()[2]["content"], answer);
    Ok(())
}

#[test]
fn interrupted_turns_are_marked_once_and_never_replayed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    let ctx = egui::Context::default();
    let mut app = open(&path, LOCAL)?;
    app.ai.line("You", "Unfinished request", false);
    app.persist_chat(true);
    let id = app.ai.threads.current().unwrap();
    drop(app);

    let mut app = open(&path, LOCAL)?;
    app.load_chats(&ctx);
    app.load_chats(&ctx);
    assert_eq!(app.ai.threads.current(), Some(id));
    assert!(app.ai.job.is_none() && app.ai.history.is_empty());
    assert_eq!(app.ai.log.len(), 2);
    assert_eq!(app.ai.log[1].label, "Interrupted");
    assert!(app.ai.log[1].error);
    app.write_chat(false)?;
    assert_eq!(app.read_chat(id)?.messages.len(), 1);
    Ok(())
}

#[test]
fn a_different_provider_never_implicitly_resumes_a_saved_conversation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    let ctx = egui::Context::default();
    let mut app = open(&path, LOCAL)?;
    app.ai.line("You", "Local only", false);
    app.write_chat(false)?;
    let id = app.ai.threads.current().unwrap();
    drop(app);

    for chatgpt in [false, true] {
        let mut app = open(&path, "http://127.0.0.1:9090/v1")?;
        app.preferences.ai.chatgpt = chatgpt;
        app.load_chats(&ctx);
        assert_eq!(app.ai.threads.entries.len(), 1);
        assert_eq!(app.ai.threads.current(), None);
        assert!(app.ai.log.is_empty() && app.ai.history.is_empty());
        app.choose_chat(&ctx, Command::Open(id))?;
        assert!(app.ai.threads.other_provider);
        assert_eq!(app.ai.log[0].body, "Local only");
        app.change_chat_provider(&ctx);
        assert!(app.ai.log.is_empty() && !app.ai.threads.other_provider);
    }
    Ok(())
}

#[test]
fn switching_preserves_drafts_by_thread_and_deleting_removes_only_that_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut app = open(&dir.path().join("notes"), LOCAL)?;
    app.ai.line("You", "First", false);
    app.write_chat(false)?;
    let first = app.ai.threads.current().unwrap();
    app.ai.draft = "Unsent first".into();
    app.new_chat(&ctx);
    assert!(app.ai.draft.is_empty() && app.ai.log.is_empty());
    app.ai.line("You", "Second", false);
    app.write_chat(false)?;
    let second = app.ai.threads.current().unwrap();
    app.ai.draft = "Unsent second".into();
    app.choose_chat(&ctx, Command::Rename(first, " Garden ".into()))?;
    app.choose_chat(&ctx, Command::Open(first))?;
    assert_eq!(app.ai.threads.title(), "Garden");
    assert_eq!(app.ai.draft, "Unsent first");
    assert_eq!(app.ai.log[0].body, "First");
    app.write_chat(false)?;
    let rows = app.store.chat_threads()?;
    assert_eq!(rows.iter().find(|r| r.id == first).unwrap().title, "Garden");

    app.choose_chat(&ctx, Command::Open(second))?;
    assert_eq!(app.ai.draft, "Unsent second");
    app.choose_chat(&ctx, Command::Delete(first))?;
    assert!(app.store.load_chat(first).is_err());
    assert!(!app.ai.threads.drafts.contains_key(&Some(first)));
    assert_eq!(app.ai.threads.current(), Some(second));
    assert_eq!(app.ai.draft, "Unsent second");
    app.choose_chat(&ctx, Command::Delete(second))?;
    assert!(app.store.chat_threads()?.is_empty());
    assert!(app.ai.threads.entries.is_empty() && app.ai.threads.drafts.is_empty());
    assert!(app.ai.draft.is_empty() && app.ai.log.is_empty());
    assert_eq!(app.ai.threads.current(), None);
    Ok(())
}
