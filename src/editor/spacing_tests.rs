//! Measure rendered text and control geometry, not just the layout formula.
use super::*;
use crate::{
    database::Collection,
    database_ui::DatabaseUi,
    model::{Attachment, Workspace, new_id},
};

const SPACINGS: [&str; 3] = ["Tight", "Normal", "Relaxed"];

fn appearance(leading: &str, size: u8) -> theme::Appearance {
    serde_json::from_value(serde_json::json!({"leading": leading, "size": size})).unwrap()
}

fn painted(out: &egui::FullOutput, text: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|shape| {
            let egui::Shape::Text(t) = &shape.shape else {
                return None;
            };
            (t.galley.job.text == text).then(|| t.galley.rows[0].rect().translate(t.pos.to_vec2()))
        })
        .unwrap_or_else(|| panic!("Missing painted line for {text:?}"))
}

fn control_y(out: &egui::FullOutput, label: &str) -> f32 {
    let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
    let bounds = nodes
        .iter()
        .find_map(|(_, node)| {
            if (label == "checkbox" && node.role() == egui::accesskit::Role::CheckBox)
                || node.label() == Some(label)
            {
                node.bounds()
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("Missing control {label}"));
    ((bounds.y0 + bounds.y1) * 0.5) as f32
}

#[test]
fn markers_and_reminder_follow_the_first_rendered_line() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.enable_accesskit();
    for kind in [
        BlockKind::Checklist { checked: false },
        BlockKind::Checklist { checked: true },
        BlockKind::Bullet,
        BlockKind::Numbered,
        BlockKind::Heading1,
        BlockKind::Heading2,
        BlockKind::Heading3,
        BlockKind::Toggle { collapsed: false },
        BlockKind::ToggleHeading {
            level: HeadingLevel::One,
            collapsed: false,
        },
        BlockKind::ToggleHeading {
            level: HeadingLevel::Two,
            collapsed: false,
        },
        BlockKind::ToggleHeading {
            level: HeadingLevel::Three,
            collapsed: false,
        },
        BlockKind::Callout {
            tone: CalloutTone::Note,
        },
    ] {
        let mut editor = Editor::default();
        let mut page = Page::new("Line alignment");
        page.blocks[0] = Block::of(kind);
        for inspector in [false, true] {
            for leading in SPACINGS {
                for (size, text) in [(16, "123"), (24, "First\nSecond"), (13, "First\nSecond")] {
                    appearance(leading, size).apply(&ctx);
                    page.blocks[0].text = RichText::from_plain(text);
                    let out = ctx.run_ui(Default::default(), |ui| {
                        // Leave room for the handle that sits outside the body.
                        egui::Frame::new().inner_margin(28).show(ui, |ui| {
                            ui.set_width(if inspector { 360. } else { 720. });
                            editor.show(ui, &mut page, &[], inspector, |_, _| {});
                        });
                    });
                    let center = painted(&out, text).center().y;
                    let check = |marker: &str, y: f32| {
                        // egui rounds each origin independently to device pixels.
                        assert!(
                            (y - center).abs() <= 1.25,
                            "{kind:?}, {leading}, {size}pt, inspector={inspector}: {marker} at {y}, line at {center}"
                        );
                    };
                    check("handle", control_y(&out, "Block actions"));
                    match kind {
                        BlockKind::Bullet => check("bullet", painted(&out, "•").center().y),
                        BlockKind::Numbered => check("number", painted(&out, "1.").center().y),
                        BlockKind::Checklist { .. } => {
                            check("checkbox", control_y(&out, "checkbox"));
                            check("reminder", control_y(&out, "Set reminder"));
                        }
                        BlockKind::Callout { .. } => {
                            check("callout", control_y(&out, "Callout style"))
                        }
                        BlockKind::Toggle { .. } | BlockKind::ToggleHeading { .. } => {
                            check("toggle", control_y(&out, "Collapse toggle (Ctrl+Enter)"))
                        }
                        _ => check("heading", control_y(&out, "Collapse section (Ctrl+Enter)")),
                    }
                    out.drop_without_applying_deltas();
                }
            }
        }
    }
}

#[test]
fn visible_sections_get_extra_space_only_above_the_heading() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let line = |kind, text: &str| {
        let mut b = Block::of(kind);
        b.text = RichText::from_plain(text);
        b
    };
    for kind in [
        BlockKind::Heading1,
        BlockKind::Heading2,
        BlockKind::Heading3,
        BlockKind::ToggleHeading {
            level: HeadingLevel::One,
            collapsed: false,
        },
        BlockKind::ToggleHeading {
            level: HeadingLevel::Two,
            collapsed: false,
        },
        BlockKind::ToggleHeading {
            level: HeadingLevel::Three,
            collapsed: false,
        },
    ] {
        let mut editor = Editor::default();
        let mut page = Page::new("Sections");
        page.blocks = vec![
            Block::of(BlockKind::ChildPage { page: new_id() }),
            line(kind, "First section"),
            line(BlockKind::Paragraph, "One"),
            line(BlockKind::Paragraph, "Two"),
            line(kind, "Second section"),
            line(BlockKind::Paragraph, "Three"),
        ];
        for inspector in [false, true] {
            for leading in SPACINGS {
                appearance(leading, 16).apply(&ctx);
                let mut top = 0.;
                let out = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(360.);
                    top = ui.next_widget_position().y;
                    editor.show(ui, &mut page, &[], inspector, |_, _| {});
                });
                let start = |i: usize| painted(&out, &page.blocks[i].text.plain()).top();
                let gap = |i: usize| {
                    start(i + 1) - start(i) - editor.layouts[&page.blocks[i].id].row_height
                };
                let normal = gap(2);
                assert!((start(1) - top).abs() <= 1.);
                assert!((gap(1) - normal).abs() <= 1.);
                assert!((gap(4) - normal).abs() <= 1.);
                assert!(
                    gap(3) >= normal + 9.,
                    "{kind:?} at {leading}, inspector={inspector}"
                );
                out.drop_without_applying_deltas();
            }
        }
    }
}

#[test]
fn every_block_preserves_its_space_between_paragraphs_when_leading_changes() {
    const BEFORE: &str = "Paragraph above";
    const AFTER: &str = "Paragraph below";
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let mut db = Collection::new("Projects");
    db.add_record(&mut workspace.pages, "Test record");
    let (collection, view) = (db.id, db.views[0].id);
    workspace.collections.insert(collection, db);
    let mut database_ui = DatabaseUi::default();
    let child = new_id();
    let names = [PageLink {
        id: child,
        database: false,
        mind_map: false,
        title: "Child".into(),
        icon: None,
        blocks: Default::default(),
        source: None,
    }];
    // The slash catalog includes every widget. File picker and page actions
    // have no concrete kind until the user has selected their target.
    let kinds = COMMANDS.iter().filter_map(|(_, kind, _)| *kind).chain([
        BlockKind::Image { width: Some(96) },
        BlockKind::File,
        BlockKind::ChildPage { page: child },
        BlockKind::PageLink { page: Some(child) },
        BlockKind::PageEmbed { page: Some(child) },
        BlockKind::DatabaseView { view },
    ]);
    for kind in kinds {
        let mut middle = Block::of(kind);
        if editable(kind) {
            middle.text = RichText::from_plain(if kind == BlockKind::Bookmark {
                "https://example.org/"
            } else {
                "First\nSecond"
            });
        } else if matches!(kind, BlockKind::Image { .. } | BlockKind::File) {
            middle.attachment = Some(Arc::new(Attachment {
                name: "image.png".into(),
                bytes: theme::WINDOW_ICON.into(),
            }));
        }
        let mut page = Page::new("Spacing");
        page.blocks[0].text = RichText::from_plain(BEFORE);
        page.blocks.push(middle);
        let mut after = Block::of(BlockKind::Paragraph);
        after.text = RichText::from_plain(AFTER);
        page.blocks.push(after);
        let mut editor = Editor::default();
        for inspector in [false, true] {
            for leading in SPACINGS {
                let style = appearance(leading, 16);
                style.apply(&ctx);
                let out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(if inspector { 360. } else { 720. }, 1800.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        editor.show(ui, &mut page, &names, inspector, |ui, id| {
                            database_ui.show(ui, &mut workspace, collection, Some(id), None);
                        });
                    },
                );
                let top = painted(&out, BEFORE).bottom();
                let bottom = painted(&out, AFTER).top();
                assert!(
                    // Even a divider (17 pt) keeps the 9 pt gap on each side.
                    bottom - top >= 34.,
                    "{kind:?} collapsed at {leading}, inspector={inspector}"
                );
                if editable(kind) && kind != BlockKind::Bookmark {
                    let row = &editor.layouts[&page.blocks[1].id];
                    assert_eq!(row.key.appearance, style);
                    assert_eq!(row.galley.rows.len(), 2);
                    for section in &row.galley.job.sections {
                        let format = &section.format;
                        let expected =
                            style.line_height(format.font_id.size, kind.heading_level().is_some());
                        assert_eq!(format.line_height, Some(expected), "{kind:?} at {leading}");
                    }
                    let start = painted(&out, "First\nSecond").top();
                    assert!(
                        start >= top - 1. && start + row.galley.size().y <= bottom + 1.,
                        "{kind:?} overlaps adjacent text at {leading}, inspector={inspector}"
                    );
                }
                out.drop_without_applying_deltas();
            }
        }
    }
}
