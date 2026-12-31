use super::*;
use crate::{
    model::new_id,
    widgets::test_ui::{click, frame},
};

#[test]
fn source_follows_moved_viewer_in_a_hidden_tab_but_not_trash() {
    let mut w = Workspace::default();
    let from = w.add_page("Books", None);
    let to = w.add_page("Archive", None);
    let mut viewer = Block::of(BlockKind::Widget(Kind::Pdf));
    let id = viewer.id;
    viewer.attachment = Some(Arc::new(Attachment {
        name: "manual.pdf".into(),
        bytes: (&b"%PDF-test"[..]).into(),
    }));
    w.pages.get_mut(&from).unwrap().blocks.push(viewer.clone());
    assert_eq!(source(&w, id), Some(&viewer));
    w.pages.get_mut(&from).unwrap().blocks.pop();
    w.pages
        .get_mut(&to)
        .unwrap()
        .blocks
        .push(Block::in_layout(vec![viewer.clone()]));
    assert_eq!(source(&w, id), Some(&viewer));
    w.pages.get_mut(&to).unwrap().trashed = true;
    assert!(source(&w, id).is_none());
}

#[test]
fn an_imported_pdf_can_source_another_crop_but_a_link_cannot_form_a_chain() {
    let mut w = Workspace::default();
    let owner = w.add_page("Reference", None);
    let mut local = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
    local.attachment = Some(Arc::new(Attachment {
        name: "manual.pdf".into(),
        bytes: (&b"%PDF-test"[..]).into(),
    }));
    let mut linked = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
    linked.widget = Some(
        Widget::PdfExcerpt(Excerpt {
            source: Some(local.id),
            ..Default::default()
        })
        .into(),
    );
    w.pages.get_mut(&owner).unwrap().blocks = vec![local.clone(), linked.clone()];
    assert_eq!(source(&w, local.id), Some(&local));
    assert!(source(&w, linked.id).is_none());
}

#[test]
fn drag_crop_uses_page_coordinates_in_both_directions() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let rect = Rect::from_min_size(egui::pos2(30., 50.), vec2(500., 600.));
    let mut bounds = Excerpt::FULL;
    let [down, _] = click(egui::pos2(430., 350.));
    let [_, up] = click(egui::pos2(130., 110.));
    for events in [
        vec![],
        down,
        vec![egui::Event::PointerMoved(egui::pos2(130., 110.))],
        up,
    ] {
        frame(&ctx, events, |ui| crop_sheet(ui, rect, &mut bounds));
    }
    assert_eq!(bounds, [2000, 1000, 8000, 5000]);
}

#[test]
fn crop_preview_opens_the_right_page_and_fits_in_locked_and_narrow_panes() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut state = Excerpt {
        page: 3,
        region: [0, 1000, 10000, 3000],
        source: None,
    };
    let bytes: crate::model::Media = (&b"%PDF-test"[..]).into();
    let mut file = Some(Arc::new(Attachment {
        name: "Hand Bookbinding.pdf".into(),
        bytes: bytes.clone(),
    }));
    let texture = ctx.load_texture(
        "test",
        egui::ColorImage::filled([300, 600], Color32::WHITE),
        Default::default(),
    );
    let ready = Arc::new(Render {
        bytes: bytes.clone(),
        result: OnceLock::from(Ok((4, texture))),
    });
    let id = new_id();
    let mut opened = None;
    let mut draw = |width, locked, events| {
        frame(&ctx, events, |ui| {
            ui.set_width(width);
            for edge in [1920_u32, 3072] {
                ui.memory_mut(|m| {
                    m.caches.cache::<PageCache>().set(
                        Id::unique(("pdf-render", bytes.identity(), 3_usize, edge)),
                        ready.clone(),
                    )
                });
            }
            if let Some(Event::OpenPdf { source, number }) =
                show(ui, &mut state, &Workspace::default(), id, &mut file, locked)
            {
                opened = Some((source, number));
            }
            assert!(
                ui.min_rect().width() <= width + 1.,
                "overflow at {width} {:?}",
                ui.min_rect()
            );
        })
    };
    for width in [148., 180., 220., 320., 430., 780.] {
        draw(width, false, vec![]);
        assert!(!draw(width, true, vec![]).contains_key("Adjust crop"));
    }
    let controls = draw(780., true, vec![]);
    assert!(controls["Open in PDF"].right() > 752.);
    for events in click(controls["Open in PDF"].center()) {
        draw(780., true, events);
    }
    assert_eq!(opened, Some((id, 3)));
}

#[test]
#[cfg(target_os = "linux")]
fn exports_only_the_selected_rectangle_and_does_not_resolve_a_trashed_pdf() -> Result<()> {
    let mut w = Workspace::default();
    let source = w.add_page("Guide", None);
    let dest = w.add_page("Notes", None);
    let surface = cairo::PdfSurface::for_stream(400., 200., Vec::new())?;
    {
        let cr = cairo::Context::new(&surface)?;
        cr.set_source_rgb(1., 0., 0.);
        cr.paint()?;
        cr.set_source_rgb(0., 1., 0.);
        cr.rectangle(200., 0., 200., 200.);
        cr.fill()?;
        cr.show_page()?;
    }
    let data = *surface
        .finish_output_stream()
        .unwrap()
        .downcast::<Vec<u8>>()
        .unwrap();
    let mut pdf = Block::of(BlockKind::Widget(Kind::Pdf));
    pdf.attachment = Some(Arc::new(Attachment {
        name: "Manual.pdf".into(),
        bytes: data.into(),
    }));
    let state = Excerpt {
        source: Some(pdf.id),
        page: 1,
        region: [5010, 0, 10000, 10000],
    };
    w.pages.get_mut(&source).unwrap().blocks.push(pdf);
    let mut clip = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
    clip.widget = Some(Arc::new(Widget::PdfExcerpt(state.clone())));
    let pixels = image::load_from_memory(&png(&w, &clip, &state)?)?.into_rgba8();
    assert!((pixels.width() as i32 - pixels.height() as i32).abs() <= 4);
    assert!(pixels.pixels().all(|p| p[0] < 10 && p[1] > 235));
    w.pages.get_mut(&dest).unwrap().blocks.push(clip);
    let md = crate::markdown_io::export(&w, dest)?;
    assert!(md.contains("Manual.pdf · Page 1") && md.contains("data:image/png;base64,"));
    assert!(crate::pdf_output::render(&w, dest)?.starts_with(b"%PDF-"));
    w.pages.get_mut(&source).unwrap().trashed = true;
    let md = crate::markdown_io::export(&w, dest)?;
    assert!(!md.contains("Manual.pdf") && !md.contains("data:image/"));
    Ok(())
}
