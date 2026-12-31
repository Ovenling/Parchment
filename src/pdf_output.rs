//! The same print-ready document is used for file export and the print portal.
//! All dimensions are PDF points. Rendering is detached from the window theme,
//! monitor scale, local fold state and the availability of a network.
use anyhow::{Context as _, Result, ensure};
use cairo::{Context, Filter, ImageSurface, PdfMetadata, PdfSurface};
use pangocairo::functions;
use std::collections::BTreeSet;

use crate::{
    model::{
        Block, BlockKind, CalloutTone, HeadingLevel, Id, Link, Marks, Page, RichText, Workspace,
    },
    widgets::{QrRender, Widget},
};

mod tables;
mod text;
use text::{Face, Text};

const WIDTH: f64 = 210. * 72. / 25.4;
const HEIGHT: f64 = 297. * 72. / 25.4;
const LEFT: f64 = 52.;
const RIGHT: f64 = WIDTH - LEFT;
const TOP: f64 = 56.;
const BOTTOM: f64 = HEIGHT - 60.;
const INK: u32 = 0x202731;
const MUTED: u32 = 0x596576;
const ACCENT: u32 = 0x2e568f;
const TINT: u32 = 0xf1f4f8;
const BORDER: u32 = 0xd7dde5;

fn color(cr: &Context, rgb: u32) {
    let [_, r, g, b] = rgb.to_be_bytes();
    cr.set_source_rgb(
        f64::from(r) / 255.,
        f64::from(g) / 255.,
        f64::from(b) / 255.,
    );
}

pub(crate) fn render(workspace: &Workspace, id: Id) -> Result<Vec<u8>> {
    let page = workspace.pages.get(&id).context("Page no longer exists")?;
    let hidden = workspace.hidden_pages();
    ensure!(
        !hidden.contains(&id),
        "Restore this page before printing or exporting"
    );
    document(page.display_title(), hidden, |doc| {
        if let Some(cover) = &page.cover {
            doc.image(LEFT, &cover.load()?, RIGHT - LEFT, 150.)?;
        }
        doc.record(workspace, id)?;
        doc.blocks(workspace, page, LEFT)?;
        Ok(())
    })
}

pub(crate) fn render_view(w: &Workspace, db: Id, view: Id) -> Result<Vec<u8>> {
    let collection = w
        .collections
        .get(&db)
        .context("Database no longer exists")?;
    ensure!(!w.is_hidden(db), "Restore the database before exporting");
    let selected = collection
        .views
        .iter()
        .find(|v| v.id == view)
        .context("View was removed")?;
    let label = if selected.name.trim().is_empty() {
        selected.layout.label()
    } else {
        &selected.name
    };
    let title = format!("{}  /  {}", w.item_name(db), label);
    document(&title, w.hidden_pages(), |doc| {
        doc.database(w, view, LEFT, false)
    })
}

fn document(
    title: &str,
    hidden: BTreeSet<Id>,
    content: impl FnOnce(&mut Document<'_>) -> Result<()>,
) -> Result<Vec<u8>> {
    let pdf = PdfSurface::for_stream(WIDTH, HEIGHT, Vec::<u8>::new())?;
    pdf.set_metadata(PdfMetadata::Creator, "Parchment")?;
    pdf.set_metadata(PdfMetadata::Title, &title.replace('\0', "�"))?;
    {
        let cr = Context::new(&pdf)?;
        let fonts = functions::create_context(&cr);
        let mut doc = Document {
            cr,
            fonts,
            title,
            hidden,
            y: TOP,
            sheet: 1,
        };
        doc.plain(LEFT, title, Face::Title)?;
        doc.y += 9.;
        content(&mut doc)?;
        doc.finish_sheet()?;
    }
    let stream = pdf.finish_output_stream().map_err(|e| e.error)?;
    pdf.status()?;
    Ok(*stream
        .downcast::<Vec<u8>>()
        .ok()
        .context("Missing PDF data")?)
}

struct Document<'a> {
    cr: Context,
    fonts: pango::Context,
    title: &'a str,
    hidden: BTreeSet<Id>,
    y: f64,
    sheet: usize,
}

impl Document<'_> {
    fn rect(&self, x: f64, y: f64, width: f64, height: f64, fill: u32) -> Result<()> {
        color(&self.cr, fill);
        self.cr.rectangle(x, y, width, height);
        self.cr.fill()?;
        Ok(())
    }

    fn label(&self, x: f64, top: f64, width: f64, label: &str, face: Face) -> Result<()> {
        let layout = face.layout(&self.fonts, label, width);
        layout.set_single_paragraph_mode(true);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        color(&self.cr, MUTED);
        self.cr.move_to(x, top);
        functions::show_layout(&self.cr, &layout);
        self.cr.status()?;
        Ok(())
    }

    fn finish_sheet(&self) -> Result<()> {
        let line = HEIGHT - 43.;
        self.rect(LEFT, line, RIGHT - LEFT, 0.65, BORDER)?;
        self.label(
            LEFT,
            line + 9.,
            RIGHT - LEFT - 65.,
            self.title,
            Face::Caption,
        )?;
        self.label(
            RIGHT - 39.,
            line + 9.,
            61.,
            &format!("Page {}", self.sheet),
            Face::Caption,
        )?;
        self.cr.show_page()?;
        Ok(())
    }

    fn reserve(&mut self, height: f64) -> Result<()> {
        if self.y + height > BOTTOM && self.y > TOP {
            self.finish_sheet()?;
            self.sheet += 1;
            self.y = TOP;
        }
        Ok(())
    }

    fn plain(&mut self, x: f64, value: &str, face: Face) -> Result<()> {
        if matches!(face, Face::Heading(_)) {
            self.reserve(44.)?;
        }
        self.flow(x, Text::plain(&self.fonts, value, face, RIGHT - x))
    }

    fn flow(&mut self, x: f64, text: Text) -> Result<()> {
        for line in text.layout.lines_readonly() {
            let h = text.height(&line);
            self.reserve(h)?;
            text.draw(&self.cr, &line, x, self.y, h)?;
            self.y += h;
        }
        self.y += 4.;
        Ok(())
    }

    fn image(&mut self, x: f64, data: &[u8], width: f64, height: f64) -> Result<()> {
        let Ok(mut decoded) = crate::images::decode(data, 16384) else {
            return self.plain(x, "Image unavailable", Face::Caption);
        };
        if decoded.width().max(decoded.height()) > 2048 {
            decoded = decoded.thumbnail(2048, 2048);
        }
        let surface = crate::images::cairo_surface(decoded)?;
        self.paint_image(x, &surface, width, height, Filter::Good)
    }

    fn paint_image(
        &mut self,
        x: f64,
        surface: &ImageSurface,
        width: f64,
        height: f64,
        filter: Filter,
    ) -> Result<()> {
        let (w, h) = (surface.width(), surface.height());
        let scale = (width / f64::from(w)).min(height / f64::from(h)).min(1.);
        let scaled_h = f64::from(h) * scale;
        self.reserve(scaled_h + 20.)?;
        self.cr.save()?;
        self.cr
            .translate(x + (RIGHT - x - f64::from(w) * scale) / 2., self.y);
        self.cr.scale(scale, scale);
        self.cr.set_source_surface(surface, 0., 0.)?;
        self.cr.source().set_filter(filter);
        self.cr.paint()?;
        self.cr.restore()?;
        self.y += scaled_h + 5.;
        Ok(())
    }

    fn blocks(&mut self, w: &Workspace, page: &Page, base: f64) -> Result<()> {
        let mut ordinals = [0_usize; 256];
        for block in &page.blocks {
            use BlockKind::*;
            let depth = usize::from(block.depth);
            let x = (base + depth as f64 * 15.).min(RIGHT - 150.);
            ordinals[depth + 1..].fill(0);
            if block.kind == Numbered {
                ordinals[depth] += 1;
            } else {
                ordinals[depth] = 0;
            }
            match block.kind {
                Divider => {
                    self.reserve(16.)?;
                    self.rect(x, self.y + 6., RIGHT - x, 0.8, BORDER)?;
                    self.y += 16.;
                }
                Image { width } => {
                    if let Some(file) = &block.attachment {
                        let width = width
                            .map_or(RIGHT - x, |px| 0.75 * f64::from(px))
                            .clamp(1., RIGHT - x);
                        self.image(x, &file.bytes.load()?, width, 400.)?;
                    }
                    if !block.text.is_empty() {
                        self.plain(x, &block.text.plain(), Face::Caption)?;
                    }
                }
                File => self.plain(x, &crate::storage::searchable_text(block), Face::Cell)?,
                ChildPage { page: target }
                | PageLink { page: Some(target) }
                | PageEmbed { page: Some(target) } => {
                    if let Some(target) = w
                        .pages
                        .get(&target)
                        .filter(|p| !self.hidden.contains(&p.id))
                    {
                        self.plain(x, &format!("↗  {}", target.display_title()), Face::Column)?;
                        if !block.embedded_blocks.is_empty() {
                            let body = crate::app::print_selection(target, &block.embedded_blocks);
                            self.blocks(w, &body, x + 12.)?;
                        }
                    }
                }
                PageLink { page: None } | PageEmbed { page: None } => {}
                Bookmark => {
                    self.reserve(40.)?;
                    if let Some(card) = &block.bookmark {
                        if let Some(title) = &card.title {
                            self.plain(x, title, Face::Column)?;
                        }
                        if let Some(description) = &card.description {
                            self.plain(x, description, Face::Caption)?;
                        }
                    }
                    self.url(x, block.text.plain())?;
                }
                DatabaseView { view } => self.database(w, view, x, true)?,
                Progress if block.progress.is_some() => self.plain(
                    x,
                    &crate::widgets::linked_text(w, block).unwrap_or_default(),
                    Face::Cell,
                )?,
                Widget(_) => self.widget(w, page, block, x)?,
                TableOfContents => {
                    self.plain(x, "Contents", Face::Column)?;
                    for heading in &page.blocks {
                        if let Some(level) = heading.kind.heading_level() {
                            let indent = match level {
                                HeadingLevel::One => 0.,
                                HeadingLevel::Two => 12.,
                                HeadingLevel::Three => 24.,
                            };
                            self.plain(x + indent, &heading.text.plain(), Face::Cell)?;
                        }
                    }
                }
                _ => self.paragraph(x, block, ordinals[depth])?,
            }
        }
        Ok(())
    }

    fn url(&mut self, x: f64, href: String) -> Result<()> {
        let text = RichText::with_marks(
            href.clone(),
            Marks {
                link: Some(Link::Url(href)),
                ..Default::default()
            },
        );
        self.flow(x, Text::rich(&self.fonts, &text, Face::Cell, RIGHT - x))
    }

    fn widget(&mut self, w: &Workspace, page: &Page, block: &Block, x: f64) -> Result<()> {
        let Some(widget) = block.widget.as_deref() else {
            return Ok(());
        };
        match widget {
            Widget::Columns(layout) | Widget::Tabs(layout) => {
                let name = if matches!(widget, Widget::Tabs(_)) {
                    "Tab"
                } else {
                    "Column"
                };
                for (i, panel) in layout.panels.iter().enumerate() {
                    let title = if panel.title.trim().is_empty() {
                        format!("{name} {}", i + 1)
                    } else {
                        panel.title.clone()
                    };
                    self.plain(x, &title, Face::Heading(12.))?;
                    self.blocks(w, panel, x + 12.)?;
                }
            }
            Widget::RecordComparison(s) => {
                if let Some(matrix) = crate::widgets::records::matrix(w, s)
                    && !matrix.records.is_empty()
                {
                    for (i, row) in matrix.cells(w).enumerate() {
                        self.table_row(x, &row, i == 0)?;
                    }
                } else {
                    self.plain(x, "Record comparison unavailable", Face::Caption)?;
                }
            }
            Widget::PdfExcerpt(s) => {
                use crate::widgets::pdf::excerpt;
                if let Ok(png) = excerpt::png(w, block, s) {
                    self.image(x, &png, RIGHT - x, 400.)?;
                }
                self.plain(x, &excerpt::label(w, block, s), Face::Caption)?;
            }
            Widget::Query(_) => self.plain(
                x,
                &crate::widgets::linked_text(w, block).unwrap_or_default(),
                Face::Cell,
            )?,
            Widget::Table(table) => {
                for (i, row) in table.text_rows().enumerate() {
                    self.table_row(x, &row, i == 0)?;
                }
            }
            Widget::Footnotes(notes) => {
                self.plain(x, "Footnotes", Face::Column)?;
                let mut seen = BTreeSet::new();
                for run in page.blocks.iter().flat_map(|b| &b.text.runs) {
                    if let Some(id) = run.marks.footnote
                        && seen.insert(id)
                        && let Some(note) = notes.notes.get(&id)
                    {
                        self.plain(x, &format!("{}  {note}", run.text), Face::Caption)?;
                    }
                }
            }
            Widget::Index(_) => {
                let mut pages: Vec<_> = w
                    .pages
                    .values()
                    .filter(|child| {
                        child.parent == Some(page.id) && !self.hidden.contains(&child.id)
                    })
                    .collect();
                pages.sort_by_key(|p| (p.position, p.display_title().to_lowercase()));
                self.plain(x, "Subpages", Face::Column)?;
                for child in pages {
                    self.plain(x, child.display_title(), Face::Cell)?;
                }
            }
            Widget::Compare(_) => {
                for file in [&block.attachment, &block.secondary].into_iter().flatten() {
                    self.image(x, &file.bytes.load()?, RIGHT - x, 275.)?;
                }
            }
            Widget::Gallery(gallery) => {
                for item in &gallery.images {
                    use crate::gallery_media::Format;
                    match Format::of(&item.image) {
                        Format::Video(_) => {
                            self.plain(x, &format!("Video · {}", item.image.name), Face::Cell)?
                        }
                        Format::Animation("GIF") => {
                            let bytes = item.image.bytes.load()?;
                            if let Some(Ok(frame)) = crate::gallery_media::frames(&bytes)?.next() {
                                let surface =
                                    crate::images::cairo_surface(frame.into_buffer().into())?;
                                self.paint_image(x, &surface, RIGHT - x, 300., Filter::Good)?;
                            }
                        }
                        _ => self.image(x, &item.image.bytes.load()?, RIGHT - x, 300.)?,
                    }
                    if !item.caption.is_empty() {
                        self.plain(x, &item.caption, Face::Caption)?;
                    }
                }
            }
            Widget::Json(json) => {
                self.plain(x, &json.source, Face::Code)?;
            }
            Widget::Qr(code) => {
                // The attachments are parts of the design. Print only the
                // finished code, and keep module edges sharp when scaled.
                let image = code
                    .png(block.attachment.as_deref(), block.secondary.as_deref())
                    .and_then(|png| crate::images::decode(&png, 16384))
                    .and_then(crate::images::cairo_surface);
                if let Ok(surface) = image {
                    let side = (code.width * 0.75).clamp(1., RIGHT - x);
                    self.paint_image(x, &surface, side, side, Filter::Nearest)?;
                } else {
                    self.plain(x, widget.kind().label(), Face::Column)?;
                    if !code.value.is_empty() {
                        self.plain(x, &code.value, Face::Cell)?;
                    }
                }
            }
            _ => {
                self.reserve(35.)?;
                self.plain(x, widget.kind().label(), Face::Column)?;
                let body = crate::storage::searchable_text(block);
                if !body.trim().is_empty() {
                    self.plain(x, body.trim(), Face::Cell)?;
                }
            }
        }
        self.y += 5.;
        Ok(())
    }

    fn paragraph(&mut self, x: f64, block: &Block, ordinal: usize) -> Result<()> {
        use BlockKind::*;
        let mut text_x = x;
        let mut face = Face::Body;
        let mut stripe = None;
        let mut shaded = false;
        let label = match block.kind {
            Quote => {
                stripe = Some(0x8795aa);
                text_x += 12.;
                None
            }
            Callout { tone } => {
                let (label, ink) = match tone {
                    CalloutTone::Note => ("Note", ACCENT),
                    CalloutTone::Tip => ("Tip", 0x167353),
                    CalloutTone::Warning => ("Warning", 0xac6412),
                };
                stripe = Some(ink);
                shaded = true;
                text_x += 12.;
                Some(label)
            }
            Code { language } => {
                shaded = true;
                text_x += 12.;
                face = Face::Code;
                Some(language.label())
            }
            Bullet | Toggle { .. } | ToggleHeading { .. } => {
                text_x += 15.;
                None
            }
            Checklist { checked } => {
                text_x += 17.;
                if checked {
                    face = Face::Checked;
                }
                None
            }
            Numbered => {
                text_x += 18. + (ordinal.ilog10() as f64) * 5.;
                None
            }
            _ => None,
        };
        if let Some(level) = block.kind.heading_level() {
            let size = match level {
                HeadingLevel::One => 18.,
                HeadingLevel::Two => 15.,
                HeadingLevel::Three => 13.,
            };
            face = Face::Heading(size);
            self.y += 8.;
            self.reserve(2.5 * size + 18.)?;
        }
        if let Some(label) = label {
            self.reserve(50.)?;
            self.label(x, self.y, RIGHT - x, label, Face::Caption)?;
            self.y += 15.;
        }
        let right = if shaded { RIGHT - 12. } else { RIGHT };
        let text = Text::rich(&self.fonts, &block.text, face, right - text_x);
        let lines = text.layout.lines_readonly();
        for (idx, line) in lines.iter().enumerate() {
            let h = text.height(line);
            let pad = if shaded { 6. } else { 0. };
            let top = if idx == 0 { pad } else { 0. };
            let bottom = if idx + 1 == lines.len() { pad } else { 0. };
            let band = top + h + bottom;
            self.reserve(band)?;
            if shaded {
                self.rect(x, self.y, RIGHT - x, band, TINT)?;
            }
            if let Some(ink) = stripe {
                self.rect(x, self.y, 2.5, band, ink)?;
            }
            if idx == 0 {
                let mid = self.y + top + h / 2.;
                match block.kind {
                    Checklist { checked } => {
                        self.cr.rectangle(x, mid - 4.5, 9., 9.);
                        color(&self.cr, MUTED);
                        self.cr.set_line_width(0.9);
                        self.cr.stroke()?;
                        if checked {
                            self.cr.move_to(x + 2., mid);
                            self.cr.rel_line_to(2., 2.);
                            self.cr.rel_line_to(4., -5.);
                            color(&self.cr, ACCENT);
                            self.cr.set_line_width(1.3);
                            self.cr.stroke()?;
                        }
                    }
                    Bullet | Toggle { .. } | ToggleHeading { .. } => {
                        color(&self.cr, ACCENT);
                        self.cr.arc(x + 4., mid, 2., 0., std::f64::consts::TAU);
                        self.cr.fill()?;
                    }
                    Numbered => {
                        self.label(x, mid - 6., text_x - x, &format!("{ordinal}."), Face::Cell)?
                    }
                    _ => {}
                }
            }
            text.draw(&self.cr, line, text_x, self.y + top, h)?;
            self.y += band;
        }
        self.y += if ordinal > 0 || matches!(block.kind, Bullet | Checklist { .. }) {
            2.
        } else {
            5.
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests;
