//! Pango owns shaping and word wrapping. Paint each shaped line separately
//! so it can cross a sheet boundary without rasterising or splitting a glyph.
use anyhow::Result;
use cairo::Context;
use pango::{
    AttrColor, AttrInt, AttrList, AttrString, Attribute, FontDescription, Layout, LayoutLine,
    SCALE, Weight,
};
use pangocairo::functions;
use std::ops::Range;

use super::{ACCENT, INK, MUTED, TINT, color};
use crate::model::{Link, Marks, RichText, TextColor};

const UNIT: f64 = SCALE as f64;

#[derive(Clone, Copy)]
pub(super) enum Face {
    Title,
    Heading(f64),
    Body,
    Checked,
    Code,
    Caption,
    Column,
    Cell,
}

impl Face {
    fn size(self) -> f64 {
        match self {
            Self::Title => 26.,
            Self::Heading(size) => size,
            Self::Body | Self::Checked => 11.,
            Self::Code | Self::Column | Self::Cell => 9.5,
            Self::Caption => 9.,
        }
    }
    fn ink(self) -> u32 {
        match self {
            Self::Caption | Self::Checked => MUTED,
            _ => INK,
        }
    }

    pub(super) fn layout(self, context: &pango::Context, text: &str, width: f64) -> Layout {
        let layout = Layout::new(context);
        let mut font = FontDescription::new();
        font.set_family(if matches!(self, Self::Code) {
            "Monospace"
        } else {
            "Sans"
        });
        font.set_absolute_size(self.size() * UNIT);
        if matches!(self, Self::Title | Self::Heading(_) | Self::Column) {
            font.set_weight(Weight::Bold);
        }
        layout.set_font_description(Some(&font));
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_width((width * UNIT) as i32);
        layout.set_text(&text.replace('\0', "�"));
        layout
    }
}

// On white paper use deeper ink and pale washes instead of the screen's
// light-on-dark swatches.
fn shades(hue: TextColor) -> (u32, u32) {
    match hue {
        TextColor::Gray => (0x515d6f, 0xe6eaf0),
        TextColor::Brown => (0x804827, 0xf0dfd1),
        TextColor::Red => (0xb12c3c, 0xffdcde),
        TextColor::Orange => (0xa64b0e, 0xffe6cf),
        TextColor::Yellow => (0x855f03, 0xffefab),
        TextColor::Green => (0x08724b, 0xd3f1e5),
        TextColor::Blue => (ACCENT, 0xdceaff),
        TextColor::Purple => (0x6f39ad, 0xebe1fe),
        TextColor::Pink => (0x9b366a, 0xf9ddeb),
    }
}

fn channels(rgb: u32) -> (u16, u16, u16) {
    let [_, r, g, b] = rgb.to_be_bytes();
    (u16::from(r) * 257, u16::from(g) * 257, u16::from(b) * 257)
}

fn style(attrs: &AttrList, range: &Range<i32>, marks: &Marks, checked: bool) {
    let add = |mut attr: Attribute| {
        attr.set_start_index(range.start as u32);
        attr.set_end_index(range.end as u32);
        attrs.insert(attr);
    };
    if marks.bold {
        add(AttrInt::new_weight(Weight::Bold).into());
    }
    if marks.italic {
        add(AttrInt::new_style(pango::Style::Italic).into());
    }
    if marks.strike || checked {
        add(AttrInt::new_strikethrough(true).into());
    }
    if marks.underline || marks.link.is_some() {
        add(AttrInt::new_underline(pango::Underline::Single).into());
    }
    if marks.code {
        add(AttrString::new_family("Monospace").into());
    }
    if let Some(rgb) = marks
        .color
        .map(|c| shades(c).0)
        .or_else(|| (marks.link.is_some() || marks.footnote.is_some()).then_some(ACCENT))
    {
        let (r, g, b) = channels(rgb);
        add(AttrColor::new_foreground(r, g, b).into());
    }
    if let Some(rgb) = marks
        .highlight
        .map(|c| shades(c).1)
        .or_else(|| marks.code.then_some(TINT))
    {
        let (r, g, b) = channels(rgb);
        add(AttrColor::new_background(r, g, b).into());
    }
}

// Cairo tag attributes are a quoted language. Never interpolate an untrusted
// scheme, quote, control character or escape sequence into an annotation.
fn uri(target: &str) -> Option<String> {
    if target.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(target).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return None;
    }
    Some(url.as_str().replace('\'', "%27").replace('\\', "%5C"))
}

pub(super) struct Text {
    pub layout: Layout,
    face: Face,
    links: Vec<(Range<i32>, String)>,
}

impl Text {
    pub fn rich(ctx: &pango::Context, source: &RichText, face: Face, width: f64) -> Self {
        let attrs = AttrList::new();
        let mut links = Vec::new();
        let mut text = String::new();
        for run in &source.runs {
            let start = text.len() as i32;
            text.push_str(&run.text.replace('\0', "�"));
            let bytes = start..text.len() as i32;
            style(&attrs, &bytes, &run.marks, matches!(face, Face::Checked));
            if let Some(Link::Url(target)) = &run.marks.link
                && let Some(href) = uri(target)
            {
                links.push((bytes, href));
            }
        }
        let layout = face.layout(ctx, &text, width);
        layout.set_attributes(Some(&attrs));
        Self {
            layout,
            face,
            links,
        }
    }

    pub fn plain(ctx: &pango::Context, value: &str, face: Face, width: f64) -> Self {
        Self {
            layout: face.layout(ctx, value, width),
            face,
            links: vec![],
        }
    }

    pub fn height(&self, line: &LayoutLine) -> f64 {
        (f64::from(line.extents().1.height()) / UNIT + 2.).max(self.face.size() * 1.4)
    }

    pub fn draw(
        &self,
        cr: &Context,
        line: &LayoutLine,
        x: f64,
        top: f64,
        height: f64,
    ) -> Result<()> {
        let logical = line.extents().1;
        let baseline = top + (height - f64::from(logical.height()) / UNIT) / 2.
            - f64::from(logical.y()) / UNIT;
        color(cr, self.face.ink());
        cr.move_to(x, baseline);
        functions::show_layout_line(cr, line);

        let start = line.start_index();
        let end = start + line.length();
        for (range, url) in self.links
            [self.links.partition_point(|(range, _)| range.end <= start)..]
            .iter()
            .take_while(|(range, _)| range.start < end)
        {
            for span in line
                .x_ranges(range.start.max(start), range.end.min(end))
                .chunks_exact(2)
            {
                let left = x + f64::from(span[0]) / UNIT;
                let width = f64::from(span[1] - span[0]) / UNIT;
                if width > 0. {
                    cr.tag_begin(
                        "Link",
                        &format!("rect=[{left} {top} {width} {height}] uri='{url}'"),
                    );
                    cr.tag_end("Link");
                }
            }
        }
        cr.status()?;
        Ok(())
    }
}

#[test]
fn annotations_allow_web_urls_and_escape_the_tag_grammar() {
    assert!(uri("javascript:void(0)").is_none());
    assert!(uri("file:///etc/passwd").is_none());
    assert!(uri("https://example.org/\0xyz").is_none());
    assert_eq!(
        uri("https://example.org/it's").as_deref(),
        Some("https://example.org/it%27s")
    );
}
