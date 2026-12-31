use super::*;
use crate::model::{Block, BlockKind};
use egui::Event;

#[test]
fn fit_pointer_zoom_and_revealing_a_new_branch() {
    let bounds = Rect::from_min_max(pos2(-700., -200.), pos2(1000., 250.));
    let area = Rect::from_min_size(pos2(15., 20.), vec2(340., 420.));
    let mut view = View::default();
    view.fit(area, bounds);
    assert!(area.contains_rect(view.screen(area, bounds)));
    let cursor = vec2(14., -31.);
    let point = (cursor - view.pan) / view.zoom;
    view.zoom_at(1.2, cursor);
    assert!((point * view.zoom + view.pan - cursor).length() < 0.001);
    let branch = Rect::from_center_size(pos2(910., 30.), vec2(210., 76.));
    view.reveal(area, branch);
    assert!(area.contains_rect(view.screen(area, branch)));
}

#[test]
fn live_embed_resolves_new_titles_and_suppresses_hidden_content() {
    let mut workspace = Workspace::default();
    let folder = workspace.add_page("Folder", None);
    let target = workspace.add_page("First", Some(folder));
    let mut page = Page::new_mind_map("Topics");
    page.blocks[0] = Block::of(BlockKind::PageEmbed { page: Some(target) });
    let map = page.mind_map.as_ref().unwrap();
    let preview = |workspace: &Workspace| {
        let arranged = arrange(&page, map, workspace, None, None);
        let card = &arranged[0].card;
        (card.title(), card.link().map(|p| p.id))
    };
    assert_eq!(preview(&workspace), ("First".to_string(), Some(target)));
    workspace.pages.get_mut(&target).unwrap().title = "Second".into();
    assert_eq!(preview(&workspace), ("Second".to_string(), Some(target)));
    workspace.pages.get_mut(&folder).unwrap().trashed = true;
    assert_eq!(preview(&workspace), ("Page unavailable".to_string(), None));
}

fn map_frame(
    ctx: &egui::Context,
    page: &Page,
    embedded: bool,
    events: Vec<Event>,
) -> (Option<Action>, View) {
    let mut result = None;
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 540.))),
            events,
            ..Default::default()
        },
        |ui| {
            let id = ui.next_auto_id().with(("mind-map", page.id, embedded));
            let action = show(
                ui,
                page,
                &Workspace::default(),
                &mut Default::default(),
                Some(page.mind_map.as_ref().unwrap().root),
                embedded,
                540.,
            );
            result = Some((action, ui.data(|data| data.get_temp::<View>(id)).unwrap()));
        },
    )
    .drop_without_applying_deltas();
    result.unwrap()
}

#[test]
fn middle_and_right_drags_pan_once_from_background_nodes_and_resize_grips() {
    let mut page = Page::new_mind_map("Map");
    for button in [PointerButton::Middle, PointerButton::Secondary] {
        for (from, locked, embedded) in [
            (pos2(140., 80.), false, false),
            (pos2(480., 253.), false, false),
            (pos2(577., 275.), false, false),
            (pos2(480., 253.), true, false),
            (pos2(480., 253.), false, true),
        ] {
            page.locked = locked;
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let frame = |events| {
                let (action, view) = map_frame(&ctx, &page, embedded, events);
                assert_eq!(action, None);
                assert!(view.drag.is_none() && view.resize.is_none());
                assert!(!egui::Popup::is_any_open(&ctx));
                view.pan
            };
            let press = |pos, pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let pan = frame(vec![]);
            assert_eq!(
                frame(vec![Event::PointerMoved(from), press(from, true)]),
                pan
            );
            let delta = vec2(51., 32.);
            assert_eq!(frame(vec![Event::PointerMoved(from + delta)]), pan + delta);
            assert_eq!(frame(vec![]), pan + delta);
            let outside = pos2(990., 380.);
            let end = pan + (outside - from);
            assert_eq!(
                frame(vec![Event::PointerMoved(outside), press(outside, false)]),
                end
            );
            assert_eq!(frame(vec![Event::PointerMoved(from)]), end);
        }
    }
}

#[test]
fn right_click_within_click_tolerance_still_opens_the_node_menu() {
    let page = Page::new_mind_map("Map");
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let frame = |events| map_frame(&ctx, &page, false, events).1.pan;
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let from = pos2(480., 253.);
    let to = from + vec2(1., 2.);
    let initial = frame(vec![]);
    frame(vec![Event::PointerMoved(from), press(from, true)]);
    assert_eq!(frame(vec![Event::PointerMoved(to)]), initial);
    assert_eq!(frame(vec![press(to, false)]), initial);
    assert!(egui::Popup::is_any_open(&ctx));
}

#[test]
fn dragging_a_node_only_emits_one_edit_and_embeds_cannot_modify_the_source() {
    let mut page = Page::new_mind_map("Map");
    let root = page.mind_map.as_ref().unwrap().root;
    let right = page
        .add_map_node(root, Block::of(BlockKind::Paragraph))
        .unwrap();
    let left = page
        .add_map_node(root, Block::of(BlockKind::Paragraph))
        .unwrap();
    for (locked, embedded) in [(false, false), (true, false), (false, true)] {
        page.locked = locked;
        for (to, expected) in [
            (pos2(800., 323.), Action::Move(right, 42, 70)),
            (pos2(202., 253.), Action::Reparent(right, left)),
        ] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let frame = |events| map_frame(&ctx, &page, embedded, events).0;
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let from = pos2(758., 253.);
            frame(vec![]);
            assert_eq!(
                frame(vec![Event::PointerMoved(from), button(from, true)]),
                None
            );
            assert_eq!(frame(vec![Event::PointerMoved(to)]), None);
            assert_eq!(frame(vec![]), None);
            let action = frame(vec![button(to, false)]);
            assert_eq!(action, (!locked && !embedded).then_some(expected));
        }
    }
}

#[test]
fn fitted_mobile_map_keeps_the_add_target_visible_and_clear_of_other_nodes() {
    let mut page = Page::new_mind_map("Garden");
    let root = page.mind_map.as_ref().unwrap().root;
    let child = page
        .add_map_node(root, Block::of(BlockKind::Paragraph))
        .unwrap();
    let w = Workspace::default();
    let mut nodes = arrange(&page, page.mind_map.as_ref().unwrap(), &w, None, None);
    let canvas = Rect::from_min_size(Pos2::ZERO, vec2(374., 560.));
    let area = canvas.shrink(16.);
    let mut view = View::default();
    view.fit(area, nodes[0].rect.union(nodes[1].rect));
    for node in &mut nodes {
        node.rect = view.screen(area, node.rect);
    }
    let node = nodes.iter().find(|n| n.data.id == child).unwrap();
    let button = add_button_rect(node, &nodes, canvas, true).unwrap();
    assert!(canvas.contains_rect(button));
    assert!(button.center().y > node.rect.bottom());
    assert!(!button.intersects(nodes[0].rect));
}

#[test]
fn resizing_a_corner_is_one_edit_and_can_be_cancelled() {
    let mut page = Page::new_mind_map("Resize");
    let root = page.mind_map.as_ref().unwrap().root;
    for (locked, embedded, cancel) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        page.locked = locked;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |events| map_frame(&ctx, &page, embedded, events).0;
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let from = pos2(577., 275.);
        let to = from + vec2(92., 65.);
        frame(vec![]);
        assert_eq!(
            frame(vec![Event::PointerMoved(from), button(from, true)]),
            None
        );
        assert_eq!(frame(vec![Event::PointerMoved(to)]), None);
        assert_eq!(frame(vec![]), None);
        if cancel {
            assert_eq!(
                frame(vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE
                }]),
                None
            );
        }
        let result = frame(vec![button(to, false)]);
        assert_eq!(
            result,
            (!locked && !embedded && !cancel).then_some(Action::Resize(root, Some([302, 125])))
        );
        assert_eq!(frame(vec![]), None);
    }
}

#[test]
fn resize_uses_map_units_and_stays_within_bounds() {
    let resize = Resize {
        node: crate::model::new_id(),
        original: Rect::from_min_size(pos2(5., 20.), vec2(105., 30.)),
        press: pos2(105., 45.),
        original_pan: Vec2::ZERO,
    };
    assert_eq!(resize.size(pos2(125., 90.), 0.5), [250, 150]);
    assert_eq!(resize.size(pos2(0., 0.), 0.5), MapNode::MIN_SIZE);
    assert_eq!(resize.size(pos2(1500., 2222.), 0.5), MapNode::MAX_SIZE);
}

#[test]
fn automatic_layout_keeps_gaps_when_a_branch_grows() {
    let mut page = Page::new_mind_map("Trip");
    let root = page.mind_map.as_ref().unwrap().root;
    let child = page
        .add_map_node(root, Block::of(BlockKind::Paragraph))
        .unwrap();
    page.add_map_node(root, Block::of(BlockKind::Bullet))
        .unwrap();
    page.add_map_node(root, Block::of(BlockKind::Bullet))
        .unwrap();
    page.add_map_node(child, Block::of(BlockKind::Quote))
        .unwrap();
    let map = page.mind_map.as_mut().unwrap();
    map.nodes[0].size = Some([310, 140]);
    map.nodes[4].size = Some([156, 92]);
    let w = Workspace::default();
    let resized = arrange(
        &page,
        page.mind_map.as_ref().unwrap(),
        &w,
        None,
        Some((child, [420, 196])),
    );
    assert_eq!(resized[1].rect.left() - resized[0].rect.right(), 68.);
    assert_eq!(resized[4].rect.left() - resized[1].rect.right(), 68.);
    assert_eq!(resized[3].rect.top() - resized[1].rect.bottom(), 26.);
    assert_eq!(resized[0].rect.left() - resized[2].rect.right(), 68.);
}

fn card_text(workspace: &Workspace, page: &Page, embedded: bool) -> Vec<String> {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 650.))),
            ..Default::default()
        },
        |ui| {
            show(
                ui,
                page,
                workspace,
                &mut Default::default(),
                None,
                embedded,
                600.,
            );
        },
    );
    let text = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    out.drop_without_applying_deltas();
    text
}

#[test]
fn excerpts_follow_source_changes_and_never_expand_missing_blocks() {
    use crate::model::RichText;
    let mut w = Workspace::default();
    let src = w.add_page("Source", None);
    let p = w.pages.get_mut(&src).unwrap();
    p.blocks[0].text = RichText::from_plain("Private sibling");
    let mut selected = Block::of(BlockKind::Checklist { checked: false });
    selected.text = RichText::from_plain("Call Max");
    let id = selected.id;
    p.blocks.push(selected);
    let mut map = Page::new_mind_map("Planning");
    map.blocks[0].kind = BlockKind::PageEmbed { page: Some(src) };
    map.blocks[0].embedded_blocks = vec![id];
    let labels = card_text(&w, &map, false);
    assert!(labels.iter().any(|s| s == "Call Max"));
    assert!(!labels.iter().any(|s| s == "Private sibling"));
    w.pages.get_mut(&src).unwrap().blocks[1].text = RichText::from_plain("Call Mia");
    let labels = card_text(&w, &map, true);
    assert!(labels.iter().any(|s| s == "Call Mia"));
    assert!(!labels.iter().any(|s| s == "Call Max"));
    w.pages.get_mut(&src).unwrap().remove_block(1);
    let labels = card_text(&w, &map, false);
    assert!(labels.iter().any(|s| s.contains("unavailable")));
    assert!(!labels.iter().any(|s| s == "Private sibling"));
    w.pages.get_mut(&src).unwrap().trashed = true;
    assert!(!card_text(&w, &map, true).iter().any(|s| s == "Source"));
}

#[test]
fn inline_databases_show_computed_values_sorted_filtered_rows_and_no_trashed_records() {
    use crate::database::{Field, Filter, Operator, Sort, Value};
    let mut w = Workspace::default();
    let recipe = crate::app::example::populate(&mut w);
    let db = w
        .collections
        .values_mut()
        .find(|d| d.name == "Projects")
        .unwrap();
    let view = &mut db.views[0];
    let mut page = Page::new_mind_map("Checklist");
    page.blocks[0].kind = BlockKind::DatabaseView { view: view.id };
    view.filters.push(Filter {
        field: Field::Title,
        op: Operator::Contains,
        value: Some(Value::Text("o".into())),
    });
    view.sorts = vec![Sort {
        field: Field::Title,
        descending: true,
    }];
    let labels = card_text(&w, &page, false);
    for expected in ["Recipe notebook", "€48", "€32", "Holiday photos", "€22"] {
        assert!(
            labels.iter().any(|s| s == expected),
            "{expected} not shown in {labels:?}"
        );
    }
    assert!(
        labels.iter().position(|s| s == "Recipe notebook")
            < labels.iter().position(|s| s == "Holiday photos")
    );
    assert!(!labels.iter().any(|s| s == "Desk lamp"));
    w.pages.get_mut(&recipe).unwrap().trashed = true;
    let labels = card_text(&w, &page, true);
    assert!(!labels.iter().any(|s| s == "Recipe notebook" || s == "€48"));
}

#[test]
fn excerpt_can_target_a_live_database_and_ignore_other_blocks() {
    use crate::model::RichText;
    let mut w = Workspace::default();
    crate::app::example::populate(&mut w);
    let projects = w
        .collections
        .values()
        .find(|d| d.name == "Projects")
        .unwrap();
    let view = projects.views[0].id;
    let source = w.add_page("Budget", None);
    let note = w.pages.get_mut(&source).unwrap();
    note.blocks[0].text = RichText::from_plain("Outside selection");
    let db = Block::of(BlockKind::DatabaseView { view });
    let mut map = Page::new_mind_map("Plan");
    map.blocks[0].kind = BlockKind::PageEmbed { page: Some(source) };
    map.blocks[0].embedded_blocks.push(db.id);
    note.blocks.push(db);
    let labels = card_text(&w, &map, false);
    assert!(labels.iter().any(|s| s == "Recipe notebook"));
    assert!(!labels.iter().any(|s| s == "Outside selection"));
    w.collections.clear();
    let labels = card_text(&w, &map, false);
    assert!(labels.iter().any(|s| s == "Database unavailable"));
}

fn wheel(unit: egui::MouseWheelUnit, y: f32, modifiers: egui::Modifiers) -> Event {
    Event::MouseWheel {
        unit,
        delta: vec2(0., y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers,
    }
}

#[test]
fn wheel_response_is_immediate_and_preserves_document_scrolling() {
    use egui::{Modifiers, MouseWheelUnit};
    let opts = egui::InputOptions::default();
    let line = wheel(MouseWheelUnit::Line, 1., Modifiers::NONE);
    let point = wheel(
        MouseWheelUnit::Point,
        opts.line_scroll_speed,
        Modifiers::NONE,
    );
    let amount = zoom_factor(std::slice::from_ref(&line), opts, 900., false);
    assert_eq!(amount, (opts.line_scroll_speed * 0.003).exp());
    assert_eq!(amount, zoom_factor(&[point], opts, 900., false));
    assert_eq!(zoom_factor(&[line], opts, 900., true), 1.);
    assert!(
        zoom_factor(
            &[wheel(MouseWheelUnit::Line, -1., Modifiers::CTRL)],
            opts,
            900.,
            true
        ) < 1.
    );
    assert_eq!(
        zoom_factor(
            &[wheel(MouseWheelUnit::Point, 18., Modifiers::SHIFT)],
            opts,
            900.,
            false
        ),
        1.
    );
    assert_eq!(zoom_factor(&[Event::Zoom(1.3)], opts, 900., true), 1.3);
}

#[test]
fn fractional_zoom_reuses_node_glyphs_and_stops_with_the_wheel() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new_mind_map("Project plan");
    page.blocks[0].text = crate::model::RichText::from_plain("Project plan");
    let workspace = Workspace::default();
    let mut databases = crate::database_ui::DatabaseUi::default();
    let mut frame = |events| {
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 650.))),
                events,
                ..Default::default()
            },
            |ui| {
                show(ui, &page, &workspace, &mut databases, None, false, 600.);
            },
        );
        let label = out.shapes.iter().find_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.job.text == "Project plan"
            {
                let transform = shape.transform_after_tessellation;
                let rect = transform * Rect::from_min_size(t.pos, t.galley.size());
                assert!(shape.clip_rect.expand(1.).contains_rect(rect));
                return Some((t.galley.clone(), transform.scaling));
            }
            None
        });
        out.drop_without_applying_deltas();
        label.unwrap()
    };
    frame(vec![Event::PointerMoved(pos2(500., 300.))]);
    let (normal, base) = frame(vec![]);
    let (scaled, after) = frame(vec![wheel(
        egui::MouseWheelUnit::Line,
        -1.,
        egui::Modifiers::NONE,
    )]);
    assert!(after < base);
    assert!(std::sync::Arc::ptr_eq(&normal, &scaled));
    for _ in 0..5 {
        assert_eq!(frame(vec![]).1, after);
    }
    let (pinch, larger) = frame(vec![Event::Zoom(1.531)]);
    assert!(larger > base);
    assert!(std::sync::Arc::ptr_eq(&normal, &pinch));
}

#[test]
fn expanding_a_live_embed_has_room_for_the_document_and_is_never_recursive() {
    let mut w = Workspace::default();
    let target = w.add_page("Source", None);
    let mut page = Page::new_mind_map("Map");
    let map = page.mind_map.as_ref().unwrap();
    page.blocks[0].kind = BlockKind::PageEmbed { page: Some(target) };
    w.pages.get_mut(&target).unwrap().blocks[0].kind = BlockKind::PageEmbed {
        page: Some(page.id),
    };
    let closed = arrange(&page, map, &w, None, None);
    let expanded = layout::arrange_with_previews(&page, map, &w, None, None, |_| Some(target));
    assert!(expanded[0].card.is_expanded());
    assert!(expanded[0].rect.height() > closed[0].rect.height() + 150.);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.run_ui(Default::default(), |ui| {
        let c = &expanded[0].card;
        c.paint(
            ui,
            egui::Id::unique("embed"),
            Rect::from_min_size(pos2(10., 10.), c.size()),
            Color32::WHITE,
            1.,
            &mut Default::default(),
        );
    })
    .drop_without_applying_deltas();
}

#[test]
fn a_database_does_not_push_the_following_note_to_the_bottom_of_a_tall_card() {
    let mut w = Workspace::default();
    crate::app::example::populate(&mut w);
    let view = w.collections.values().next().unwrap().views[0].id;
    let mut card = cards::Card::default();
    let table = Block::of(BlockKind::DatabaseView { view });
    let mut line = Block::of(BlockKind::Paragraph);
    line.text = crate::model::RichText::from_plain("After table");
    card.push(&table, &w);
    card.push(&line, &w);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let out = ctx.run_ui(Default::default(), |ui| {
        card.paint(
            ui,
            egui::Id::unique("tall"),
            Rect::from_min_size(pos2(0., 0.), vec2(500., 620.)),
            Color32::WHITE,
            1.,
            &mut Default::default(),
        );
    });
    let height = database::Database::resolve(&w, view).unwrap().height();
    let top = out
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.job.text == "After table"
            {
                return Some((shape.transform_after_tessellation * t.pos).y);
            }
            None
        })
        .unwrap();
    out.drop_without_applying_deltas();
    assert!((height..height + 32.).contains(&top), "{height} {top}");
}
