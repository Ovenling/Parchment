use super::*;
use egui::{Event, Pos2, RawInput, Rect, pos2};

#[test]
fn only_complete_top_level_card_fences_are_embeds() {
    let id = Id::new_v4();
    let card = format!(r#"{{"kind":"page","id":"{id}"}}"#);
    let doc = parse(&format!(
        "🎉\n\n```parchment\n{card}\n```\n\nAfter.\n\n~~~parchment\n{card}\n~~~"
    ));
    assert_eq!(
        doc.embeds().map(|s| s.id).collect::<Vec<_>>(),
        vec![Some(id), Some(id)]
    );
    assert!(doc.references().is_empty());
    for literal in [
        format!("```parchment\n{card}"),
        format!("````parchment\n{card}\n```"),
        format!("> ```parchment\n> {card}\n> ```"),
        format!("```json\n{card}\n```"),
        format!("```parchment example\n{card}\n```"),
        "```parchment\n{\"kind\":\"execute\"}\n```".into(),
    ] {
        assert_eq!(parse(&literal).embeds().count(), 0, "{literal}");
    }
}

#[test]
fn references_are_ordered_unique_and_exclude_code_and_media() {
    let ids = [Id::new_v4(), Id::new_v4(), Id::new_v4(), Id::new_v4()];
    let [page, db, block, hidden] = ids;
    let text = format!(
        "\
# [one][project]\n\n\
- [two](parchment://database/{db})\n\
- [three](parchment://block/{block})\n\
- [again][project]\n\n\
[project]: parchment://page/{page}\n\n\
![anything](parchment://page/{hidden}) ![](https://example.org/a.png)\n\n\
`[secret](parchment://page/{hidden})`\n\n\
```\n[secret](parchment://page/{hidden})\n```\n"
    );
    assert_eq!(parse(&text).references(), ids[..3]);
    for url in [
        "file:///tmp/secret",
        "mailto:nobody@example.test",
        "javascript:alert(1)",
        "parchment://page/bad",
    ] {
        assert!(Link::parse(url).is_none());
    }
}

#[test]
fn renders_a_mixed_transcript_in_a_narrow_column_and_follows_the_link() {
    let mut w = Workspace::default();
    let page = w.add_page("Shopping list with a long name", None);
    let doc = parse(&format!(
        "\
A [stale](parchment://page/{page}) here.\n\n\
> **Important**, *timely*, ~~wrong~~, `command`\n\n\
1. first\n2. second\n   - [x] Done\n\n\
|Item|Value|Notes|More|\n|---|---:|---|---|\n|One|2|three|four|\n\n\
---\n\n\
```rust\nfn main() {{}}\n```\n\n\
$\\frac{{1}}{{2}}$ plus $x^2$\n\n\
$$\n\\sqrt{{3}}\n$$\n\n\
```parchment\n{{\"kind\":\"page\",\"id\":\"{page}\"}}\n```\n\n\
![alt](https://example.org/404.png)\n\n<script>ignored()</script>"
    ));
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.enable_accesskit();
    let mut actions = Vec::new();
    let mut frame = |events| {
        let mut visible = false;
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(225., 1600.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(205.);
                show(ui, &doc, &w, &mut actions, &mut |_, spec, _| {
                    assert_eq!(spec.id, Some(page));
                    visible = true;
                });
                assert!(ui.min_rect().width() <= 206., "{}", ui.min_rect().width());
            },
        );
        assert!(visible);
        let link = out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                if node.role() != egui::Role::Link || node.label()? != w.item_name(page) {
                    return None;
                }
                let bounds = node.bounds()?;
                Some(pos2(
                    (bounds.x0 + bounds.x1) as f32 / 2.,
                    (bounds.y0 + bounds.y1) as f32 / 2.,
                ))
            });
        out.drop_without_applying_deltas();
        link
    };
    let pos = frame(Vec::new()).expect("inline link");
    for pressed in [true, false] {
        frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]);
    }
    assert!(matches!(&actions[..], [Action::Open(id)] if *id == page));
}

#[test]
fn inline_names_and_values_are_live_and_respect_trash() {
    use crate::database::{Collection, PropertyKind, Value};
    let mut w = Workspace::default();
    let mut db = Collection::new("Sales");
    let row = db.add_record(&mut w.pages, "Desk");
    let col = db.add_property("Cost", PropertyKind::Number);
    db.records
        .get_mut(&row)
        .unwrap()
        .insert(col, Value::Number(18.));
    let db_id = db.id;
    w.collections.insert(db_id, db);
    let link = Link::parse(&format!("parchment://property/{row}/{col}")).unwrap();
    assert_eq!(link.label(&w, "fake").as_deref(), Some("18"));
    w.collections
        .get_mut(&db_id)
        .unwrap()
        .records
        .get_mut(&row)
        .unwrap()
        .insert(col, Value::Number(35.));
    assert_eq!(link.label(&w, "fake").as_deref(), Some("35"));
    w.pages.get_mut(&row).unwrap().title = "Chair".into();
    assert_eq!(Link::Page(row).label(&w, "old").as_deref(), Some("Chair"));
    w.pages.get_mut(&row).unwrap().trashed = true;
    assert_eq!(Link::Page(row).label(&w, "old"), None);
    assert_eq!(link.label(&w, "fake"), None);
}
