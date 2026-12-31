//! Offline Twemoji artwork. See tools/pack-twemoji.py for the archive layout.

use eframe::egui;
use resvg::{tiny_skia, usvg};
use std::{io::Read, sync::Arc};

const INDEX: &str = include_str!("../assets/twemoji/pages.tsv");
const PARTS: [&[u8]; 2] = [
    include_bytes!("../assets/twemoji/a.bin"),
    include_bytes!("../assets/twemoji/b.bin"),
];
const PAGE_BYTES: usize = 128 * 1024;

fn page(row: &str) -> Option<Vec<u8>> {
    let mut fields = row.split('\t').skip(1);
    let part: usize = fields.next()?.parse().ok()?;
    let start: usize = fields.next()?.parse().ok()?;
    let size: usize = fields.next()?.parse().ok()?;
    let packed = PARTS.get(part)?.get(start..start.checked_add(size)?)?;
    let mut data = Vec::with_capacity(PAGE_BYTES);
    brotli_decompressor::Decompressor::new(packed, 4096)
        .take(PAGE_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() <= PAGE_BYTES).then_some(data)
}

fn entries(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    // A page is a series of UTF-8 key, NUL, SVG source, NUL records.
    let mut fields = data.split(|byte| *byte == 0);
    std::iter::from_fn(move || Some((fields.next()?, fields.next()?)))
}

// Render one bundled sequence. Page data is shared between nearby picker
// results, then evicted when the texture cache can serve those icons.
type Pages = egui::cache::FramePublisher<&'static str, Arc<[u8]>>;

pub(super) fn image(ui: &egui::Ui, sequence: &str, side: u32) -> Option<egui::ColorImage> {
    // Only catalog keys reach this point. Keep joiners, modifiers and tag
    // characters intact while matching the packer's presentation selectors.
    let key = sequence.replace('\u{fe0f}', "");
    let row = INDEX.lines().find(|row| {
        row.split_once('\t')
            .is_some_and(|(last, _)| key.as_str() <= last)
    })?;
    let cached = ui.memory_mut(|m| m.caches.cache::<Pages>().get(&row).cloned());
    let data = match cached {
        Some(data) => data,
        None => {
            let data: Arc<[u8]> = page(row)?.into();
            ui.memory_mut(|m| m.caches.cache::<Pages>().set(row, data.clone()));
            data
        }
    };
    let (_, svg) = entries(&data).find(|(id, _)| *id == key.as_bytes())?;
    render(svg, side)
}

fn render(svg: &[u8], side: u32) -> Option<egui::ColorImage> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(svg, &options).ok()?;
    let size = tree.size();
    let scale = side as f32 / size.width().max(size.height());
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(
        (side as f32 - size.width() * scale) * 0.5,
        (side as f32 - size.height() * scale) * 0.5,
    );
    let mut pixmap = tiny_skia::Pixmap::new(side, side)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied(
        [side as usize; 2],
        pixmap.data(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn packed_svg_pages_cover_every_picker_sequence_in_order() {
        let mut keys = HashSet::new();
        let mut previous = String::new();
        for row in INDEX.lines() {
            let data = page(row).unwrap();
            for (id, svg) in entries(&data) {
                let id = std::str::from_utf8(id).unwrap();
                assert!(id > previous.as_str());
                assert!(!svg.is_empty());
                keys.insert(id.to_owned());
                previous = id.to_owned();
            }
            assert_eq!(previous, row.split_once('\t').unwrap().0);
        }
        assert_eq!(keys.len(), 4009);
        for icon in crate::icon_catalog::emoji() {
            assert!(
                keys.contains(&icon.key.replace('\u{fe0f}', "")),
                "{}",
                icon.key
            );
        }
    }

    #[test]
    fn emoji_render_in_color_at_requested_size_and_match_whole_sequences() {
        egui::Context::default()
            .run_ui(Default::default(), |ui| {
                for key in ["👩🏽‍💻", "❤️", "🇷🇸", "🍉", "👁️‍🗨️"] {
                    for side in [19, 76] {
                        let pixels = image(ui, key, side).unwrap();
                        assert_eq!(pixels.size, [side as usize; 2]);
                        assert!(
                            pixels.pixels.iter().any(|c| c.a() > 128 && c.r() != c.b()),
                            "{key}"
                        );
                    }
                }
                assert_eq!(image(ui, "❤️", 20), image(ui, "❤", 20));
                assert!(image(ui, "🎉🎉", 20).is_none());
            })
            .drop_without_applying_deltas();
    }
}
