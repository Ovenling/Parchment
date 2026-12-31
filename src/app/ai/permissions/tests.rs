use super::*;
use egui::{Event, Pos2, RawInput, Rect, pos2};

#[test]
fn permissions_and_decision_log_show_the_request_in_plain_language() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("notes"), None, false)?;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.enable_accesskit();
    let frame = |app: &mut Notebook, events| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 800.))),
                events,
                ..Default::default()
            },
            |ui| app.ai_permissions(ui.ctx()),
        )
    };
    let url = "https://api.open-meteo.com/v1/forecast?latitude=44.81&timezone=Europe%2FBelgrade&forecast_days=1";
    let query = "spring in Belgrade";
    let command = "printf \"hello world\"\npwd";
    for (tool, args, expected, allow) in [
        (
            "browse",
            json!({"url":url}),
            vec![
                "api.open-meteo.com",
                "/v1/forecast",
                "44.81",
                "Europe/Belgrade",
            ],
            false,
        ),
        ("web_search", json!({"query":query}), vec![query], true),
        (
            "bash",
            json!({"command":command}),
            vec!["printf \"hello world\"", "pwd"],
            false,
        ),
        (
            "read_chat",
            json!({"chats":["Winter plans"]}),
            vec!["Winter plans"],
            true,
        ),
        (
            "search_chats",
            json!({"chats":["Recipes", "Groceries"]}),
            vec!["Recipes", "Groceries"],
            false,
        ),
    ] {
        // The only receiver here is the test. No tool is actually executed.
        let (decision, rx) = mpsc::channel();
        app.ai.approval = Some(jobs::Permission {
            name: tool.into(),
            args,
            decision,
        });
        for _ in 0..2 {
            frame(&mut app, vec![]).drop_without_applying_deltas();
        }
        let out = frame(&mut app, vec![]);
        let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
        let prompt = nodes
            .iter()
            .flat_map(|(_, node)| [node.label(), node.value()].into_iter().flatten())
            .collect::<Vec<_>>()
            .join("\n");
        for &value in &expected {
            assert!(prompt.contains(value), "{tool} missing {value} in {prompt}");
        }
        let button = if allow { "Allow once" } else { "Deny" };
        let bounds = nodes
            .iter()
            .find(|(_, node)| node.label() == Some(button))
            .and_then(|(_, node)| node.bounds())
            .unwrap();
        let pos = pos2(
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        );
        out.drop_without_applying_deltas();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            )
            .drop_without_applying_deltas();
        }
        assert_eq!(rx.try_recv()?, allow);
        assert!(app.ai.approval.is_none());
        let log = &app.ai.log.last().unwrap().body;
        assert!(log.contains(expected[0]), "{tool} missing detail in {log}");
        for text in [&prompt, log] {
            assert!(
                !text.contains('{') && !text.contains("\\\"") && !text.contains("\\n"),
                "{tool}: {text}"
            );
        }
    }
    Ok(())
}

#[test]
fn approvals_keep_invisible_characters_visible_and_reject_undisclosed_fields() {
    let command = details::visible("echo \"a\"\nfirst\u{202e}second\u{200b}\r");
    assert_eq!(command, "echo \"a\"\nfirst\\u{202e}second\\u{200b}\\r");
    for args in [
        json!({"url":"https://example.org/", "extra":"not displayed"}),
        json!({"url":"https://user:pass@example.org/"}),
        json!({"url":"garbage"}),
    ] {
        let request = jobs::Permission {
            name: "browse".into(),
            args,
            decision: mpsc::channel().0,
        };
        assert!(details::Details::from_request(&request).is_err());
    }
}
