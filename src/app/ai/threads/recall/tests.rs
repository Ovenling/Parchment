use super::*;

fn notebook(dir: &tempfile::TempDir) -> Result<Notebook> {
    let mut app = Notebook::open(&dir.path().join("notes"), None, false)?;
    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
    app.preferences.ai.chatgpt = false;
    Ok(app)
}

// Seed a saved transcript independently of the active conversation, including
// internal fields that must never be returned to a history tool.
fn save(app: &Notebook, title: &str, lines: &[(&str, &str)]) -> Result<Id> {
    let row = ChatThread {
        id: Id::new_v4(),
        title: title.into(),
        updated_ms: 1_700_000_000_000,
        pinned: false,
    };
    let header = json!({
        "provider":app.preferences.ai.provider_scope(),
        "memory":{"summary":"private-compaction"},
        "calibration":"private-calibration",
        "pending":false
    });
    let messages = lines
        .iter()
        .map(|(author, text)| {
            (
                json!({
                    "label":author, "body":text, "sources":[Id::new_v4()]
                })
                .to_string(),
                None,
            )
        })
        .collect::<Vec<_>>();
    app.store
        .append_chat(&row, 0, &header.to_string(), &messages)?;
    Ok(row.id)
}

// Poll through any number of incremental scan batches, stopping at consent.
fn start(app: &mut Notebook, name: &str, args: Value) -> (Option<Request>, mpsc::Receiver<Value>) {
    let (reply, rx) = mpsc::channel();
    let ctx = egui::Context::default();
    let mut work = Request::start(app, name, &args, reply);
    while app.ai.approval.is_none()
        && let Some(request) = work.take()
    {
        work = request.poll(app, &ctx);
    }
    (work, rx)
}

fn run(app: &mut Notebook, name: &str, args: Value) -> Value {
    let (work, reply) = start(app, name, args);
    assert!(work.is_none(), "unexpected consent prompt");
    reply.try_recv().expect("tool response")
}

#[test]
fn only_earlier_live_chats_in_this_workspace_are_retrievable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = notebook(&dir)?;
    let old = save(
        &app,
        "Autumn",
        &[("You", "Pear selection"), ("Parchment", "Conference")],
    )?;
    let deleted = save(&app, "Autumn", &[("You", "Pear selection")])?;
    let invalid = save(&app, "Autumn", &[("Tool", "Private tool data")])?;
    let active = save(&app, "Autumn", &[("You", "Pear selection")])?;
    let other_dir = tempfile::tempdir()?;
    let other = save(
        &notebook(&other_dir)?,
        "Autumn",
        &[("You", "Pear selection")],
    )?;
    app.load_chat_titles()?;
    app.ai.threads.current = Some(active);
    app.ai.draft = "private-draft".into();
    // Exercise stale metadata after removal from SQLite.
    app.store.delete_chat(deleted)?;
    let recent = run(&mut app, "search_chats", json!({"query":""}));
    let rows = recent["results"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["thread_id"], json!(old));
    assert!(rows[0]["updated_at"].is_string());
    assert!(!recent.to_string().contains("Pear selection"));
    for id in [active, deleted, invalid, other] {
        let missing = run(&mut app, "read_chat", json!({"thread_id":id}));
        assert!(missing["error"].is_string());
        assert!(missing.get("messages").is_none());
    }
    assert!(app.ai.chat_sources.is_empty());
    let read = run(&mut app, "read_chat", json!({"thread_id":old}));
    assert_eq!(
        read["messages"][1],
        json!({"index":1,"author":"Parchment","text":"Conference"})
    );
    for private in [
        "private-compaction",
        "private-calibration",
        "private-draft",
        &app.preferences.ai.provider_scope(),
    ] {
        assert!(!read.to_string().contains(private));
        let result = run(&mut app, "search_chats", json!({"query":private}));
        assert_eq!(result["results"], json!([]));
    }
    assert_eq!(app.ai.threads.current(), Some(active));
    assert_eq!(app.ai.draft, "private-draft");
    Ok(())
}

#[test]
fn search_combines_title_and_message_terms_and_pages_over_matching_threads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = notebook(&dir)?;
    let first = save(
        &app,
        "Winter menu",
        &[("You", "Café"), ("Parchment", "Soup")],
    )?;
    save(&app, "Winter menu", &[("You", "Café")])?;
    let last = save(&app, "Winter ideas", &[("You", "Soup at the café")])?;
    let query = " WINTER  café Soup CAFÉ ";
    let page = run(&mut app, "search_chats", json!({"query":query,"limit":1}));
    assert_eq!(page["results"][0]["thread_id"], json!(last));
    assert_eq!(page["results"][0]["excerpt"], "Soup at the café");
    assert_eq!(page["next_offset"], 1);
    let more = run(
        &mut app,
        "search_chats",
        json!({"query":query,"limit":1,"offset":page["next_offset"]}),
    );
    assert_eq!(more["results"][0]["thread_id"], json!(first));
    assert!(more.get("next_offset").is_none());
    let title = run(&mut app, "search_chats", json!({"query":"ideas"}));
    assert_eq!(title["results"][0]["thread_id"], json!(last));
    assert!(title["results"][0].get("excerpt").is_none());
    assert!(app.ai.chat_sources.is_empty());
    Ok(())
}

#[test]
fn unicode_matches_and_read_continuations_use_original_character_offsets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = notebook(&dir)?;
    // İ expands to two characters when lowercased. Neither byte indexes nor
    // offsets in the lowercase copy locate this match in the saved message.
    let body = format!("{}Needle{}", "İ🌿".repeat(500), "光".repeat(READ_CHARS));
    let id = save(
        &app,
        "Garden",
        &[
            ("You", "A question"),
            ("Parchment", &body),
            ("You", "Thanks"),
        ],
    )?;
    let hits = run(&mut app, "search_chats", json!({"query":"needle"}));
    let hit = &hits["results"][0];
    assert_eq!(hit["thread_id"], json!(id));
    assert_eq!(hit["offset"], 1);
    assert_eq!(hit["char_offset"], 520);
    assert!(hit["excerpt"].as_str().unwrap().contains("Needle"));
    let part = run(
        &mut app,
        "read_chat",
        json!({
            "thread_id":id,"offset":hit["offset"],"char_offset":hit["char_offset"]
        }),
    );
    let text = part["messages"][0]["text"].as_str().unwrap();
    assert_eq!(text.chars().count(), READ_CHARS);
    let rest = run(&mut app, "read_chat", part["next"].clone());
    assert_eq!(rest["messages"][0]["index"], 1);
    let tail = rest["messages"][0]["text"].as_str().unwrap();
    assert_eq!(
        format!("{text}{tail}"),
        body.chars().skip(520).collect::<String>()
    );
    assert_eq!(rest["messages"][1]["text"], "Thanks");
    assert!(rest.get("next").is_none());
    let first = run(&mut app, "read_chat", json!({"thread_id":id, "limit":1}));
    assert_eq!(
        first["next"],
        json!({"thread_id":id, "offset":1, "char_offset":0})
    );
    assert_eq!(app.ai.chat_sources, [id]);
    Ok(())
}

#[test]
fn different_provider_requires_fresh_consent_for_search_and_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = notebook(&dir)?;
    let id = save(&app, "Earlier plans", &[("You", "Private schedule")])?;
    app.preferences.ai.chatgpt = true;
    let ctx = egui::Context::default();
    for (name, args) in [
        ("search_chats", json!({"query":"schedule"})),
        ("read_chat", json!({"thread_id":id})),
    ] {
        for allow in [None, Some(false), Some(true)] {
            let (work, reply) = start(&mut app, name, args.clone());
            let request = work.unwrap().poll(&mut app, &ctx).expect("still waiting");
            assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Empty));
            let approval = app.ai.approval.take().unwrap();
            assert_eq!(approval.name, name);
            assert_eq!(approval.args, json!({"chats":["Earlier plans"]}));
            let Some(allow) = allow else {
                // Stopping the job drops the pending request. A late approval
                // cannot deliver the captured result to the worker.
                drop(request);
                assert!(approval.decision.send(true).is_err());
                assert_eq!(reply.try_recv(), Err(mpsc::TryRecvError::Disconnected));
                continue;
            };
            approval.decision.send(allow)?;
            assert!(request.poll(&mut app, &ctx).is_none());
            let result = reply.try_recv()?;
            assert_eq!(result["error"].is_string(), !allow);
            assert_eq!(result.to_string().contains("Private schedule"), allow);
            assert_eq!(result.to_string().contains("Earlier plans"), allow);
            assert_eq!(
                app.ai.chat_sources.contains(&id),
                allow && name == "read_chat"
            );
        }
    }
    Ok(())
}

#[test]
fn invalid_ranges_unrecognized_parameters_and_disabled_ai_fail_closed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = notebook(&dir)?;
    let id = save(&app, "Private", &[("You", "Message")])?;
    for args in [
        json!({}),
        json!({"query":"x","all_workspaces":true}),
        json!({"query":"é".repeat(257)}),
        json!({"query":"a b c d e f g h i j k l m n o p q"}),
        json!({"query":"x","offset":-1}),
        json!({"query":"x","limit":0}),
        json!({"query":"x","limit":21}),
    ] {
        assert!(run(&mut app, "search_chats", args)["error"].is_string());
    }
    for args in [
        json!({"thread_id":"invalid"}),
        json!({"thread_id":id,"memory":true}),
        json!({"thread_id":id,"limit":1.5}),
        json!({"thread_id":id,"offset":1}),
        json!({"thread_id":id,"char_offset":8}),
    ] {
        assert!(run(&mut app, "read_chat", args)["error"].is_string());
    }
    app.preferences.ai.device.enabled.clear();
    assert!(run(&mut app, "search_chats", json!({"query":""}))["error"].is_string());
    assert!(run(&mut app, "read_chat", json!({"thread_id":id}))["error"].is_string());
    assert!(app.ai.chat_sources.is_empty());
    Ok(())
}
