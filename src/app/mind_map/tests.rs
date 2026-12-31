use super::*;
use egui::{Event, Pos2, RawInput};

fn frame(app: &mut Notebook, ctx: &egui::Context, width: f32, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 780.))),
        events,
        ..Default::default()
    };
    let mut frame = eframe::Frame::_new_kittest();
    ctx.run_ui(input, |ui| app.ui(ui, &mut frame))
        .drop_without_applying_deltas();
}

#[test]
fn editing_in_wide_and_narrow_layouts_stays_in_the_branch_and_undo_restores_it() -> Result<()> {
    for width in [1280., 380.] {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("app.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        app.preferences.apply(&ctx);
        let parent = app.recent_page;
        app.add_mind_map(parent);
        let Route::Page(id) = app.route() else {
            panic!()
        };
        assert_eq!(app.workspace.pages[&id].parent, parent);
        let root = app.workspace.pages[&id].mind_map.as_ref().unwrap().root;
        frame(&mut app, &ctx, width, vec![]);
        app.map_action(id, MapAction::Child(root));
        let node = app.tabs.current().map.selected.unwrap();
        assert_ne!(node, root);
        frame(&mut app, &ctx, width, vec![]);
        frame(
            &mut app,
            &ctx,
            width,
            vec![Event::Text("First branch".into())],
        );
        let content = |app: &Notebook| {
            draft(&app.workspace.pages[&id], node).blocks[0]
                .text
                .plain()
        };
        assert_eq!(content(&app), "First branch", "{width} points");
        assert!(
            draft(&app.workspace.pages[&id], root).blocks[0]
                .text
                .is_empty()
        );
        app.history(false);
        assert_eq!(content(&app), "");
        app.history(true);
        assert_eq!(content(&app), "First branch");
        app.workspace.validate()?;
    }
    Ok(())
}

#[test]
fn locked_map_reveals_a_nested_hit_without_editing_any_other_branch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("map.sqlite3"), None, false)?;
    app.add_mind_map(None);
    let Route::Page(id) = app.route() else {
        panic!()
    };
    let page = app.workspace.pages.get_mut(&id).unwrap();
    let root = page.mind_map.as_ref().unwrap().root;
    page.blocks[0].kind = BlockKind::Heading1;
    page.blocks[0].folded = true;
    let block = Block::of(BlockKind::Paragraph);
    let hit = block.id;
    let node = page
        .add_map_node(root, Block::in_layout(vec![block]))
        .unwrap();
    page.locked = true;
    let before = page.clone();
    let tab = app.tabs.current_mut();
    tab.reveal_block(page, hit);
    assert_eq!(tab.map.selected, Some(node));
    assert!(tab.map.editing);
    assert!(tab.locked_preview.as_ref().unwrap().1.blocks[0].folded);
    app.map_action(id, MapAction::Move(node, 80, 50));
    app.map_action(id, MapAction::Child(node));
    assert_eq!(app.workspace.pages[&id], before);
    Ok(())
}

#[test]
fn a_resized_node_can_be_undone_redone_and_reset() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("map.sqlite3"), None, false)?;
    app.add_mind_map(None);
    let Route::Page(id) = app.route() else {
        panic!()
    };
    let root = app.workspace.pages[&id].mind_map.as_ref().unwrap().root;
    let size = |app: &Notebook| app.workspace.pages[&id].mind_map.as_ref().unwrap().nodes[0].size;
    let before = app.snapshot();
    app.map_action(id, MapAction::Resize(root, Some([310, 130])));
    app.record_edit(before, false);
    assert_eq!(size(&app), Some([310, 130]));
    app.history(false);
    assert_eq!(size(&app), None);
    app.history(true);
    assert_eq!(size(&app), Some([310, 130]));
    app.map_action(id, MapAction::Resize(root, None));
    assert_eq!(size(&app), None);
    app.map_action(id, MapAction::Resize(root, Some([320, 240])));
    app.map_action(id, MapAction::Reset);
    assert_eq!(size(&app), None);
    Ok(())
}

#[test]
fn embed_picker_uses_the_screen_not_the_last_prompt_or_filter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("map.sqlite3"), None, false)?;
    app.add_mind_map(None);
    let Route::Page(id) = app.route() else {
        panic!()
    };
    let parent = app.workspace.pages[&id].mind_map.as_ref().unwrap().root;
    for i in 0..60 {
        app.workspace.add_page(format!("Source {i:02}"), None);
    }
    let target = app.workspace.add_page("Large note", None);
    app.workspace.pages.get_mut(&target).unwrap().blocks = (0..60)
        .map(|i| {
            let mut block = Block::of(BlockKind::Paragraph);
            block.text = crate::model::RichText::from_plain(format!("Paragraph {i}"));
            block
        })
        .collect();
    let links = links::Index::new(&app.workspace, &app.saved);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut show = |prompt, size| {
        app.tabs.current_mut().map.prompt = Some(prompt);
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        for _ in 0..3 {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| app.map_prompt(ui, id, &links),
            )
            .drop_without_applying_deltas();
        }
        let area = ctx
            .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
            .unwrap();
        assert!(screen.contains_rect(area), "{area:?}");
        area
    };
    let pages = |query: &str| Prompt::Embed {
        parent,
        query: query.into(),
        focus: true,
        blocks: true,
    };
    let blocks = || Prompt::Blocks {
        parent,
        target,
        picker: BlockPicker::new(&[]),
    };
    let desktop = vec2(1200., 800.);
    let phone = vec2(360., 315.);
    let full = show(pages(""), desktop);
    assert!(full.height() > 450., "{full:?}");
    assert_eq!(show(pages("Source 59"), desktop), full);
    assert_eq!(show(pages("No such page"), desktop), full);
    assert!(show(pages(""), phone).height() < full.height());
    assert!(show(blocks(), desktop).height() > 500.);
    show(blocks(), phone);
    assert_eq!(show(pages(""), desktop), full);
    Ok(())
}
