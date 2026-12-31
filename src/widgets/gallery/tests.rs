use super::*;
use crate::widgets::test_ui::{click, frame, key};
use crate::{
    editor::Editor,
    model::{Attachment, Block, BlockKind, Page},
    widgets::Widget,
};
use egui::{Event as Input, Modifiers, Pos2};
use std::sync::Arc;

#[test]
fn small_icons_stay_whole_and_large_grid_photos_fill_the_tile() {
    let tile = Rect::from_min_size(Pos2::ZERO, vec2(200., 150.));
    let (icon, uv) = placement(vec2(72., 72.), tile, true);
    assert_eq!(icon.size(), vec2(72., 72.));
    assert_eq!(icon.center(), tile.center());
    assert_eq!(uv.size(), Vec2::splat(1.));
    let (photo, uv) = placement(vec2(1600., 800.), tile, true);
    assert_eq!(photo, tile);
    assert_eq!(uv.height(), 1.);
    assert!(uv.width() < 1.);
    let (full, uv) = placement(vec2(1600., 800.), tile, false);
    assert_eq!(full.size(), vec2(200., 100.));
    assert_eq!(uv.size(), Vec2::splat(1.));
}

fn item(name: &str) -> Item {
    Item::new(Arc::new(Attachment {
        name: name.to_owned(),
        bytes: theme::WINDOW_ICON.into(),
    }))
}

#[test]
fn caption_selects_text_then_document() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut page = Page::new("Holiday");
    let mut gallery = Block::of(BlockKind::Widget(Kind::Gallery));
    gallery.widget = Some(Arc::new(Widget::Gallery(State {
        images: vec![item("Lake")],
        ..Default::default()
    })));
    page.blocks.push(gallery);
    page.blocks.push(Block::of(BlockKind::Paragraph));
    let mut editor = Editor::default();
    let mut render = |events| {
        frame(&ctx, events, |ui| {
            ui.set_width(740.);
            editor.show(ui, &mut page, &[], false, |_, _| {});
        })
    };
    render(vec![]);
    for label in ["Edit gallery", "Caption for Lake"] {
        let center = render(vec![])[label].center();
        for events in click(center) {
            render(events);
        }
    }
    render(vec![Input::Text("Lake 🌅".into())]);
    render(vec![]);
    let field = ctx.memory(|m| m.focused()).unwrap();
    render(key(Key::A, Modifiers::COMMAND));
    let selection = egui::TextEdit::load_state(&ctx, field)
        .unwrap()
        .cursor
        .char_range()
        .unwrap()
        .as_sorted_char_range();
    assert_eq!(selection.start.0..selection.end.0, 0..6);
    render(key(Key::A, Modifiers::COMMAND));
    let selected = editor.selection().unwrap();
    assert_eq!(selected.anchor.block, page.blocks[0].id);
    assert_eq!(selected.focus.block, page.blocks[2].id);
}

#[test]
fn locked_album_can_be_browsed_without_edits() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut gallery = State {
        images: vec![item("Lake"), item("Forest")],
        layout: Layout::Grid,
    };
    let original = gallery.clone();
    let mut render = |events| {
        frame(&ctx, events, |ui| {
            ui.set_width(220.);
            assert!(gallery.show(ui, true).is_none());
        })
    };
    render(vec![]);
    for label in [
        "Gallery layout",
        "Masonry",
        "Gallery layout",
        "Carousel",
        "Next image",
        "Preview Forest",
    ] {
        render(vec![]);
        let controls = render(vec![]);
        assert!(!controls.contains_key("Edit gallery"));
        assert!(!controls.contains_key("Add media"));
        for events in click(controls[label].center()) {
            render(events);
        }
    }
    assert!(render(vec![]).contains_key("Close gallery preview"));
    render(key(Key::ArrowLeft, Modifiers::NONE));
    render(key(Key::Escape, Modifiers::NONE));
    render(vec![]);
    let controls = render(vec![]);
    assert!(controls.contains_key("Preview Lake"));
    assert!(!controls.contains_key("Close gallery preview"));
    assert_eq!(gallery, original);
}

#[test]
fn reorder_and_remove_keep_the_captions_with_their_images() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut gallery = State {
        images: vec![item("Lake"), item("Forest"), item("Mountain")],
        layout: Layout::Masonry,
    };
    gallery.images[1].caption = "Pines".into();
    let original = gallery.clone();
    let mut render = |events| {
        frame(&ctx, events, |ui| {
            ui.set_width(220.);
            gallery.show(ui, false);
        })
    };
    for label in [
        "Edit gallery",
        "Move Forest earlier",
        "Remove Mountain",
        "Finish editing gallery",
    ] {
        render(vec![]);
        let controls = render(vec![]);
        for events in click(controls[label].center()) {
            render(events);
        }
    }
    assert_eq!(
        gallery.images,
        [original.images[1].clone(), original.images[0].clone()]
    );
}

// Seed the real frame cache so these checks don't race the image worker.
struct Album {
    ctx: egui::Context,
    state: State,
    textures: Vec<egui::TextureId>,
    duration: f32,
}

impl Album {
    fn new(layout: Layout) -> Self {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let state = State {
            images: ["Lake", "Forest", "Sky", "Stone", "Rain"]
                .map(item)
                .to_vec(),
            layout,
        };
        let mut textures = vec![];
        ctx.run_ui(Default::default(), |ui| {
            for image in &state.images {
                crate::editor::cache_preview(
                    &ctx,
                    image.image.bytes.clone(),
                    egui::ColorImage::filled([480, 240], egui::Color32::WHITE),
                );
                textures.push(
                    crate::editor::widget_texture(ui, &image.image.bytes)
                        .unwrap()
                        .id(),
                );
            }
        })
        .drop_without_applying_deltas();
        Self {
            ctx,
            state,
            textures,
            duration: 0.18,
        }
    }

    fn render(&mut self, time: f64, events: Vec<Input>) -> egui::FullOutput {
        self.ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 760.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(620.);
                ui.style_mut().animation_time = self.duration;
                self.state.show(ui, false);
            },
        )
    }

    fn click(&mut self, time: f64, label: &str) {
        let frame = self.render(time, vec![]);
        let (_, node) = frame
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing {label}"));
        let r = node.bounds().unwrap();
        let center = pos2(((r.x0 + r.x1) * 0.5) as f32, ((r.y0 + r.y1) * 0.5) as f32);
        frame.drop_without_applying_deltas();
        for events in click(center) {
            self.render(time, events).drop_without_applying_deltas();
        }
    }
}

fn picture(output: &egui::FullOutput, id: egui::TextureId) -> Rect {
    output
        .shapes
        .iter()
        .rev()
        .find(|s| s.shape.texture_id() == id)
        .map(|s| s.shape.visual_bounding_rect())
        .unwrap_or_else(|| panic!("missing {id:?}"))
}

#[test]
fn carousel_keeps_both_neighbors_warm_but_releases_distant_photos() {
    let mut album = Album::new(Layout::Carousel);
    let output = album.render(0., vec![]);
    for i in [0, 1, 4] {
        assert!(
            !output.textures_delta.free.contains(&album.textures[i]),
            "evicted {i}"
        );
    }
    for i in [2, 3] {
        assert!(output.textures_delta.free.contains(&album.textures[i]));
    }
    output.drop_without_applying_deltas();
    album.click(0.1, "Previous image");
    let output = album.render(0.2, vec![]);
    assert!(picture(&output, album.textures[4]).is_positive());
    output.drop_without_applying_deltas();
}

#[test]
fn preview_grows_from_the_clicked_grid_tile() {
    let mut album = Album::new(Layout::Grid);
    let id = album.textures[1];
    let first = album.render(0., vec![]);
    let tile = picture(&first, id);
    first.drop_without_applying_deltas();
    album.click(0.1, "Preview Forest");
    album.render(0.11, vec![]).drop_without_applying_deltas();
    let mid = album.render(0.16, vec![]);
    let partial = picture(&mid, id);
    mid.drop_without_applying_deltas();
    let last = album.render(0.45, vec![]);
    let full = picture(&last, id);
    last.drop_without_applying_deltas();
    assert!(
        tile.width() < partial.width() && partial.width() < full.width(),
        "{tile:?} {partial:?} {full:?}"
    );
    assert!(tile.center().y < partial.center().y && partial.center().y < full.center().y);
}

#[test]
fn removing_an_image_updates_the_document_immediately_and_closes_the_gap() {
    let mut album = Album::new(Layout::Grid);
    album.click(0.1, "Edit gallery");
    let first = album.render(0.2, vec![]);
    let before = picture(&first, album.textures[1]);
    first.drop_without_applying_deltas();
    album.click(0.3, "Remove Lake");
    assert_eq!(album.state.images[0].image.name, "Forest");
    let mid = album.render(0.35, vec![]);
    let during = picture(&mid, album.textures[1]);
    assert!(picture(&mid, album.textures[0]).width() < before.width());
    mid.drop_without_applying_deltas();
    let last = album.render(0.6, vec![]);
    let after = picture(&last, album.textures[1]);
    assert!(
        !last
            .shapes
            .iter()
            .any(|s| s.shape.texture_id() == album.textures[0])
    );
    last.drop_without_applying_deltas();
    assert!(before.top() > during.top() && during.top() > after.top());
}

#[test]
fn dragging_a_thumbnail_moves_the_guide_and_settles_rows_after_drop() {
    let mut album = Album::new(Layout::Grid);
    album.click(0.1, "Edit gallery");
    let frame = album.render(0.2, vec![]);
    let caption_x = |frame: &egui::FullOutput| {
        frame
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Caption for Lake"))
            .unwrap()
            .1
            .bounds()
            .unwrap()
            .x0
    };
    let x = caption_x(&frame);
    let [a, b, c] = [0, 1, 2].map(|i| picture(&frame, album.textures[i]));
    frame.drop_without_applying_deltas();
    let guide = |frame: &egui::FullOutput| {
        frame
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Circle(circle) = &s.shape
                    && circle.radius == 3.
                    && circle.fill == theme::palette().accent
                {
                    Some(circle.center.y)
                } else {
                    None
                }
            })
            .expect("drag insertion point")
    };
    album
        .render(0.3, click(a.center())[0].clone())
        .drop_without_applying_deltas();
    album
        .render(0.32, vec![Input::PointerMoved(b.center())])
        .drop_without_applying_deltas();
    let dragging = album.render(0.44, vec![]);
    let start = guide(&dragging);
    assert!(
        picture(&dragging, album.textures[0])
            .center()
            .distance(b.center())
            < 3.
    );
    dragging.drop_without_applying_deltas();
    let release = c.center() + vec2(180., 0.);
    album
        .render(0.46, vec![Input::PointerMoved(release)])
        .drop_without_applying_deltas();
    let moving = album.render(0.49, vec![]);
    assert!(start < guide(&moving) && guide(&moving) < c.bottom());
    moving.drop_without_applying_deltas();
    assert_eq!(album.state.images[0].image.name, "Lake");
    album
        .render(0.58, click(release)[1].clone())
        .drop_without_applying_deltas();
    assert_eq!(album.state.images[2].image.name, "Lake");
    let settling = album.render(0.62, vec![]);
    let y = picture(&settling, album.textures[1]).center().y;
    let during_x = caption_x(&settling);
    settling.drop_without_applying_deltas();
    assert_eq!(x, during_x);
    assert!(a.center().y < y && y < b.center().y);
}

#[test]
fn zero_motion_opens_directly_and_removes_without_a_ghost() {
    let mut album = Album::new(Layout::Grid);
    album.duration = 0.;
    album.click(0.1, "Preview Forest");
    let preview = album.render(0.11, vec![]);
    let size = picture(&preview, album.textures[1]).size();
    preview.drop_without_applying_deltas();
    let end = album.render(0.5, key(Key::Escape, Modifiers::NONE));
    let final_size = picture(&end, album.textures[1]).size();
    end.drop_without_applying_deltas();
    assert_eq!(size, final_size);
    album.render(0.55, vec![]).drop_without_applying_deltas();
    album.click(0.6, "Edit gallery");
    album.click(0.7, "Remove Lake");
    let next = album.render(0.71, vec![]);
    let gone = !next
        .shapes
        .iter()
        .any(|s| s.shape.texture_id() == album.textures[0]);
    next.drop_without_applying_deltas();
    assert!(gone);
}

#[test]
fn hiding_the_carousel_releases_the_whole_preview_ring() {
    let mut album = Album::new(Layout::Carousel);
    album.render(0., vec![]).drop_without_applying_deltas();
    let mut output = album.ctx.run_ui(Default::default(), |ui| {
        ui.shrink_clip_rect(Rect::NOTHING);
        album.state.show(ui, false);
    });
    let freed = std::mem::take(&mut output.textures_delta.free);
    output.drop_without_applying_deltas();
    assert!(
        [0, 1, 4]
            .into_iter()
            .all(|i| freed.contains(&album.textures[i]))
    );
}
