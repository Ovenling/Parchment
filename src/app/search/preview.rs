//! Read-only excerpts. Rendering an editor here would register duplicate
//! input IDs and could edit the current page while moving through the list.
use super::*;
use crate::model::{Block, Page};
use egui::{
    Color32, Label,
    text::{LayoutJob, TextFormat},
};
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct Preview {
    location: String,
    kind: String,
    edited: Option<chrono::NaiveDate>,
    body: Vec<Line>,
    highlight: Highlight,
}

struct Line {
    text: String,
    field: Option<String>,
    active: bool,
    heading: bool,
    code: bool,
    image: Option<Id>,
}

impl Line {
    fn new(text: String, active: bool) -> Self {
        Self {
            text,
            active,
            field: None,
            heading: false,
            code: false,
            image: None,
        }
    }
}

// A long match (PDF page or paragraph) needs the surrounding words even
// when the first hit is far past the beginning of its source.
fn excerpt(text: &str, highlight: &Highlight, limit: usize) -> String {
    let start = if text.len() > limit {
        highlight.matches(text).next().map_or(0, |(i, _)| {
            text[..i]
                .char_indices()
                .rev()
                .nth(limit / 4)
                .map_or(0, |(i, _)| i)
        })
    } else {
        0
    };
    let mut part = text[start..].chars();
    let mut snippet = String::new();
    if start != 0 {
        snippet.push('…');
    }
    snippet.extend(part.by_ref().take(limit));
    if part.next().is_some() {
        snippet.push('…');
    }
    snippet.split_whitespace().collect::<Vec<_>>().join(" ")
}

enum Highlight {
    None,
    Words(Vec<String>),
    // A regular expression can match punctuation or just part of a word.
    Exact(String),
}

impl Highlight {
    fn new(query: &str, matched: Option<&str>) -> Self {
        match matched {
            Some("") => Self::None,
            Some(text) => Self::Exact(text.into()),
            None => Self::Words(query.unicode_words().map(str::to_lowercase).collect()),
        }
    }

    fn matches<'a>(&'a self, text: &'a str) -> Box<dyn Iterator<Item = (usize, &'a str)> + 'a> {
        match self {
            Self::None => Box::new(std::iter::empty()),
            Self::Exact(s) => Box::new(text.match_indices(s)),
            Self::Words(terms) => Box::new(text.unicode_word_indices().filter(|(_, word)| {
                let lower = word.to_lowercase();
                terms.iter().any(|t| lower.starts_with(t))
            })),
        }
    }
}

fn highlighted(text: &str, highlight: &Highlight, font: FontId, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let plain = TextFormat::simple(font, color);
    let marked = TextFormat {
        background: theme::palette().nav_selection,
        color: theme::palette().ink,
        ..plain.clone()
    };
    let mut offset = 0;
    for (start, word) in highlight.matches(text) {
        if start > offset {
            job.append(&text[offset..start], 0., plain.clone());
        }
        job.append(word, 0., marked.clone());
        offset = start + word.len();
    }
    if offset < text.len() {
        job.append(&text[offset..], 0., plain);
    }
    job
}

fn surrounding(page: &Page, id: Id) -> Option<(&[Block], usize)> {
    for (i, b) in page.blocks.iter().enumerate() {
        if b.id == id {
            return Some((&page.blocks, i));
        }
        if let Some(widget) = &b.widget
            && let Some(found) = widget.panels().iter().find_map(|p| surrounding(p, id))
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn page_label(w: &Workspace, id: Id, selection: &[Id]) -> String {
    let Some(page) = w.pages.get(&id) else {
        return "Page unavailable".into();
    };
    let title = page.display_title();
    if selection.is_empty() {
        return title.into();
    }
    match page.selected_blocks(selection).len() {
        0 => format!("{title} · Selected blocks unavailable"),
        1 => format!("{title} · 1 block"),
        n => format!("{title} · {n} blocks"),
    }
}

fn block_line(w: &Workspace, block: &Block, active: bool, terms: &Highlight) -> Option<Line> {
    let text = match block.kind {
        BlockKind::Divider => return None,
        BlockKind::ChildPage { page }
        | BlockKind::PageLink { page: Some(page) }
        | BlockKind::PageEmbed { page: Some(page) } => {
            if w.is_hidden(page) {
                return None;
            }
            format!("↗ {}", page_label(w, page, &block.embedded_blocks))
        }
        _ => crate::storage::searchable_text(block),
    };
    let mut text = excerpt(
        &text,
        if active { terms } else { &Highlight::None },
        if active { 440 } else { 114 },
    );
    if text.is_empty() {
        if let BlockKind::Widget(kind) = block.kind {
            text = kind.label().to_owned();
        } else if !active {
            return None;
        } else {
            text = "Empty block".to_owned();
        }
    }
    let prefix = match block.kind {
        BlockKind::Checklist { checked: true } => "☑ ",
        BlockKind::Checklist { checked: false } => "☐ ",
        BlockKind::Bullet => "• ",
        BlockKind::Quote => "“ ",
        _ => "",
    };
    let mut line = Line::new(format!("{prefix}{text}"), active);
    line.heading = block.kind.heading_level().is_some();
    line.code = matches!(block.kind, BlockKind::Code { .. });
    if active && matches!(block.kind, BlockKind::Image { .. }) {
        line.image = Some(block.id);
    }
    Some(line)
}

impl Preview {
    fn new(app: &Notebook, search: &Search, row: &Row) -> Self {
        let w = &app.workspace;
        let hit = &row.hit;
        let page = &w.pages[&hit.page];
        let db = w
            .collections
            .values()
            .find(|db| db.records.contains_key(&hit.page));
        let location = if let Some(db) = db {
            db.name.clone()
        } else {
            w.ancestors(hit.page)
                .into_iter()
                .rev()
                .map(|id| w.item_name(id))
                .collect::<Vec<_>>()
                .join("  ›  ")
        };
        let edited = db
            .and_then(|d| d.tracking.edited(hit.page))
            .map(|t| t.date())
            .or_else(|| search.dates.as_ref()?.get(&hit.page).copied());
        let mut body = Vec::new();
        let terms = Highlight::new(&search.text, row.matched.as_deref());
        let kind = if let Some((block, number)) = row.pdf {
            let passage = app.pdf_index.excerpt(block, number).unwrap_or(&hit.preview);
            let mut line = Line::new(excerpt(passage, &terms, 780), true);
            line.field = Some(hit.preview.split(" · p. ").next().unwrap_or("PDF").into());
            body.push(line);
            format!("PDF  ·  Page {number}")
        } else {
            if let Some(db) = db
                && hit.block.is_none()
            {
                let hidden = w.hidden_pages();
                let computed = crate::database::computed::ComputedValues::for_record(
                    w, db.id, hit.page, &hidden,
                );
                let mut fields: Vec<_> = db.properties.iter().filter(|p| !p.archived).collect();
                fields.sort_by_key(|p| Some(p.id) != hit.property);
                for p in fields {
                    let Some(value) = computed.value(&db.records[&hit.page], hit.page, p.id) else {
                        continue;
                    };
                    let rendered = properties::display(w, &hidden, p, value);
                    if rendered.is_empty() {
                        continue;
                    }
                    let active = hit.property == Some(p.id);
                    let mut line = Line::new(
                        excerpt(&rendered, &terms, if active { 320 } else { 98 }),
                        active,
                    );
                    line.field = Some(p.name.clone());
                    body.push(line);
                    if body.len() == 4 {
                        break;
                    }
                }
            }
            if let Some(block) = hit.block.and_then(|id| page.find_block(|b| b.id == id)) {
                let id =
                    matching_panel_block(block, row.matched.as_deref().unwrap_or(&search.text))
                        .unwrap_or(block.id);
                if let Some((blocks, i)) = surrounding(page, id) {
                    if let Some(line) = blocks[..i]
                        .iter()
                        .rev()
                        .find_map(|b| block_line(w, b, false, &terms))
                    {
                        body.push(line);
                    }
                    body.extend(
                        blocks[i..]
                            .iter()
                            .filter_map(|b| block_line(w, b, b.id == id, &terms))
                            .take(4),
                    );
                }
            } else {
                body.extend(
                    page.blocks
                        .iter()
                        .filter_map(|b| block_line(w, b, false, &terms))
                        .take(6),
                );
            }
            if hit.property.is_some() {
                "Property"
            } else if let Some(b) = hit.block.and_then(|id| page.find_block(|b| b.id == id)) {
                match b.kind {
                    BlockKind::Checklist { checked: true } => "Completed task",
                    BlockKind::Checklist { checked: false } => "Task",
                    BlockKind::File => "File",
                    BlockKind::Image { .. } => "Image",
                    BlockKind::Code { .. } => "Code",
                    BlockKind::Bookmark => "Bookmark",
                    BlockKind::Widget(kind) => kind.label(),
                    BlockKind::Quote => "Quote",
                    BlockKind::Callout { .. } => "Callout",
                    k if k.heading_level().is_some() => "Heading",
                    _ => "Text",
                }
            } else if db.is_some() {
                "Record"
            } else {
                "Page"
            }
            .into()
        };
        // Excerpts collapse whitespace after locating the original match.
        let highlight = match terms {
            Highlight::Exact(s) => Highlight::new(
                "",
                Some(&s.split_whitespace().collect::<Vec<_>>().join(" ")),
            ),
            other => other,
        };
        Self {
            location,
            kind,
            edited,
            body,
            highlight,
        }
    }
}

pub(super) fn show(ui: &mut Ui, app: &Notebook, search: &mut Search) {
    let index = search.selected;
    let row = &search.results.as_ref().unwrap()[index];
    if search.detail.as_ref().is_none_or(|(i, _)| *i != index) {
        search.detail = Some((index, Preview::new(app, search, row)));
    }
    let view = &search.detail.as_ref().unwrap().1;
    let rect = ui.max_rect();
    ui.painter()
        .rect_filled(rect, 0, theme::palette().inspector);
    ui.painter().vline(
        rect.left(),
        rect.y_range(),
        Stroke::new(1., theme::palette().line),
    );
    let page = &app.workspace.pages[&row.hit.page];
    Frame::new()
        .inner_margin(egui::Margin::symmetric(17, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6., 9.);
            ui.spacing_mut().scroll.floating_allocated_width = 10.;
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("preview")
                .auto_shrink([false, true]);
            let key = ui.scope_id().with("last-preview");
            if ui.data_mut(|d| {
                let old = d.get_temp::<egui::Id>(key);
                let next = egui::Id::unique(row.key());
                d.insert_temp(key, next);
                old != Some(next)
            }) {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&view.kind)
                            .font(bold(12.5))
                            .color(theme::palette().accent),
                    );
                    if let Some(date) = view.edited
                        && ui.available_width() > 145.
                    {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("Edited {}", date.format("%b %-d, %Y")))
                                    .size(12.)
                                    .color(theme::palette().muted),
                            );
                        });
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(page_icons::image(
                        ui,
                        page.icon.as_deref(),
                        Icon::FileText,
                        20.,
                        theme::palette().nav_text,
                    ));
                    ui.add(
                        Label::new(RichText::new(page.display_title()).font(bold(20.)))
                            .wrap()
                            .selectable(false),
                    );
                });
                if !view.location.is_empty() {
                    ui.add(
                        Label::new(
                            RichText::new(&view.location)
                                .size(12.5)
                                .color(theme::palette().muted),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&view.location);
                }
                rule(ui);
                if view.body.is_empty() {
                    ui.weak("No content to preview");
                }
                for line in &view.body {
                    if let Some(field) = &line.field {
                        ui.add(
                            Label::new(RichText::new(field).font(bold(12.5)).color(
                                if line.active {
                                    theme::palette().accent
                                } else {
                                    theme::palette().muted
                                },
                            ))
                            .truncate(),
                        );
                    }
                    if let Some(id) = line.image
                        && let Some(file) = page
                            .find_block(|b| b.id == id)
                            .and_then(|b| b.attachment.as_ref())
                        && let Some(texture) = crate::editor::widget_texture(ui, &file.bytes)
                    {
                        let size = texture.size_vec2();
                        let scale = (ui.available_width() / size.x).min(150. / size.y).min(1.);
                        ui.image((texture.id(), size * scale));
                    }
                    let frame = if line.active {
                        Frame::new()
                            .inner_margin(8)
                            .corner_radius(6)
                            .fill(theme::palette().control)
                    } else {
                        Frame::NONE
                    };
                    frame.show(ui, |ui| {
                        let font = if line.code {
                            FontId::monospace(13.)
                        } else if line.heading {
                            bold(15.)
                        } else {
                            FontId::proportional(14.)
                        };
                        let color = if line.active || line.heading {
                            theme::palette().ink
                        } else {
                            theme::palette().nav_text
                        };
                        let highlight = if row.matched.is_some() && !line.active {
                            &Highlight::None
                        } else {
                            &view.highlight
                        };
                        let job = highlighted(&line.text, highlight, font, color);
                        ui.add(Label::new(job).wrap().selectable(false));
                    });
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_finds_a_distant_match_and_preserves_unicode_boundaries() {
        let text = format!("{} Cérémonie du thé 茶道", "αβγ ".repeat(1600));
        let words = Highlight::new("cérémo", None);
        let part = excerpt(&text, &words, 96);
        assert!(part.starts_with('…') && part.contains("Cérémonie"));
        let job = highlighted(
            &part,
            &words,
            FontId::proportional(14.),
            theme::palette().muted,
        );
        assert_eq!(job.text, part);
        assert!(
            job.sections
                .iter()
                .any(|s| s.format.background == theme::palette().nav_selection)
        );
    }

    #[test]
    fn pattern_preview_marks_the_matched_substring_instead_of_regex_syntax() {
        let text = format!("{} ABC-2026.42 archive", "茶道 ".repeat(800));
        let mark = Highlight::new("", Some("-2026.42"));
        let part = excerpt(&text, &mark, 90);
        let job = highlighted(
            &part,
            &mark,
            FontId::proportional(14.),
            theme::palette().muted,
        );
        let marked = job
            .sections
            .iter()
            .find(|s| s.format.background == theme::palette().nav_selection)
            .unwrap();
        let range = &marked.byte_range;
        assert_eq!(&job.text[range.start.0..range.end.0], "-2026.42");
    }
}
