use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    net::{TcpListener, TcpStream},
};

#[test]
fn workspace_ai_is_local_opt_in_and_prompt_role_survives_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("first");
    let mut app = Notebook::open(&path, None, false)?;
    let ctx = egui::Context::default();
    app.poll_ai(&ctx);
    assert!(!app.ai_enabled() && !app.mcp_enabled() && !enabled(&ctx));
    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
    app.poll_ai(&ctx);
    assert!(enabled(&ctx) && app.ai.server.is_none());
    let id = app.workspace.add_page("System prompt", None);
    app.workspace.library.ai_prompt = Some(id);
    app.mark_dirty();
    assert!(app.flush());
    let other = Notebook::open(&dir.path().join("other"), None, false)?;
    assert_ne!(app.ai.key, other.ai.key);
    drop(app);
    let app = Notebook::open(&path, None, false)?;
    assert_eq!(app.workspace.library.ai_prompt, Some(id));
    assert!(!app.ai_enabled());
    Ok(())
}

#[test]
fn sync_clears_stale_requests_but_preserves_unrelated_changes_until_lock() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("test"), None, false)?;
    let ctx = egui::Context::default();
    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
    app.poll_ai(&ctx);
    app.ai.open();
    let page = app.ai_tool("Chat", "create_page", &json!({"title":"A draft"}))?;
    let id = app.ai.changes[0].id;
    assert_eq!(app.ai.log[0].change, Some(id));
    let block = Id::new_v4();
    request_block(&ctx, block, "An old request".into());
    assert!(busy(&ctx, block));
    app.sync_ai(&ctx);
    assert!(!busy(&ctx, block));
    assert!(with_bus(&ctx, |b| b.pending.is_empty()));
    assert!(app.ai.open);
    app.revert_ai(id)?;
    assert!(
        !app.workspace
            .pages
            .contains_key(&serde_json::from_value::<Id>(page["page_id"].clone())?)
    );
    app.reset_ai(&ctx);
    assert!(!enabled(&ctx));
    assert!(!app.ai.open && app.ai.log.is_empty() && app.ai.changes.is_empty());
    Ok(())
}

#[test]
fn revert_targets_one_edit_and_never_overwrites_later_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("test"), None, false)?;
    let home = app.recent_page.unwrap();
    let created = app.ai_tool("MCP", "create_page", &json!({"title":"Trip"}))?;
    let page: Id = serde_json::from_value(created["page_id"].clone())?;
    let creation = app.ai.changes[0].id;
    app.ai_tool(
        "Chat",
        "edit_page",
        &json!({"page_id":page,"action":"rename","title":"New title"}),
    )?;
    let rename = app.ai.changes[0].id;
    assert!(app.revert_ai(creation).is_err());
    assert_eq!(app.workspace.pages[&page].title, "New title");
    app.workspace.pages.get_mut(&home).unwrap().title = "Unrelated edit".into();
    app.mark_dirty();
    app.revert_ai(rename)?;
    assert_eq!(app.workspace.pages[&page].title, "Trip");
    assert!(app.revert_ai(rename).is_err());
    app.revert_ai(creation)?;
    assert!(!app.workspace.pages.contains_key(&page));
    assert_eq!(app.workspace.pages[&home].title, "Unrelated edit");
    app.history(false);
    assert_eq!(app.workspace.pages[&page].title, "Trip");
    Ok(())
}

#[test]
fn revert_structure_and_manual_summary_preserve_user_values() -> Result<()> {
    use crate::database::{PropertyKind, Value as Cell};
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("test"), None, false)?;
    let mut db = Collection::new("Orders");
    let key = db.id;
    let page = db.add_record(&mut app.workspace.pages, "Order A");
    let field = db.add_property("Summary", PropertyKind::AiSummary);
    app.workspace.collections.insert(key, db);
    let initial = app.workspace.clone();
    app.ai_tool(
        "Chat",
        "edit_database",
        &json!({"database_id":key,"action":"add_property","name":"Cost","type":"Number"}),
    )?;
    app.revert_ai(app.ai.changes[0].id)?;
    assert_eq!(app.workspace, initial);
    let info = jobs::record(&app.workspace, key, page, field)?;
    let target = Target::Cell(key, page, field);
    app.store_answer(&target, "Ready", &info)?;
    let undo_steps = app.undo.len();
    app.store_answer(&target, "Ready", &info)?;
    assert_eq!(app.undo.len(), undo_steps);
    assert_eq!(
        app.ai.changes.len(),
        1,
        "only the structural change is listed"
    );
    let cell = |app: &Notebook| {
        app.workspace.collections[&key].records[&page]
            .get(&field)
            .cloned()
    };
    assert_eq!(cell(&app), Some(Cell::Text("Ready".into())));
    app.history(false);
    assert_eq!(cell(&app), None);
    app.workspace.pages.get_mut(&page).unwrap().title = "Changed".into();
    assert!(app.store_answer(&target, "Stale", &info).is_err());
    assert_eq!(cell(&app), None);
    Ok(())
}

fn mock_request(server: &TcpListener) -> Result<(TcpStream, Value)> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        match server.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) => return Err(e.into()),
        }
    };
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut reader = BufReader::new(&stream);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        ensure!(reader.read_line(&mut headers)? > 0, "truncated headers");
    }
    let length = headers
        .to_lowercase()
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .context("missing request length")?
        .parse::<usize>()?;
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    Ok((stream, serde_json::from_slice(&bytes)?))
}

fn proposal(name: &str, args: Value) -> Value {
    json!({"tool_calls":[{"function":{"name":name,"arguments":args.to_string()}}]})
}

fn mock_reply(mut stream: TcpStream, message: Value) -> Result<()> {
    let payload = json!({"choices":[{"message":message}]}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    )?;
    Ok(())
}

#[test]
fn image_only_chat_sends_once_and_restores_the_picture_for_followups() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let url = format!(
        "data:image/png;base64,{}",
        STANDARD.encode(theme::WINDOW_ICON)
    );
    let ctx = egui::Context::default();
    for first in [true, false] {
        let mut app = Notebook::open(&dir.path().join("chat"), None, false)?;
        app.preferences.ai.device.enabled.insert(app.ai.key.clone());
        app.preferences.ai.chatgpt = false;
        app.preferences.ai.model = "mock".into();
        app.preferences.ai.endpoint = format!("http://{}", server.local_addr()?);
        app.poll_ai(&ctx);
        app.ai.open();
        app.load_chats(&ctx);
        let target = if first {
            Target::Chat(String::new(), None, Arc::from([url.clone()]))
        } else {
            assert_eq!(app.ai.log[0].images, std::slice::from_ref(&url));
            Target::Chat("What color is it?".into(), None, Arc::default())
        };
        enqueue(&ctx, target);
        app.poll_ai(&ctx);
        let (mut stream, request) = mock_request(&server)?;
        assert_eq!(
            request["messages"][1]["content"][0]["image_url"]["url"],
            url
        );
        let body = json!({"choices":[{"message":{"content":"A notebook"}}]}).to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        drop(stream);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.ai.job.is_some() {
            ensure!(Instant::now() < deadline, "Timeout on image turn");
            app.poll_ai(&ctx);
            thread::sleep(Duration::from_millis(2));
        }
        let thread = app.ai.threads.current().unwrap();
        assert_eq!(app.store.load_chat(thread)?.matches(&url).count(), 1);
        assert_eq!(app.ai.log.last().unwrap().body, "A notebook");
    }
    Ok(())
}

#[test]
fn chat_streams_before_completion_then_resumes_after_reopen() -> Result<()> {
    const WAIT: Duration = Duration::from_secs(10);
    let dir = tempfile::tempdir()?;
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let endpoint = format!("http://{}", server.local_addr()?);
    let open = || -> Result<_> {
        let mut app = Notebook::open(&dir.path().join("chat"), None, false)?;
        let ctx = egui::Context::default();
        app.preferences.ai.device.enabled.insert(app.ai.key.clone());
        app.preferences.ai.chatgpt = false;
        app.preferences.ai.model = "mock".into();
        app.preferences.ai.endpoint.clone_from(&endpoint);
        app.poll_ai(&ctx);
        app.ai.open();
        app.load_chats(&ctx);
        Ok((app, ctx))
    };
    let (mut app, ctx) = open()?;
    let page = app.workspace.add_page("Coffee menu", None);
    app.workspace.pages.get_mut(&page).unwrap().blocks[0].text =
        crate::model::RichText::from_plain("Private page body");
    app.navigate(Route::Page(page));
    app.mark_dirty();
    assert!(app.flush());
    let (release, gate) = mpsc::channel();
    let task = thread::spawn(move || -> Result<()> {
        let (mut stream, request) = mock_request(&server)?;
        assert_eq!(request["stream"], true);
        let system = request["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("Coffee menu") && system.contains(&page.to_string()));
        assert!(!system.contains("Private page body"));
        const FIRST: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Café\"}}]}\n\n";
        const LAST: &str = "data: {\"choices\":[{\"delta\":{\"content\":\" noir\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{FIRST}",
            FIRST.len() + LAST.len()
        )?;
        // Hold back the last event until the app has observed the first one.
        gate.recv_timeout(WAIT)?;
        stream.write_all(LAST.as_bytes())?;
        drop(stream);

        let (mut stream, request) = mock_request(&server)?;
        let messages = request["messages"].as_array().unwrap();
        assert!(
            !messages[0]["content"]
                .as_str()
                .unwrap()
                .contains("Coffee menu")
        );
        assert_eq!(
            &messages[1..],
            &[
                json!({"role":"user","content":"What should I order?"}),
                json!({"role":"assistant","content":"Café noir"}),
                json!({"role":"user","content":"With milk?"}),
            ]
        );
        let response = json!({"choices":[{"message":{"content":"No milk"}}]}).to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
            response.len()
        )?;
        Ok(())
    });

    let poll = |app: &mut Notebook, ctx: &egui::Context, until_partial: bool| -> Result<()> {
        let deadline = Instant::now() + WAIT;
        loop {
            app.poll_ai(ctx);
            if app.ai.job.is_none() || (until_partial && !app.ai.partial.is_empty()) {
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "Timed out polling the AI job");
            thread::sleep(Duration::from_millis(5));
        }
    };
    enqueue(
        &ctx,
        Target::Chat(
            "What should I order?".into(),
            app.chat_context_id(),
            Arc::default(),
        ),
    );
    // Dispatch after navigation must retain the item shown when Send was pressed.
    app.navigate(Route::Chats);
    poll(&mut app, &ctx, true)?;
    assert_eq!(app.ai.partial, "Café");
    assert!(app.ai.job.is_some());
    assert_eq!(app.ai.log.len(), 1);
    let reference = app.ai.log[0].attachment.as_ref().unwrap();
    assert_eq!(reference.id, page);
    assert_eq!(reference.title, "Coffee menu");
    let id = app.ai.threads.current().context("missing pending chat")?;
    assert!(!app.store.load_chat(id)?.contains("Café"));
    assert!(!app.store.load_chat(id)?.contains("Private page body"));
    release.send(())?;
    poll(&mut app, &ctx, false)?;
    assert!(app.ai.partial.is_empty());
    assert_eq!(app.ai.log.len(), 2);
    assert_eq!(app.ai.log[1].body, "Café noir");
    drop((app, ctx));

    let (mut app, ctx) = open()?;
    assert_eq!(app.ai.threads.current(), Some(id));
    assert_eq!(app.ai.log.len(), 2);
    assert_eq!(app.ai.log[1].body, "Café noir");
    let reference = app.ai.log[0].attachment.as_ref().unwrap();
    assert_eq!(reference.id, page);
    assert_eq!(reference.title, "Coffee menu");
    assert!(app.ai.log[1].attachment.is_none());
    app.navigate(Route::Chats);
    enqueue(
        &ctx,
        Target::Chat("With milk?".into(), app.chat_context_id(), Arc::default()),
    );
    poll(&mut app, &ctx, false)?;
    task.join().unwrap()?;
    assert_eq!(app.ai.log.len(), 4);
    assert!(app.ai.log[2].attachment.is_none());
    assert_eq!(app.ai.log[3].body, "No milk");
    assert_eq!(app.store.chat_threads()?.len(), 1);
    Ok(())
}

#[test]
fn chat_recalls_a_previous_thread_on_demand_and_persists_its_citation() -> Result<()> {
    const DETAIL: &str = "The arboretum selected a blue spruce for the courtyard.";
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history");
    let ctx = egui::Context::default();
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let endpoint = format!("http://{}", server.local_addr()?);
    let open = || -> Result<Notebook> {
        let mut app = Notebook::open(&path, None, false)?;
        app.preferences.ai.device.enabled.insert(app.ai.key.clone());
        app.preferences.ai.chatgpt = false;
        app.preferences.ai.endpoint.clone_from(&endpoint);
        app.preferences.ai.model = "mock".into();
        app.poll_ai(&ctx);
        app.load_chats(&ctx);
        Ok(app)
    };
    let mut app = open()?;
    app.ai.line("You", "Planting plans", false);
    app.ai.line("Parchment", DETAIL, false);
    app.persist_chat(false);
    let past = app.ai.threads.current().context("past thread")?;
    let original = app.store.load_chat(past)?;
    app.new_chat(&ctx);
    app.ai.line("You", "Unrelated private conversation", false);
    app.persist_chat(false);
    app.new_chat(&ctx);
    let before = app.workspace.clone();

    let task = thread::spawn(move || -> Result<()> {
        for step in 0..3 {
            let (stream, body) = mock_request(&server)?;
            let messages = &body["messages"];
            let content = messages.to_string();
            assert!(!content.contains("Unrelated private conversation"));
            let message = if step == 0 {
                let tools = body["tools"].as_array().unwrap();
                for name in ["search_chats", "read_chat"] {
                    assert!(tools.iter().any(|t| t["function"]["name"] == name));
                }
                assert!(!content.contains("Planting plans"));
                assert!(!content.contains(DETAIL));
                proposal("search_chats", json!({"query":"arboretum"}))
            } else {
                let output = messages.as_array().unwrap().last().unwrap();
                assert_eq!(output["role"], "tool");
                let result: Value = serde_json::from_str(output["content"].as_str().unwrap())?;
                if step == 1 {
                    let matches = result["results"].as_array().unwrap();
                    assert_eq!(matches.len(), 1);
                    assert_eq!(matches[0]["title"], "Planting plans");
                    assert_eq!(matches[0]["thread_id"], json!(past));
                    proposal("read_chat", json!({"thread_id":matches[0]["thread_id"]}))
                } else {
                    assert!(
                        result["messages"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|m| m["text"] == DETAIL)
                    );
                    json!({"content":"Blue spruce."})
                }
            };
            mock_reply(stream, message)?;
        }
        Ok(())
    });
    enqueue(
        &ctx,
        Target::Chat(
            "Which tree did the arboretum choose in our earlier chat?".into(),
            app.chat_context_id(),
            Arc::default(),
        ),
    );
    app.poll_ai(&ctx);
    let current = app.ai.threads.current().context("new thread")?;
    assert_ne!(current, past);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.ai.job.is_some() {
        ensure!(Instant::now() < deadline, "Timed out reading chat history");
        app.poll_ai(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    task.join().unwrap()?;
    assert_eq!(app.workspace, before);
    assert!(app.ai.changes.is_empty());
    assert_eq!(app.ai.threads.current(), Some(current));
    assert_eq!(app.ai.log.len(), 2);
    assert_eq!(app.ai.log[1].body, "Blue spruce.");
    assert_eq!(app.ai.log[1].chat_sources, [past]);
    assert_eq!(app.store.load_chat(past)?, original);
    assert!(!app.store.load_chat(current)?.contains(DETAIL));
    drop(app);
    let app = open()?;
    assert_eq!(app.ai.threads.current(), Some(current));
    assert_eq!(app.ai.log[1].chat_sources, [past]);
    Ok(())
}

#[test]
fn long_chat_compacts_with_the_same_model_before_answering_and_keeps_the_full_log() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("chat");
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let endpoint = format!("http://{}", server.local_addr()?);
    let ctx = egui::Context::default();
    let open = || -> Result<_> {
        let mut app = Notebook::open(&path, None, false)?;
        app.preferences.ai.device.enabled.insert(app.ai.key.clone());
        app.preferences.ai.chatgpt = false;
        app.preferences.ai.model = "mock".into();
        app.preferences.ai.endpoint.clone_from(&endpoint);
        app.preferences.ai.context_limit = 16_384;
        app.poll_ai(&ctx);
        app.load_chats(&ctx);
        Ok(app)
    };
    let mut app = open()?;
    let original = "Choose green. ".repeat(2400);
    let task = thread::spawn(move || -> Result<()> {
        let (mut stream, request) = mock_request(&server)?;
        assert!(request.get("tools").is_none());
        assert_eq!(request["model"], "mock");
        let input = request["messages"][1]["content"].as_str().unwrap();
        assert!(input.contains("Choose green."));
        assert!(!input.contains("Which color?"));
        let respond = |stream: &mut TcpStream, reply: &str| -> Result<()> {
            let body = json!({"choices":[{"message":{"content":reply}}]}).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
            Ok(())
        };
        respond(&mut stream, "The chosen color is green.")?;
        drop(stream);
        let (mut stream, request) = mock_request(&server)?;
        assert_eq!(request["model"], "mock");
        assert!(request["tools"].is_array());
        let messages = request["messages"].as_array().unwrap();
        assert_eq!(messages[2]["content"], "The chosen color is green.");
        assert_eq!(messages[3]["content"], "Keep that choice.");
        assert_eq!(messages.last().unwrap()["content"], "Which color?");
        respond(&mut stream, "Green.")
    });
    for (question, answer) in [
        ("Plan a garden", original.as_str()),
        ("Keep that choice.", "Of course."),
    ] {
        app.ai.line("You", question, false);
        app.ai.line("Parchment", answer, false);
        app.ai.history = context::Window::new(
            std::mem::take(&mut app.ai.history),
            String::new(),
            String::new(),
            16_384,
        )
        .finish(question.into(), answer.into());
    }
    enqueue(
        &ctx,
        Target::Chat("Which color?".into(), app.chat_context_id(), Arc::default()),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.poll_ai(&ctx);
        if app.ai.job.is_none() {
            break;
        }
        ensure!(Instant::now() < deadline, "Timed out compacting");
        thread::sleep(Duration::from_millis(5));
    }
    task.join().unwrap()?;
    drop(app);
    let app = open()?;
    assert_eq!(app.ai.usage.unwrap().compactions, 1);
    assert_eq!(app.ai.log.len(), 6);
    assert_eq!(app.ai.log[1].body, original);
    assert_eq!(app.ai.log[5].body, "Green.");
    Ok(())
}

#[test]
fn chat_can_copy_then_move_the_returned_page_and_revert_each_step() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("local"), None, false)?;
    let ctx = egui::Context::default();
    let source = app.workspace.add_page("Plan", None);
    let folder = app.workspace.add_page("Archive", None);
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
    app.preferences.ai.chatgpt = false;
    app.preferences.ai.model = "mock".into();
    app.preferences.ai.endpoint = format!("http://{}", server.local_addr()?);
    app.poll_ai(&ctx);
    let task = thread::spawn(move || -> Result<Id> {
        let (stream, body) = mock_request(&server)?;
        let tools = body["tools"].as_array().unwrap();
        for name in ["copy_page", "move_page"] {
            assert!(tools.iter().any(|t| t["function"]["name"] == name));
        }
        mock_reply(stream, proposal("copy_page", json!({"page_id":source})))?;
        let (stream, body) = mock_request(&server)?;
        let last = body["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "tool");
        let result: Value = serde_json::from_str(last["content"].as_str().unwrap())?;
        let copy: Id = serde_json::from_value(result["page_id"].clone())?;
        assert_ne!(source, copy);
        mock_reply(
            stream,
            proposal("move_page", json!({"page_id":copy,"parent_id":folder})),
        )?;
        let (stream, _) = mock_request(&server)?;
        mock_reply(stream, json!({"content":"Archived a copy."}))?;
        Ok(copy)
    });
    enqueue(
        &ctx,
        Target::Chat("Archive a copy of Plan".into(), None, Arc::default()),
    );
    app.poll_ai(&ctx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.ai.job.is_some() && Instant::now() < deadline {
        app.poll_ai(&ctx);
        assert!(app.ai.approval.is_none());
        thread::sleep(Duration::from_millis(5));
    }
    let copy = task.join().unwrap()?;
    assert_eq!(app.workspace.parent(copy), Some(folder));
    assert_eq!(app.ai.changes.len(), 2);
    assert!(app.ai.changes[0].diff.1.contains("In Archive"));
    app.workspace.pages.get_mut(&source).unwrap().title = "Edited original".into();
    app.mark_dirty();
    app.revert_ai(app.ai.changes[0].id)?;
    assert_eq!(app.workspace.parent(copy), None);
    app.revert_ai(app.ai.changes[1].id)?;
    assert!(!app.workspace.pages.contains_key(&copy));
    assert_eq!(app.workspace.item_name(source), "Edited original");
    Ok(())
}

#[test]
fn tools_require_new_decisions_and_search_has_no_side_effects() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("local"), None, false)?;
    let ctx = egui::Context::default();
    let prompt = app.workspace.add_page("Instructions", None);
    app.workspace.pages.get_mut(&prompt).unwrap().blocks[0].text =
        crate::model::RichText::from_plain("Answer in haiku");
    app.workspace.library.ai_prompt = Some(prompt);
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
    app.preferences.ai.chatgpt = false;
    app.preferences.ai.model = "mock".into();
    app.preferences.ai.endpoint = format!("http://{}", server.local_addr()?);
    app.poll_ai(&ctx);
    let task = thread::spawn(move || -> Result<()> {
        for index in 0..7 {
            let (stream, body) = mock_request(&server)?;
            assert!(
                body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Answer in haiku")
            );
            if (2..=5).contains(&index) {
                let last = body["messages"].as_array().unwrap().last().unwrap();
                assert_eq!(last["role"], "tool");
                assert!(last["content"].as_str().unwrap().contains("declined"));
            }
            if index == 6 {
                let names: BTreeSet<_> = body["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t["function"]["name"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    names,
                    BTreeSet::from([
                        "search",
                        "list_items",
                        "read_page",
                        "read_database",
                        "search_chats",
                        "read_chat"
                    ])
                );
            }
            let message = match index {
                0 => proposal("create_page", json!({"title":"By chat"})),
                #[cfg(target_os = "linux")]
                1 | 2 => proposal("bash", json!({"command":"printf test"})),
                #[cfg(not(target_os = "linux"))]
                1 | 2 => proposal("browse", json!({"url":"https://example.org/"})),
                3 => proposal("web_search", json!({"query":"orchids"})),
                4 => proposal("browse", json!({"url":"https://example.org/"})),
                _ => json!({"content":"All done"}),
            };
            mock_reply(stream, message)?;
        }
        Ok(())
    });
    let mut decisions = vec![];
    for target in [
        Target::Chat("Plan my trip".into(), app.chat_context_id(), Arc::default()),
        Target::Search("By chat".into()),
    ] {
        enqueue(&ctx, target);
        app.poll_ai(&ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.ai.job.is_some() && Instant::now() < deadline {
            app.poll_ai(&ctx);
            if let Some(request) = app.ai.approval.take() {
                decisions.push(request.name);
                request.decision.send(false).unwrap();
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.ai.log.last().unwrap().body, "All done");
    }
    task.join().unwrap()?;
    let repeated = if cfg!(target_os = "linux") {
        "bash"
    } else {
        "browse"
    };
    assert_eq!(decisions, [repeated, repeated, "web_search", "browse"]);
    for name in ["search_chats", "read_chat"] {
        assert!(!tools::definitions().iter().any(|t| t["name"] == name));
    }
    assert_eq!(app.ai.changes.len(), 1);
    assert!(app.workspace.pages.values().any(|p| p.title == "By chat"));
    Ok(())
}
