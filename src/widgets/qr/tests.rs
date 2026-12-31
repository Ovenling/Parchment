use super::render::Render as _;
use super::*;

#[test]
fn preview_controls_reveal_without_moving_the_code_and_stay_open_while_editing() {
    use crate::{
        theme,
        widgets::test_ui::{click, key},
    };
    use eframe::egui::{Event, Key, Modifiers, Pos2, RawInput, Rect, Shape, pos2, vec2};
    for width in [800., 380.] {
        let ctx = eframe::egui::Context::default();
        theme::configure(&ctx);
        let input = |events| RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
            events,
            ..Default::default()
        };
        let mut state = State {
            value: "A local code".into(),
            width: 256.,
            ..Default::default()
        };
        let mut preview = None;
        ctx.run_ui(input(vec![]), |ui| {
            preview = preview::get(ui, &state, None, None);
        })
        .drop_without_applying_deltas();
        let preview = preview.unwrap();
        let texture = preview.result.wait().as_ref().unwrap().texture.id();
        let mut frame = |events| {
            let mut bottom = 0.;
            let output = ctx.run_ui(input(events), |ui| {
                state.show(ui, &mut None, &mut None, false, None);
                bottom = ui.cursor().top();
            });
            let code = output
                .shapes
                .iter()
                .find(|s| s.shape.texture_id() == texture)
                .map(|s| s.shape.visual_bounding_rect());
            let label = |name: &str| {
                output.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.job.text == name => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
            };
            let edit = label("Edit");
            let done = label("Done");
            let card = output.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::Rect(r)
                        if r.fill == theme::palette().inspector && r.rect.width() > 300.)
            });
            assert_eq!(label("QR code").is_some(), card);
            output.drop_without_applying_deltas();
            ((code, bottom), edit, done)
        };
        let (rest, edit, _) = frame(vec![]);
        assert!(edit.is_none());
        let center = rest.0.unwrap().center();
        // The card outside the image still reveals controls without opening it.
        for events in click(pos2(24., center.y)) {
            frame(events);
        }
        assert!(ctx.memory(|m| m.top_modal_layer().is_none()));
        let (hovered, edit, _) = frame(vec![Event::PointerMoved(center)]);
        assert_eq!(hovered, rest);
        let edit = edit.unwrap();
        let outside = pos2(6., 820.);
        if width < 600. {
            for events in click(outside) {
                frame(events);
            }
        }
        let (hidden, control, _) = frame(vec![Event::PointerMoved(outside)]);
        assert_eq!(hidden, rest);
        assert!(control.is_none());
        for events in click(center) {
            frame(events);
        }
        frame(vec![]);
        assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
        frame(key(Key::Escape, Modifiers::NONE));
        frame(vec![]);
        assert!(ctx.memory(|m| m.top_modal_layer().is_none()));
        assert_eq!(frame(vec![Event::PointerMoved(center)]).1, Some(edit));
        frame(vec![Event::PointerMoved(edit)]);
        for events in click(edit) {
            frame(events);
        }
        let ((image, _), _, done) = frame(vec![Event::PointerMoved(outside)]);
        assert!(done.is_some());
        for events in click(image.unwrap().center()) {
            frame(events);
        }
        frame(vec![]);
        assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
        frame(key(Key::Escape, Modifiers::NONE));
        assert!(frame(vec![]).2.is_some());
        assert!(ctx.memory(|m| m.top_modal_layer().is_none()));
        assert_eq!(state.value, "A local code");
    }
}

#[test]
fn locked_qr_opens_the_rendered_image_without_enabling_edits() {
    use crate::{
        theme,
        widgets::test_ui::{click, frame},
    };
    let ctx = eframe::egui::Context::default();
    theme::configure(&ctx);
    ctx.enable_accesskit();
    let mut state = State {
        value: "Read only".into(),
        ..Default::default()
    };
    let original = state.clone();
    let mut cached = None;
    frame(&ctx, vec![], |ui| {
        cached = preview::get(ui, &state, None, None);
    });
    assert!(cached.unwrap().result.wait().is_ok());
    let mut render = |events| {
        frame(&ctx, events, |ui| {
            assert!(state.show(ui, &mut None, &mut None, true, None).is_none());
        })
    };
    let pos = render(vec![])["Preview QR code"].center();
    for events in click(pos) {
        render(events);
    }
    let controls = render(vec![]);
    assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
    assert!(!controls.contains_key("Edit"));
    assert_eq!(state, original);
}

#[test]
fn qr_default_png_has_expected_colors_and_extent() {
    let state = State {
        value: "hello".into(),
        width: 290.,
        ..State::default()
    };
    let png = state.png(None, None).unwrap();
    let img = image::load_from_memory(&png).unwrap().into_rgba8();
    assert_eq!(img.dimensions(), (290, 290));
    for (x, y, c) in [
        (0, 0, WHITE),
        (39, 39, WHITE),
        (40, 40, BLACK),
        (55, 55, WHITE),
        (75, 75, BLACK),
    ] {
        assert_eq!(img.get_pixel(x, y).0, c);
    }
}

#[test]
fn rounded_frame_antialiases_only_its_outer_color() -> anyhow::Result<()> {
    let mut state = State {
        value: "hello".into(),
        width: 290.,
        border_width: 18.,
        border_radius: 32.,
        foreground: [255, 0, 0, 255],
        ..State::default()
    };
    let img = image::load_from_memory(&state.png(None, None)?)?.into_rgba8();
    assert_eq!(img.get_pixel(0, 0)[3], 0);
    assert_eq!(img.get_pixel(145, 0).0, BLACK);
    assert_eq!(img.get_pixel(145, 18).0, WHITE);
    let mut edge = 0;
    for (x, y, pixel) in img.enumerate_pixels() {
        let [r, g, b, alpha] = pixel.0;
        if (1..255).contains(&alpha) {
            assert_eq!([r, g, b], [0; 3], "background fringe at {x},{y}");
            edge += 1;
        }
    }
    assert!(edge > 0, "expected smooth corners");

    state.border_color = [255, 0, 0, 128];
    state.background = [0, 0, 255, 128];
    let img = image::load_from_memory(&state.png(None, None)?)?.into_rgba8();
    assert_eq!(img.get_pixel(0, 0)[3], 0);
    assert_eq!(img.get_pixel(145, 0).0, [170, 0, 85, 192]);
    assert_eq!(img.get_pixel(145, 18).0, state.background);
    Ok(())
}

fn solid(name: &str, rgba: Color) -> Attachment {
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba(rgba));
    let mut data = std::io::Cursor::new(Vec::new());
    image.write_to(&mut data, image::ImageFormat::Png).unwrap();
    Attachment {
        name: name.into(),
        bytes: data.into_inner().into(),
    }
}

#[test]
fn android_qr_preserves_encoded_modules_in_every_shape() -> anyhow::Result<()> {
    let cell = solid("module.png", BLACK);
    for shape in [
        Shape::Square,
        Shape::Rounded,
        Shape::Circle,
        Shape::Diamond,
        Shape::Triangle,
        Shape::Hexagon,
        Shape::Star,
        Shape::Path,
        Shape::Image,
    ] {
        let mut state = State {
            value: "hello".into(),
            width: 580.,
            shape,
            path: "M0 0 H2 V1 H0Z".into(),
            border_width: 20.,
            border_radius: 44.,
            ..State::default()
        };
        limits::apply(&mut state, false);
        let (bytes, matrix) = raster::draw(&state, Some(&cell), None)?;
        let image = image::load_from_memory(&bytes)?.into_rgba8();
        assert_eq!(image.dimensions(), (580, 580));
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        assert_eq!(image.get_pixel(290, 0).0, BLACK);
        assert_eq!(image.get_pixel(290, 79).0, WHITE);
        for y in 0..matrix.side {
            for x in 0..matrix.side {
                let center = |n: usize| (90 + n * 20) as u32;
                let expected = if matrix.dark(x, y) { BLACK } else { WHITE };
                assert_eq!(
                    image.get_pixel(center(x), center(y)).0,
                    expected,
                    "{shape:?} {x} {y}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn image_cells_and_logo_have_independent_colors_and_clearance() -> anyhow::Result<()> {
    let blue = [14, 42, 91, 255];
    let orange = [255, 125, 45, 255];
    let green = [190, 255, 190, 255];
    let state = State {
        value: "hello".into(),
        width: 330.,
        shape: Shape::Image,
        center_size: Some(40.),
        center_background: Some(green),
        center_padding: 6.,
        border_width: 3.,
        border_color: orange,
        ..State::default()
    };
    let cell = solid("cell.png", blue);
    let logo = solid("logo.png", orange);
    let (png, m) = state.render(Some(&cell), Some(&logo))?;
    assert_eq!(m.level, Level::H);
    assert_eq!(m.pixel, 10.);
    let img = image::load_from_memory(&png)?.into_rgba8();
    let (mobile, _) = raster::draw(&state, Some(&cell), Some(&logo))?;
    let mobile = image::load_from_memory(&mobile)?.into_rgba8();
    for (x, y, c) in [
        (1, 165, orange),
        (35, 35, WHITE),
        (45, 45, blue),
        (55, 55, WHITE),
        (140, 165, green),
        (165, 165, orange),
    ] {
        assert_eq!(img.get_pixel(x, y).0, c, "{x} {y}");
        assert_eq!(mobile.get_pixel(x, y).0, c, "Android {x} {y}");
    }
    assert!(state.png(None, Some(&logo)).is_err());
    Ok(())
}

#[test]
fn qr_in_nested_layout_round_trips_with_both_images_and_searchable_text() -> anyhow::Result<()> {
    use crate::{
        model::{Block, BlockKind, Workspace},
        storage::Store,
        widgets::{Kind, Widget, attach},
    };
    use std::sync::Arc;
    let mut workspace = Workspace::default();
    let page = workspace.add_page("Codes", None);
    let mut block = Block::of(BlockKind::Widget(Kind::Qr));
    attach(
        &mut block,
        FileSlot::Image,
        Arc::new(solid("module.png", BLACK)),
    )?;
    attach(
        &mut block,
        FileSlot::SecondImage,
        Arc::new(solid("logo.png", [129, 37, 22, 255])),
    )?;
    let Widget::Qr(s) = Arc::make_mut(block.widget.as_mut().unwrap()) else {
        unreachable!()
    };
    s.value = "Здраво 👋".into();
    s.width = 512.;
    s.center_padding = 2.5;
    s.quiet_zone = 5.5;
    assert_eq!(s.shape, Shape::Image);
    assert!(crate::storage::searchable_text(&block).contains("Здраво 👋"));
    workspace.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![block])];
    workspace.validate()?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("codes.db");
    Store::save_copy(&workspace, Some(page), &path, None)?;
    assert_eq!(Store::open(&path)?.1, workspace);
    Ok(())
}
