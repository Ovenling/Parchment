//! Resolve the live source for exports. Rasterize just the requested page
//! on the document worker and emit only the selected pixels.
use super::*;
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

fn resolve<'a>(w: &'a Workspace, block: &'a Block, excerpt: &Excerpt) -> Option<&'a Block> {
    match excerpt.source {
        Some(id) => source(w, id),
        None => Some(block),
    }
}

pub(crate) fn label(w: &Workspace, block: &Block, excerpt: &Excerpt) -> String {
    resolve(w, block, excerpt)
        .and_then(|b| b.attachment.as_deref())
        .map_or_else(
            || "PDF excerpt unavailable".into(),
            |file| format!("{} · Page {}", file.name, excerpt.page),
        )
}

pub(crate) fn png(w: &Workspace, block: &Block, excerpt: &Excerpt) -> Result<Vec<u8>> {
    let original = resolve(w, block, excerpt).ok_or_else(|| anyhow::anyhow!("PDF unavailable"))?;
    let file = original
        .attachment
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Missing PDF"))?;
    let (_, mut image) = render(&file.bytes.load()?, excerpt.page, 1920, || false)?;
    let [width, height] = image.size;
    let page = Rect::from_min_size(egui::Pos2::ZERO, vec2(width as f32, height as f32));
    if let Some(Widget::Pdf(pdf)) = original.widget.as_deref() {
        let tint = Color32::from_rgba_unmultiplied(246, 185, 16, 99);
        for bounds in pdf
            .notes
            .iter()
            .filter(|n| n.page == excerpt.page)
            .filter_map(|n| n.region)
        {
            let r = region(page, bounds);
            for y in r.top() as usize..(r.bottom().ceil() as usize).min(height) {
                for x in r.left() as usize..(r.right().ceil() as usize).min(width) {
                    let pixel = &mut image.pixels[y * width + x];
                    *pixel = pixel.blend(tint);
                }
            }
        }
    }
    let clip = region(page, excerpt.region);
    let left = clip.left() as usize;
    let top = clip.top() as usize;
    let right = (clip.right().ceil() as usize).min(width);
    let bottom = (clip.bottom().ceil() as usize).min(height);
    ensure!(left < right && top < bottom, "Empty PDF excerpt");
    let mut rgba = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for y in top..bottom {
        for pixel in &image.pixels[y * width + left..y * width + right] {
            rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
        }
    }
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes).write_image(
        &rgba,
        (right - left) as u32,
        (bottom - top) as u32,
        ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}
