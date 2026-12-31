//! Local data only. Displaying a card never refreshes a bookmark, uploads
//! an attachment, or alters the document's reading position or annotations.
use super::*;
use crate::{
    bookmarks, editor,
    widgets::{Kind, pdf},
};
use egui::{Color32, Rect, Sense, Stroke, StrokeKind};

pub(super) fn show(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    actions: &mut Vec<Action>,
    expanded: bool,
) -> Result<()> {
    match spec.kind.as_str() {
        "gallery" => gallery(ui, w, spec, actions, expanded)?,
        "equation" => {
            let source = if spec.id.is_some() {
                let (_, block) = spec.source(w)?;
                ensure!(
                    block.kind == BlockKind::Widget(Kind::Equation),
                    "This block is no longer an equation."
                );
                block
                    .widget
                    .as_deref()
                    .context("Equation unavailable")?
                    .search_text()
            } else {
                spec.text.clone().context("Equation source missing")?
            };
            markdown::equation(ui, &source);
        }
        "code" => {
            let (_, block) = spec.source(w)?;
            let BlockKind::Code { language } = block.kind else {
                bail!("This block is no longer code.")
            };
            let source = block.text.plain();
            ScrollArea::vertical()
                .max_height(if expanded { 540. } else { 240. })
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    markdown::code(ui, language.label(), language, &source)
                });
        }
        "bookmark" => {
            let (_, block) = spec.source(w)?;
            ensure!(
                block.kind == BlockKind::Bookmark,
                "This block is no longer a bookmark."
            );
            if bookmarks::card(ui, block, bookmarks::Mode::Locked) == Some(bookmarks::Action::Open)
                && let Some(url) = bookmarks::bookmark_url(&block.text.plain())
            {
                actions.push(Action::External(url.to_string()));
            }
        }
        "pdf" => pdf_page(ui, spec.source(w)?.1, spec, actions, expanded)?,
        _ => bail!("Unsupported media card"),
    }
    Ok(())
}

fn highlight(page: Rect, area: [f32; 4]) -> Rect {
    let [left, top, right, bottom] = area;
    Rect::from_min_max(
        page.min + vec2(left, top) * page.size(),
        page.min + vec2(right, bottom) * page.size(),
    )
}

fn pdf_page(
    ui: &mut Ui,
    block: &Block,
    spec: &Spec,
    actions: &mut Vec<Action>,
    expanded: bool,
) -> Result<()> {
    let file = block
        .attachment
        .as_deref()
        .context("This PDF is no longer attached.")?;
    let page = spec.page.unwrap_or(1);
    let available = ui.available_width();
    let max_height = if expanded { 720. } else { 330. };
    let estimate = (available * 1.4).min(max_height);
    if !ui.is_rect_visible(Rect::from_min_size(
        ui.next_widget_position(),
        vec2(available, estimate + 28.),
    )) {
        ui.allocate_space(vec2(available, estimate + 28.));
        return Ok(());
    }
    let Some((count, texture)) = pdf::preview_page(ui, file, page)? else {
        ui.allocate_ui_with_layout(
            vec2(available, estimate),
            Layout::top_down(Align::Center),
            |ui| {
                ui.add_space((estimate / 2. - 24.).max(0.));
                ui.spinner();
                ui.weak(format!("Rendering page {page}…"));
            },
        );
        return Ok(());
    };
    let size = texture.size_vec2();
    let scale = (available / size.x).min(max_height / size.y);
    let (area, response) = ui.allocate_exact_size(vec2(available, size.y * scale), Sense::click());
    let rect = Rect::from_center_size(area.center(), size * scale);
    egui::Image::new(&texture)
        .corner_radius(3)
        .paint_at(ui, rect);
    if let Some(region) = spec.region {
        ui.painter().rect(
            highlight(rect, region),
            2,
            Color32::from_rgba_unmultiplied(255, 191, 18, 68),
            Stroke::new(1., Color32::from_rgb(230, 157, 0)),
            StrokeKind::Inside,
        );
    }
    let label = format!("Page {page} of {count} · {}", file.name);
    if response
        .accessible_name(&label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Open this page in the PDF viewer")
        .clicked()
    {
        actions.push(Action::Pdf(block.id, page));
    }
    ui.add(Label::new(RichText::new(label).size(12.).color(theme::palette().muted)).truncate());
    Ok(())
}

struct Photo {
    page: Id,
    block: Option<Id>,
    caption: String,
    bytes: crate::model::Media,
}

fn photos(w: &Workspace, spec: &Spec, limit: usize) -> Result<Vec<Photo>> {
    let needle = spec
        .query
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let mut found = Vec::new();
    let hidden = w.hidden_pages();
    let mut collect = |p: &Page| {
        let page_match = needle.is_empty() || p.display_title().to_lowercase().contains(&needle);
        let mut add =
            |block: Option<Id>, name: &str, caption: &str, bytes: &crate::model::Media| {
                if found.len() >= limit
                    || !(page_match
                        || name.to_lowercase().contains(&needle)
                        || caption.to_lowercase().contains(&needle))
                {
                    return;
                }
                if !matches!(
                    bytes
                        .header()
                        .ok()
                        .and_then(|data| image::guess_format(data).ok()),
                    Some(
                        image::ImageFormat::Jpeg
                            | image::ImageFormat::Png
                            | image::ImageFormat::WebP
                            | image::ImageFormat::Gif
                    )
                ) {
                    return;
                }
                let title = if caption.trim().is_empty() {
                    name
                } else {
                    caption
                };
                found.push(Photo {
                    page: p.id,
                    block,
                    bytes: bytes.clone(),
                    caption: format!("{} · {}", p.display_title(), short(title, 120)),
                });
            };
        if let Some(cover) = &p.cover {
            add(None, "Cover", "", cover);
        }
        p.visit_blocks(&mut |b| {
            for file in b.attachment.iter().chain(b.secondary.iter()) {
                add(Some(b.id), &file.name, &b.text.plain(), &file.bytes);
            }
            if let Some(crate::widgets::Widget::Gallery(gallery)) = b.widget.as_deref() {
                for item in &gallery.images {
                    add(
                        Some(b.id),
                        &item.image.name,
                        &item.caption,
                        &item.image.bytes,
                    );
                }
            }
        });
        for db in w.collections.values() {
            if let Some(row) = db.records.get(&p.id) {
                for prop in db.properties.iter().filter(|prop| !prop.archived) {
                    if let Some(crate::database::Value::Files(files)) = row.get(&prop.id) {
                        for file in files {
                            add(None, &file.name, "", &file.bytes);
                        }
                    }
                }
            }
        }
        found.len() >= limit
    };
    if spec.id.is_some() {
        collect(spec.page_ref(w)?);
    } else {
        for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
            if collect(p) {
                break;
            }
        }
    }
    Ok(found)
}

fn gallery(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    actions: &mut Vec<Action>,
    expanded: bool,
) -> Result<()> {
    let images = photos(w, spec, spec.count(ui))?;
    if images.is_empty() {
        ui.weak("No matching images");
        return Ok(());
    }
    let gap = 5.;
    let available = ui.available_width();
    let ideal = if expanded { 180. } else { 96. };
    let columns = ((available / ideal).floor() as usize).clamp(1, images.len().min(5));
    let side = (available - gap * (columns - 1) as f32) / columns as f32;
    let height = (side * 0.85).clamp(65., if expanded { 350. } else { 186. });
    for row in images.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for image in row {
                let texture = editor::widget_texture(ui, &image.bytes);
                let (rect, response) = ui.allocate_exact_size(vec2(side, height), Sense::click());
                if let Some(texture) = texture {
                    let size = texture.size_vec2();
                    let scale = (rect.width() / size.x).max(rect.height() / size.y);
                    let uv =
                        Rect::from_center_size(egui::pos2(0.5, 0.5), rect.size() / (scale * size));
                    egui::Image::new(&texture)
                        .uv(uv)
                        .corner_radius(6)
                        .paint_at(ui, rect);
                } else {
                    ui.painter().rect_filled(rect, 6, theme::palette().control);
                    theme::icon(ui, Icon::Image, 18.)
                        .tint(theme::palette().muted)
                        .paint_at(ui, Rect::from_center_size(rect.center(), vec2(18., 18.)));
                }
                if response.hovered() {
                    ui.painter().rect_stroke(
                        rect,
                        6,
                        Stroke::new(1.5, theme::palette().accent),
                        StrokeKind::Inside,
                    );
                }
                if response
                    .accessible_name(&image.caption)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(&image.caption)
                    .clicked()
                {
                    actions.push(image.block.map_or(Action::Open(image.page), Action::Block));
                }
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Attachment;

    #[test]
    fn gallery_respects_scope_filter_limit_and_trash() -> Result<()> {
        let mut w = Workspace::default();
        let first = w.add_page("Spring", None);
        let second = w.add_page("Winter", None);
        let png: crate::model::Media = (&b"\x89PNG\r\n\x1a\n"[..]).into();
        let mut img = Block::of(BlockKind::Image { width: None });
        img.attachment = Some(Arc::new(Attachment {
            name: "flower.png".into(),
            bytes: png.clone(),
        }));
        let image_id = img.id;
        let page = w.pages.get_mut(&first).unwrap();
        page.cover = Some(png.clone());
        page.blocks.push(Block::in_layout(vec![img]));
        w.pages.get_mut(&second).unwrap().cover = Some(png);
        let mut spec = Spec {
            kind: "gallery".into(),
            ..Default::default()
        };
        assert_eq!(photos(&w, &spec, 10)?.len(), 3);
        assert_eq!(photos(&w, &spec, 1)?.len(), 1);
        spec.query = Some("fLOWEr".into());
        let images = photos(&w, &spec, 10)?;
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].block, Some(image_id));
        spec.id = Some(second);
        assert!(photos(&w, &spec, 10)?.is_empty());
        w.pages.get_mut(&first).unwrap().trashed = true;
        spec.id = None;
        assert!(photos(&w, &spec, 10)?.is_empty());
        spec.id = Some(first);
        assert!(photos(&w, &spec, 10).is_err());
        Ok(())
    }

    #[test]
    fn excerpt_uses_the_page_origin_and_normalized_coordinates() {
        let page = Rect::from_min_size(egui::pos2(50., 70.), vec2(500., 800.));
        assert_eq!(
            highlight(page, [0.2, 0.25, 0.6, 0.75]),
            Rect::from_min_max(egui::pos2(150., 270.), egui::pos2(350., 670.))
        );
    }
}
