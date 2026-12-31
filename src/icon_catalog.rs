//! Searchable page icon metadata. Only visible icons need textures.

use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy)]
pub enum Artwork {
    Lucide(&'static [u8]),
    Twemoji,
}

#[derive(Clone, Copy)]
pub struct CatalogIcon {
    /// Stable Lucide slug or a fully qualified Unicode emoji sequence.
    pub key: &'static str,
    pub name: &'static str,
    pub keywords: &'static str,
    pub artwork: Artwork,
}

pub static INDEX: LazyLock<HashMap<&'static str, &'static CatalogIcon>> = LazyLock::new(|| {
    lucide()
        .iter()
        .chain(emoji())
        .map(|icon| (icon.key, icon))
        .collect()
});

pub fn glyph(name: &'static str) -> (&'static str, &'static [u8]) {
    // A renamed or unavailable glyph must never prevent opening a menu.
    for key in [name, "circle-question-mark"] {
        if let Some(Artwork::Lucide(png)) = INDEX.get(key).map(|icon| icon.artwork) {
            return (key, png);
        }
    }
    unreachable!("missing bundled Lucide fallback")
}

// Inflate only the searchable text. Embedded artwork is decoded on demand.
macro_rules! catalog_index {
    ($name:literal) => {{
        {
            static TEXT: LazyLock<String> = LazyLock::new(|| {
                use std::io::Read;
                let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".tsv.z"));
                let mut text = String::new();
                flate2::read::ZlibDecoder::new(&bytes[..])
                    .read_to_string(&mut text)
                    .expect("bundled icon index");
                text
            });
            TEXT.as_str()
        }
    }};
}

pub fn lucide() -> &'static [CatalogIcon] {
    static ICONS: LazyLock<Vec<CatalogIcon>> = LazyLock::new(|| {
        let images = include_bytes!(concat!(env!("OUT_DIR"), "/lucide.bin"));
        let mut data = &images[..];
        let icons = catalog_index!("lucide")
            .lines()
            .map(|row| {
                let (fields, size) = row.rsplit_once('\t').expect("Lucide row");
                let (png, rest) = data.split_at(size.parse().expect("PNG size"));
                data = rest;
                entry(fields, Artwork::Lucide(png))
            })
            .collect();
        assert!(data.is_empty(), "unindexed icon data");
        icons
    });
    &ICONS
}

pub fn emoji() -> &'static [CatalogIcon] {
    static ICONS: LazyLock<Vec<CatalogIcon>> = LazyLock::new(|| {
        catalog_index!("emoji")
            .lines()
            .map(|row| entry(row, Artwork::Twemoji))
            .collect()
    });
    &ICONS
}

fn entry(fields: &'static str, artwork: Artwork) -> CatalogIcon {
    let mut columns = fields.split('\t');
    CatalogIcon {
        key: columns.next().expect("icon key"),
        name: columns.next().expect("icon name"),
        keywords: columns.next().expect("icon keywords"),
        artwork,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ai_controls_use_bundled_glyphs_and_unknown_names_fall_back() {
        for name in [
            "text-wrap",
            "link-broken",
            "sparkles",
            "square",
            "loader-circle",
            "rotate-ccw-clock",
            "square-pen",
        ] {
            assert_eq!(glyph(name).0, name);
        }
        assert_eq!(glyph("🎉").0, "circle-question-mark");
        assert_eq!(glyph("missing-glyph").0, "circle-question-mark");
    }

    #[test]
    fn embedded_catalogs_have_complete_indexes_and_distinct_keys() {
        assert_eq!(lucide().len(), 2184);
        assert_eq!(emoji().len(), 3953);
        let mut seen = HashSet::new();
        for entry in lucide().iter().chain(emoji()) {
            assert!(!entry.key.is_empty() && seen.insert(entry.key));
            assert!(!entry.name.is_empty());
        }
        for entry in lucide() {
            let Artwork::Lucide(png) = entry.artwork else {
                panic!("expected Lucide PNG")
            };
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert!(png.ends_with(b"IEND\xaeB\x60\x82"));
        }
    }
}
