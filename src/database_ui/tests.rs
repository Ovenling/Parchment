use std::cell::Cell;

use super::*;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, vec2};

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Default::default(),
    }
}

fn finger(phase: egui::TouchPhase, pos: Pos2) -> Vec<Event> {
    use egui::TouchPhase::*;
    let mut events = vec![Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    }];
    match phase {
        Start => events.extend([Event::PointerMoved(pos), button(pos, true)]),
        Move => events.push(Event::PointerMoved(pos)),
        End => events.extend([button(pos, false), Event::PointerGone]),
        Cancel => events.push(Event::PointerGone),
    }
    events
}

#[test]
fn database_query_cache_tracks_view_search_day_and_workspace_changes() {
    let mut w = Workspace::default();
    let mut db = Collection::new("Tasks");
    let id = db.id;
    let a = db.add_record(&mut w.pages, "Apples");
    let b = db.add_record(&mut w.pages, "Bananas");
    let mut view = db.views[0].clone();
    view.sorts = vec![Sort {
        field: Field::Title,
        descending: false,
    }];
    w.collections.insert(id, db);
    let mut ui = DatabaseUi::default();
    ui.invalidate_queries();
    let query =
        |ui: &mut DatabaseUi, w: &Workspace, view: &View, text: Option<&str>, expected: &[Id]| {
            let result = ui.query_rows(w, id, view, text.map(str::to_owned));
            assert_eq!(result.rows, expected);
            let ptr = result.rows.as_ptr();
            ui.queries.as_mut().unwrap().push(result);
            ptr
        };
    let first = query(&mut ui, &w, &view, None, &[a, b]);
    assert_eq!(first, query(&mut ui, &w, &view, None, &[a, b]));
    view.sorts[0].descending = true;
    query(&mut ui, &w, &view, None, &[b, a]);
    query(&mut ui, &w, &view, Some("apple"), &[a]);
    ui.queries.as_mut().unwrap()[0].date = chrono::NaiveDate::MIN;
    w.pages.get_mut(&a).unwrap().title = "Oranges".into();
    query(&mut ui, &w, &view, Some("apple"), &[]);
    w.pages.get_mut(&a).unwrap().trashed = true;
    ui.invalidate_queries();
    query(&mut ui, &w, &view, None, &[b]);
}

#[test]
fn cached_view_reorders_and_filters_only_changed_and_dependent_rows() {
    use crate::database::computed::{Rollup, RollupOperation};
    use crate::database::formula::Formula;
    let mut w = Workspace::default();
    let mut inputs = Collection::new("Inputs");
    let cost = inputs.add_property("Price", PropertyKind::Number);
    let mut totals = Collection::new("Totals");
    let related = totals.add_relation("Links", inputs.id);
    let total = totals.add_property("Total", PropertyKind::Rollup);
    totals.properties.last_mut().unwrap().rollup = Some(Rollup {
        relation: related,
        target: Some(cost),
        operation: RollupOperation::Sum,
    });
    let doubled = totals.add_property("Twice", PropertyKind::Formula);
    totals.properties.last_mut().unwrap().formula =
        Some(Formula::parse("[Total] * 2", |_| Ok(total)).unwrap());
    let [(x, a), (_, b)] = [1., 3.].map(|price| {
        let item = inputs.add_record(&mut w.pages, "Item");
        inputs
            .records
            .get_mut(&item)
            .unwrap()
            .insert(cost, Value::Number(price));
        let row = totals.add_record(&mut w.pages, "Total");
        totals
            .records
            .get_mut(&row)
            .unwrap()
            .insert(related, Value::Relation(vec![item]));
        (item, row)
    });
    let mut view = totals.views[0].clone();
    view.sorts = vec![Sort {
        field: Field::Property(doubled),
        descending: false,
    }];
    view.filters = vec![Filter {
        field: Field::Property(related),
        op: Operator::IsSet,
        value: None,
    }];
    let (source, id) = (inputs.id, totals.id);
    w.collections.insert(source, inputs);
    w.collections.insert(id, totals);
    let mut ui = DatabaseUi::default();
    ui.invalidate_queries();
    let result = ui.query_rows(&w, id, &view, None);
    assert_eq!(result.rows, vec![a, b]);
    ui.queries.as_mut().unwrap().push(result);
    for (price, order) in [(5., vec![b, a]), (2., vec![a, b])] {
        let before = w.clone();
        w.collections
            .get_mut(&source)
            .unwrap()
            .records
            .get_mut(&x)
            .unwrap()
            .insert(cost, Value::Number(price));
        ui.refresh_rows(&w, &BTreeSet::from([(source, x)]), Some(&before));
        let result = &ui.queries.as_ref().unwrap()[0];
        assert_eq!(result.rows, order);
        assert_eq!(
            result
                .computed
                .value(&w.collections[&id].records[&a], a, doubled),
            Some(&Value::Number(price * 2.))
        );
    }
    let before = w.clone();
    w.collections
        .get_mut(&id)
        .unwrap()
        .records
        .get_mut(&a)
        .unwrap()
        .remove(&related);
    ui.refresh_rows(&w, &BTreeSet::from([(id, a)]), Some(&before));
    assert_eq!(ui.queries.as_ref().unwrap()[0].rows, vec![b]);
}

#[test]
fn database_phone_views_and_embeds_fit_with_long_titles() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let mut db = Collection::new("An extremely long title for a database of research projects");
    let collection = db.id;
    let when = db.add_property("Date of last visit", PropertyKind::Date);
    let status = db.properties[0].id;
    let id = db.add_record(&mut workspace.pages, "A long record title for this example");
    let cells = db.records.get_mut(&id).unwrap();
    cells.insert(status, Value::Select(db.properties[0].options[0].id));
    cells.insert(when, Value::Date(chrono::Local::now().date_naive()));
    let views = Layout::ALL.map(|layout| {
        let view = db.add_view(format!("{} with a long name", layout.label()), layout);
        (layout, view)
    });
    workspace.collections.insert(collection, db);
    let mut pane = DatabaseUi::default();
    for (layout, view) in views {
        pane.select_view(collection, view);
        for (width, height, embedded) in
            [(308., 600., false), (265., 620., true), (644., 320., false)]
        {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    let opened = pane.show(
                        ui,
                        &mut workspace,
                        collection,
                        embedded.then_some(view),
                        None,
                    );
                    assert!(opened.is_none());
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{layout:?} at {width} -> {:?}",
                        ui.min_rect()
                    );
                },
            )
            .drop_without_applying_deltas();
            assert_eq!(pane.selected_view(collection), Some(view));
        }
    }
}

fn phone_frame(
    ctx: &egui::Context,
    pane: &mut DatabaseUi,
    workspace: &mut Workspace,
    collection: Id,
    events: Vec<Event>,
) -> BTreeMap<String, Pos2> {
    let out = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 640.))),
            events,
            ..Default::default()
        },
        |ui| assert!(pane.show(ui, workspace, collection, None, None).is_none()),
    );
    let labels = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => {
                Some((t.galley.job.text.clone(), t.pos + t.galley.size() * 0.5))
            }
            _ => None,
        })
        .collect();
    out.drop_without_applying_deltas();
    labels
}

#[test]
fn table_swipe_scrolls_past_columns_without_selecting_or_editing_records() {
    use egui::TouchPhase::*;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    let collection = db.id;
    db.add_property("Long description", PropertyKind::Text);
    db.add_property("More", PropertyKind::Number);
    for i in 0..40 {
        db.add_record(&mut workspace.pages, format!("Item {i:02}"));
    }
    workspace.collections.insert(collection, db);
    let before = workspace.clone();
    let mut pane = DatabaseUi::default();
    let mut frame = |events| phone_frame(&ctx, &mut pane, &mut workspace, collection, events);
    frame(vec![]);
    let initial = frame(vec![]);
    let from = initial["Item 04"];
    let to = from - vec2(72., 56.);
    frame(finger(Start, from));
    frame(finger(Move, from - vec2(32., 28.)));
    frame(finger(Move, to));
    frame(finger(End, to));
    let moved = frame(vec![]);
    assert!(moved["Status"].x < initial["Status"].x - 20.);
    assert!(moved["Item 04"].y < from.y - 20.);
    assert!(moved.contains_key("New record"));
    assert_eq!(workspace, before);
}

#[test]
fn touch_board_drag_requires_arrange_and_done_restores_browsing() {
    use egui::TouchPhase::*;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    db.properties[0].options[2].name = "Finished".into();
    let collection = db.id;
    let status = db.properties[0].id;
    let id = db.add_record(&mut workspace.pages, "Pencils");
    let first = db.properties[0].options[0].id;
    db.records
        .get_mut(&id)
        .unwrap()
        .insert(status, Value::Select(first));
    let mut pane = DatabaseUi::default();
    pane.select_view(collection, db.views[1].id);
    workspace.collections.insert(collection, db);
    let mut frame = |events| phone_frame(&ctx, &mut pane, &mut workspace, collection, events);
    frame(vec![]);
    let labels = frame(vec![]);
    let start = labels["Pencils"];
    let to = start + vec2(36., 0.);
    for (step, mode) in ["Arrange", "Done", "Arrange"].into_iter().enumerate() {
        let labels = frame(vec![]);
        assert!(labels.contains_key(mode));
        frame(finger(Start, start));
        frame(finger(Move, to));
        assert_eq!(
            egui::DragAndDrop::has_payload_of_type::<DraggedCard>(&ctx),
            step == 1
        );
        frame(finger(End, to));
        if step == 2 {
            break;
        }
        let point = labels[mode];
        frame(finger(Start, point));
        frame(finger(End, point));
    }
    assert_eq!(
        workspace.collections[&collection].records[&id][&status],
        Value::Select(first)
    );
}

#[test]
fn phone_database_settings_fit_above_a_keyboard() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    let collection = db.id;
    let status = db.properties[0].id;
    db.add_property(
        "Expected completion date of the entire project",
        PropertyKind::Date,
    );
    workspace.collections.insert(collection, db);
    for section in [
        SettingsPanel::View,
        SettingsPanel::Properties,
        SettingsPanel::Visibility,
        SettingsPanel::Sort,
        SettingsPanel::Filters,
        SettingsPanel::Column(Field::Property(status)),
        SettingsPanel::AddColumn,
    ] {
        for height in [240., 640.] {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(320., height));
            let mut popup = None;
            for _ in 0..3 {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        ui.add_space(96.);
                        let button = ui.add(quiet_icon(ui, Icon::Filter));
                        let panel = Dropdown::new(section, &button, false);
                        let key = ui.make_persistent_id(section);
                        settings::show(ui, key, &mut workspace, collection, Some(0), panel, false);
                        popup = ctx.read_response(panel.popup_id(key));
                    },
                )
                .drop_without_applying_deltas();
            }
            let rect = popup.unwrap().rect;
            assert!(
                screen.expand(1.).contains_rect(rect),
                "{section:?}: {rect:?} outside {screen:?}"
            );
        }
    }
}

#[test]
fn filter_dropdown_follows_its_trigger_and_dismisses_on_outside_click() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let db = Collection::new("Projects");
    let collection = db.id;
    workspace.collections.insert(collection, db);
    let mut menu = None;
    let mut frame = |offset: f32, events, open| {
        let mut geometry = None;
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.add_space(offset);
                let trigger = ui.add(quiet_icon(ui, Icon::Filter));
                if open {
                    menu = Some(Dropdown::new(SettingsPanel::Filters, &trigger, false));
                }
                if let Some(panel) = menu {
                    let id = ui.make_persistent_id("view-settings");
                    menu =
                        settings::show(ui, id, &mut workspace, collection, Some(0), panel, false);
                    geometry = menu
                        .and_then(|p| ctx.read_response(p.popup_id(id)))
                        .map(|popup| (trigger.rect, popup.rect));
                }
            },
        )
        .drop_without_applying_deltas();
        geometry
    };
    frame(12.0, vec![], true);
    for offset in [12.0, 81.0] {
        let (trigger, popup) = frame(offset, vec![], false).unwrap();
        // A control at the edge retains the popup's screen margin.
        assert_eq!(popup.left(), trigger.left().max(8.0));
        assert_eq!(popup.top(), trigger.bottom() + 5.0);
    }
    let outside = egui::pos2(600.0, 30.0);
    frame(
        81.0,
        vec![Event::PointerMoved(outside), button(outside, true)],
        false,
    );
    assert!(frame(81.0, vec![button(outside, false)], false).is_none());
}

#[test]
fn selecting_a_tab_preserves_the_entire_strip() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut db = Collection::new("Projects");
    db.add_view("Calendar", Layout::Calendar);
    db.add_view("Weekly overview", Layout::List);
    for compact in [false, true] {
        let positions = |selected| {
            let mut rects = Vec::new();
            ctx.run_ui(RawInput::default(), |ui| {
                rects.clear();
                ui.horizontal(|ui| {
                    for view in &db.views {
                        let metrics = ViewTab::measure(ui, view, compact, 224.0);
                        rects.push(view_tab(ui, view, view.id == selected, &metrics).rect);
                    }
                    rects.push(ui.add(quiet_icon(ui, Icon::Plus)).rect);
                });
            })
            .drop_without_applying_deltas();
            rects
        };
        let initial = positions(db.views[0].id);
        for view in &db.views[1..] {
            assert_eq!(initial, positions(view.id));
        }
    }
}

#[test]
fn choice_palette_adapts_tag_and_chart_colors_to_light_paper() {
    for style in theme::Theme::ALL {
        for palette in [style.palette(), style.ai_palette()] {
            theme::with_palette(palette, || {
                for color in [
                    ChoiceColor::Neutral,
                    ChoiceColor::Red,
                    ChoiceColor::Orange,
                    ChoiceColor::Lime,
                    ChoiceColor::Green,
                    ChoiceColor::Blue,
                    ChoiceColor::Purple,
                    ChoiceColor::Pink,
                ] {
                    let (dot, tint) = choice_palette(color);
                    assert_eq!(dot.intensity() < tint.intensity(), style.light());
                    assert_eq!(palette.ink.intensity() < tint.intensity(), style.light());
                }
            });
        }
    }
}

#[test]
fn select_palette_uses_option_identity_and_explicit_colors() {
    let mut choice = Choice::new("Done");
    assert_eq!(
        choice_colors(Some(&choice)),
        choice_palette(ChoiceColor::Green)
    );
    choice.color = Some(ChoiceColor::Purple);
    choice.name = "Approved".into();
    assert_eq!(
        choice_colors(Some(&choice)),
        choice_palette(ChoiceColor::Purple)
    );
    assert_eq!(
        choice_colors(Some(&Choice::new("Approved"))),
        choice_colors(None)
    );
    choice.name = "Done".into();
    choice.color = Some(ChoiceColor::Neutral);
    assert_eq!(choice_colors(Some(&choice)), choice_colors(None));
}

#[test]
fn button_and_menu_contents_stay_put_on_hover_and_press() {
    for in_menu in [false, true] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |events| {
            let mut response = None;
            // Check the painted contents as well as the outer hit area. The
            // original shift was visible inside an otherwise stationary button.
            let marker = Cell::new(Rect::NOTHING);
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let dot = Atom::paint(vec2(11.0, 11.0), |_, args| marker.set(args.rect));
                    let content = (dot, "In progress");
                    response = Some(if in_menu {
                        menu::style(ui.style_mut());
                        menu::option(ui, true, content, "In progress")
                    } else {
                        // A fixed border like the one on the sidebar search button.
                        ui.add(
                            Button::new(content)
                                .fill(theme::palette().paper)
                                .stroke(Stroke::new(1.0, theme::palette().line))
                                .min_size(vec2(180.0, 30.0)),
                        )
                    });
                },
            )
            .drop_without_applying_deltas();
            (response.unwrap(), marker.get())
        };
        let (idle, marker) = frame(vec![]);
        assert!(marker.is_positive());
        let center = idle.rect.center();
        let (hover, hovered_marker) = frame(vec![Event::PointerMoved(center)]);
        assert!(hover.hovered());
        assert_eq!((hover.rect, hovered_marker), (idle.rect, marker));
        let (press, pressed_marker) = frame(vec![button(center, true)]);
        assert!(press.is_pointer_button_down_on());
        assert_eq!((press.rect, pressed_marker), (idle.rect, marker));
    }
}

#[test]
fn whole_card_distinguishes_clicks_from_drags_and_preserves_grab_point() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let collection = new_id();
    let page = Page::new("Art supplies");
    let frame = |events| {
        let mut response = None;
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(194.0);
                response = Some(board_card(ui, collection, &page, false, true, |ui| {
                    ui.add(Label::new("Invoice €0").selectable(false));
                }));
            },
        )
        .drop_without_applying_deltas();
        response.unwrap()
    };
    let card = frame(vec![]).rect;
    for start in [
        card.min + vec2(22.0, 18.0),
        card.left_bottom() + vec2(22.0, -18.0),
        card.max - vec2(7.0, 7.0),
    ] {
        frame(vec![Event::PointerMoved(start), button(start, true)]);
        assert!(frame(vec![button(start, false)]).clicked());
        frame(vec![button(start, true)]);
        let end = start + vec2(220.0, 0.0);
        let drag = frame(vec![Event::PointerMoved(end)]);
        assert!(drag.dragged());
        assert_eq!(drag.rect, card);
        let payload = egui::DragAndDrop::payload::<DraggedCard>(&ctx).unwrap();
        assert_eq!((payload.collection, payload.page), (collection, page.id));
        assert_eq!(payload.grab_offset, start - card.min);
        assert!(!frame(vec![button(end, false)]).clicked());
    }
}

#[test]
fn inline_number_editor_keeps_first_character_and_escape_restores_original() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut db = Collection::new("Projects");
    let number = db.add_property("Estimate", PropertyKind::Number);
    let field = db.property(number).unwrap();
    let mut value = None;
    let mut frame = |events| {
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.horizontal(|ui| {
                    if let Some(updated) =
                        number_cell(ui, field, value.as_ref(), 160.0, &CellLayout::Row)
                    {
                        value = updated;
                    }
                });
            },
        )
        .drop_without_applying_deltas();
        value.clone()
    };
    let point = egui::pos2(82.0, 15.0);
    frame(vec![]);
    frame(vec![Event::PointerMoved(point), button(point, true)]);
    frame(vec![button(point, false)]);
    assert_eq!(
        frame(vec![Event::Text("9".into())]),
        Some(Value::Number(9.0))
    );
    assert_eq!(
        frame(vec![Event::Text("7".into())]),
        Some(Value::Number(97.0))
    );
    assert_eq!(
        frame(vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]),
        None
    );
}

#[test]
fn four_short_panes_keep_views_and_widget_bounds_independent() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    let collection = db.id;
    db.add_property("Due", PropertyKind::Date);
    db.add_view("List", Layout::List);
    db.add_view("Calendar", Layout::Calendar);
    for index in 0..6 {
        db.add_record(&mut workspace.pages, format!("Record {index}"));
    }
    let selected = [
        db.views[0].id,
        db.views[1].id,
        db.views[2].id,
        db.views[3].id,
    ];
    workspace.collections.insert(collection, db);
    let mut panes = selected.map(|id| {
        let mut pane = DatabaseUi::default();
        pane.select_view(collection, id);
        pane
    });
    for _ in 0..2 {
        ctx.run_ui(RawInput::default(), |ui| {
            for (index, pane) in panes.iter_mut().enumerate() {
                let origin = egui::pos2((index % 2) as f32 * 246.0, (index / 2) as f32 * 156.0);
                let bounds = Rect::from_min_size(origin, vec2(240.0, 150.0));
                let mut child =
                    ui.new_child(egui::UiBuilder::new().id_salt(index).max_rect(bounds));
                child.shrink_clip_rect(bounds);
                pane.show(&mut child, &mut workspace, collection, None, None);
                assert_eq!(pane.selected_view(collection), Some(selected[index]));
                assert!(
                    bounds.expand(1.0).contains_rect(child.min_rect()),
                    "{index}: {:?}",
                    child.min_rect()
                );
            }
        })
        .drop_without_applying_deltas();
    }
}

#[test]
fn modified_clicks_open_records_in_new_tabs_only() {
    let ctx = egui::Context::default();
    let id = new_id();
    let frame = |mut events: Vec<Event>, modifiers| {
        events.insert(0, Event::ModifiersChanged(modifiers));
        let mut selected = RecordSelection::default();
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                selected.activate(&ui.add_sized(vec2(120.0, 32.0), Button::new("Project")), id);
            },
        )
        .drop_without_applying_deltas();
        (selected.open, selected.page_open)
    };
    let pos = egui::pos2(50.0, 15.0);
    for (button, modifiers) in [
        (PointerButton::Primary, egui::Modifiers::COMMAND),
        (PointerButton::Middle, egui::Modifiers::NONE),
        (PointerButton::Primary, egui::Modifiers::SHIFT),
        (PointerButton::Primary, egui::Modifiers::NONE),
    ] {
        let event = |pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        };
        frame(vec![], modifiers);
        frame(vec![Event::PointerMoved(pos), event(true)], modifiers);
        let clicked = frame(vec![event(false)], modifiers);
        if button == PointerButton::Primary && !modifiers.command {
            assert_eq!(clicked, (Some(id), None));
        } else {
            assert_eq!(clicked, (None, Some((id, menu::PageOpen::NewTab))));
        }
    }
}

#[test]
fn open_beside_routes_table_titles_and_backlinks_without_opening_an_inspector() {
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    let collection = db.id;
    let related = db.add_relation("Related", collection);
    let page = db.add_record(&mut workspace.pages, "Current");
    let target = db.add_record(&mut workspace.pages, "Destination");
    db.records
        .get_mut(&target)
        .unwrap()
        .insert(related, Value::Relation(vec![page]));
    workspace.collections.insert(collection, db);

    for table in [true, false] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut pane = DatabaseUi::default();
        let mut frame = |events| {
            let output = ctx.run_ui(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(820., 560.))),
                    ..Default::default()
                },
                |ui| {
                    let inspector = if table {
                        pane.show(ui, &mut workspace, collection, None, None)
                    } else {
                        pane.record_properties(ui, &mut workspace, page)
                    };
                    assert!(inspector.is_none());
                },
            );
            let mut labels = BTreeMap::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    labels.insert(
                        text.galley.job.text.clone(),
                        text.pos + text.galley.size() * 0.5,
                    );
                }
            }
            output.drop_without_applying_deltas();
            let action = pane.take_page_open();
            assert_eq!(pane.take_page_open(), None);
            (labels, action)
        };
        frame(vec![]);
        let pos = frame(vec![]).0["Destination"];
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Secondary,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        let menu = frame(vec![]).0;
        assert!(menu.contains_key("Open in new tab"));
        // The inspector has its own inline “Add sub-item” control, so the
        // label can occur in the frame even outside the table popup.
        if table {
            assert!(menu.contains_key("Add sub-item"));
        } else {
            assert!(menu.contains_key("Backlinks"));
        }
        let pos = menu["Open beside"];
        frame(vec![Event::PointerMoved(pos), button(pos, true)]);
        assert_eq!(
            frame(vec![button(pos, false)]).1,
            Some((target, menu::PageOpen::Beside))
        );
    }
}

#[test]
fn overflow_keeps_the_selected_view_whole_and_the_visible_tabs_stationary() {
    let widths = [87.0, 88.0, 108.0, 96.0, 106.0, 83.0, 73.0];
    for available in [110.0, 180.0, 300.0, 395.0, 480.0, 700.0] {
        for active in 0..widths.len() {
            let range = visible_tabs(&widths, available, active, 0);
            assert!(range.contains(&active));
            assert!(widths[range.clone()].iter().sum::<f32>() <= available);
            for other in range.clone() {
                assert_eq!(visible_tabs(&widths, available, other, range.start), range);
            }
        }
    }
}

#[test]
fn editing_a_blank_formula_on_a_record_page_recalculates_every_record() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut database = DatabaseUi::default();
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    let collection = db.id;
    db.properties[0].hidden_in_record = true;
    let budget = db.add_property("Budget", PropertyKind::Number);
    let left = db.add_property("Left", PropertyKind::Formula);
    let [first, second] = [("Desk lamp", 12.0), ("Shelves", 30.0)].map(|(title, amount)| {
        let page = db.add_record(&mut workspace.pages, title);
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(budget, Value::Number(amount));
        page
    });
    workspace.collections.insert(collection, db);

    let mut frame = |events| {
        let output = ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(480.0);
                assert!(
                    database
                        .record_properties(ui, &mut workspace, first)
                        .is_none()
                );
            },
        );
        let mut labels = BTreeMap::new();
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                labels.insert(
                    text.galley.job.text.clone(),
                    text.pos + text.galley.size() * 0.5,
                );
            }
        }
        output.drop_without_applying_deltas();
        labels
    };
    let blank = frame(vec![])["—"];
    let mut click = |pos, events| {
        frame(vec![Event::PointerMoved(pos), button(pos, true)]);
        frame(vec![button(pos, false)]);
        frame(events)
    };
    let editor = click(blank, vec![]);
    assert!(editor.contains_key("Changes apply to all records."));
    let draft = click(
        editor["[Quantity] * [Unit price]"],
        vec![Event::Text("[Budget] - 5".into())],
    );
    click(draft["Apply"], vec![]);

    let db = &workspace.collections[&collection];
    assert!(db.property(left).unwrap().formula.is_some());
    let computed =
        ComputedValues::for_collection(&workspace, collection, &workspace.hidden_pages());
    for (page, expected) in [(first, 7.0), (second, 25.0)] {
        assert!(!db.records[&page].contains_key(&left));
        assert_eq!(
            computed.value(&db.records[&page], page, left),
            Some(&Value::Number(expected))
        );
    }
}

#[test]
fn record_layout_adapts_to_the_pane_and_can_reveal_empty_fields() {
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Reading");
    let status = db.properties[0].id;
    let choice = db.properties[0].options[0].id;
    let author = db.add_property("Author", PropertyKind::Text);
    let notes = db.add_property("Notes", PropertyKind::Text);
    let parent = db.add_record(
        &mut workspace.pages,
        "An anthology with a very long name that has to truncate when shown as a parent",
    );
    let id = db.add_record(&mut workspace.pages, "Story");
    db.set_parent_record(id, Some(parent));
    let values = db.records.get_mut(&id).unwrap();
    values.insert(status, Value::Select(choice));
    values.insert(author, Value::Text("Ursula".into()));
    db.tracking.layout.order = vec![author, status, notes];
    db.tracking.layout.two_columns = true;
    db.tracking.layout.hide_empty = true;
    workspace.collections.insert(db.id, db);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut pane = DatabaseUi::default();
    let mut frame = |width: f32, events| {
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 700.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(width);
                pane.record_properties(ui, &mut workspace, id);
                assert!(
                    ui.min_rect().width() <= width + 1.,
                    "{width} -> {:?}",
                    ui.min_rect()
                );
            },
        );
        let labels: BTreeMap<_, _> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.job.text.clone(), t.pos + t.galley.size() * 0.5))
                }
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        labels
    };
    let wide = frame(650., vec![]);
    assert_eq!(wide["Author"].y, wide["Status"].y);
    assert!(wide["Author"].x < wide["Status"].x);
    let narrow = frame(255., vec![]);
    assert!(narrow["Author"].y < narrow["Status"].y);
    assert!(!narrow.contains_key("Notes"));
    let point = narrow["Show empty properties (1)"];
    frame(255., vec![Event::PointerMoved(point), button(point, true)]);
    frame(255., vec![button(point, false)]);
    assert!(frame(255., vec![]).contains_key("Notes"));
}

#[test]
fn list_and_gallery_limit_calculations_to_their_scroll_window() {
    use crate::database::formula::Formula;
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Large views");
    let collection = db.id;
    let property = db.add_property("Due", PropertyKind::Formula);
    db.properties.last_mut().unwrap().formula =
        Some(Formula::parse("2 + 3", |_| unreachable!()).unwrap());
    let ids: Vec<_> = (0..500)
        .map(|i| db.add_record(&mut workspace.pages, i.to_string()))
        .collect();
    let mut view = db.views[0].clone();
    workspace.collections.insert(collection, db);
    let hidden = workspace.hidden_pages();
    for layout in [Layout::List, Layout::Gallery] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        view.layout = layout;
        let mut computed = ComputedValues::for_view_query(
            &workspace,
            &workspace.collections[&collection],
            &hidden,
            &view,
            false,
        );
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(660., 320.))),
                ..Default::default()
            },
            |ui| {
                let rows = WindowedRows {
                    workspace: &mut workspace,
                    collection,
                    ids: &ids,
                    hidden: &hidden,
                    computed: &mut computed,
                };
                let mut record = RecordSelection::default();
                if layout == Layout::List {
                    views::list(ui, &view, rows, 250., &mut record, &mut Geometry::default());
                } else {
                    extra_views::gallery(ui, &view, rows, 250., &mut record);
                }
            },
        )
        .drop_without_applying_deltas();
        let db = &workspace.collections[&collection];
        let loaded = ids
            .iter()
            .filter(|&&id| computed.value(&db.records[&id], id, property).is_some())
            .count();
        assert!((1..=16).contains(&loaded), "{layout:?} loaded {loaded}");
    }
}
