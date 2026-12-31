//! Lay out each paragraph as one selectable galley. Link hit boxes are derived
//! from its actual wrapped rows so long names remain clickable on small screens.
use super::*;
use crate::{
    database::{Value, computed::ComputedValues},
    menu,
    model::{Marks, RichText as Source, Run},
};
use egui::{CursorIcon, Response, Sense, Shape, text::TextFormat};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Link {
    Page(Id),
    Database(Id),
    Block(Id),
    Property(Id, Id),
    External(Arc<str>),
}

impl Link {
    pub(super) fn parse(url: &str) -> Option<Self> {
        if let Some(rest) = url.strip_prefix("parchment://") {
            let (kind, key) = rest.split_once('/')?;
            return Some(match kind {
                "page" => Self::Page(key.parse().ok()?),
                "database" => Self::Database(key.parse().ok()?),
                "block" => Self::Block(key.parse().ok()?),
                "property" => {
                    let (row, property) = key.split_once('/')?;
                    Self::Property(row.parse().ok()?, property.parse().ok()?)
                }
                _ => return None,
            });
        }
        crate::bookmarks::bookmark_url(url).map(|u| Self::External(Arc::from(u.as_str())))
    }

    fn reference(&self) -> Option<Id> {
        match self {
            Self::Page(id) | Self::Database(id) | Self::Block(id) | Self::Property(id, _) => {
                Some(*id)
            }
            Self::External(_) => None,
        }
    }

    /// A link's label is never allowed to spoof another workspace item's name.
    pub(super) fn label(&self, w: &Workspace, fallback: &str) -> Option<String> {
        match *self {
            Self::Page(id) if w.pages.contains_key(&id) && !w.is_hidden(id) => {
                Some(w.item_name(id).into())
            }
            Self::Database(id) if w.collections.contains_key(&id) && !w.is_hidden(id) => {
                Some(w.item_name(id).into())
            }
            Self::Block(id) => {
                let page = &w.pages[&w.block_owner(id)?];
                let b = page.find_block(|b| b.id == id)?;
                let text = b.text.plain();
                Some(
                    text.lines()
                        .find(|s| !s.trim().is_empty())
                        .unwrap_or(page.display_title())
                        .chars()
                        .take(140)
                        .collect(),
                )
            }
            Self::Property(row, column) if !w.is_hidden(row) => property_value(w, row, column),
            Self::External(ref url) => Some(if fallback.is_empty() {
                url.to_string()
            } else {
                fallback.to_owned()
            }),
            _ => None,
        }
    }

    fn interact(&self, response: Response, actions: &mut Vec<Action>) {
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let (id, kind) = match self {
            Self::External(url) => {
                if response.clicked() {
                    actions.push(Action::External(url.to_string()));
                }
                menu::context(&response).show(|ui| {
                    if menu::action(ui, Icon::Copy, "Copy link address").clicked() {
                        ui.ctx().copy_text(url.to_string());
                        ui.close();
                    }
                });
                response.on_hover_text(url.as_ref());
                return;
            }
            Self::Page(id) | Self::Property(id, _) => (*id, "page"),
            Self::Block(id) => (*id, "block"),
            Self::Database(id) => (*id, "database"),
        };
        let block = kind == "block";
        if !block && menu::new_tab_click(&response) {
            actions.push(Action::Shortcut(id, menu::PageOpen::NewTab));
        } else if response.clicked() {
            actions.push(if block {
                Action::Block(id)
            } else {
                Action::Open(id)
            });
        }
        menu::context(&response).show(|ui| {
            if menu::action(ui, Icon::Glyph("eye"), "Show preview").clicked() {
                actions.push(Action::Expand(Box::new(Spec {
                    kind: kind.into(),
                    id: Some(id),
                    ..Default::default()
                })));
                ui.close();
            }
            if !block && let Some(dest) = menu::page_actions(ui) {
                actions.push(Action::Shortcut(id, dest));
            }
        });
    }
}

fn property_value(w: &Workspace, row: Id, column: Id) -> Option<String> {
    let db = w
        .collections
        .values()
        .find(|db| db.records.contains_key(&row))?;
    let p = db.property(column).filter(|p| !p.archived)?;
    let hidden = w.hidden_pages();
    let computed = ComputedValues::for_record(w, db.id, row, &hidden);
    if let Some(e) = computed.error(row, column) {
        return Some(e.into());
    }
    let text = match computed.value(&db.records[&row], row, column) {
        Some(Value::Relation(ids)) => ids
            .iter()
            .filter(|&&id| !hidden.contains(&id) && w.pages.contains_key(&id))
            .map(|&id| w.item_name(id))
            .collect::<Vec<_>>()
            .join(", "),
        Some(value) => crate::database_ui::display_value(p, value, &w.pages),
        None => String::new(),
    };
    Some(if text.is_empty() { "—".into() } else { text })
}

#[derive(Default, Clone, Copy)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    math: bool,
}

#[derive(Default)]
pub(super) struct Span {
    style: Style,
    text: String,
    link: Option<Link>,
}

impl Span {
    pub(super) fn plain(text: &str) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
}

impl Reader<'_> {
    pub(super) fn spans(&mut self, children: &[Node], bold: bool) -> Vec<Span> {
        let mut parts = Vec::new();
        self.inline(
            children,
            Style {
                bold,
                ..Style::default()
            },
            &mut parts,
        );
        parts
    }

    fn inline(&mut self, nodes: &[Node], style: Style, parts: &mut Vec<Span>) {
        for node in nodes {
            let mut style = style;
            let mut link = None;
            let text = match node {
                Node::Strong(_) | Node::Emphasis(_) | Node::Delete(_) => {
                    style.bold |= matches!(node, Node::Strong(_));
                    style.italic |= matches!(node, Node::Emphasis(_));
                    style.strike |= matches!(node, Node::Delete(_));
                    self.inline(children(node), style, parts);
                    continue;
                }
                Node::Link(_) | Node::LinkReference(_) => {
                    link = match node {
                        Node::Link(l) => Link::parse(&l.url),
                        Node::LinkReference(l) => self
                            .definitions
                            .get(l.identifier.as_str())
                            .cloned()
                            .flatten(),
                        _ => unreachable!(),
                    };
                    if let Some(id) = link.as_ref().and_then(Link::reference)
                        && self.seen.insert(id)
                    {
                        self.references.push(id);
                    }
                    node.to_string()
                }
                Node::InlineMath(_) => {
                    style.math = true;
                    self.source(node).to_owned()
                }
                Node::InlineCode(c) => {
                    style.code = true;
                    c.value.clone()
                }
                Node::Image(i) => i.alt.clone(),
                Node::ImageReference(i) => i.alt.clone(),
                Node::FootnoteReference(i) => format!("[{}]", i.identifier),
                Node::Break(_) => "\n".into(),
                Node::Text(t) => t.value.replace("\r\n", " ").replace(['\r', '\n'], " "),
                _ => node.to_string(),
            };
            parts.push(Span { style, text, link });
        }
    }
}

const CODE_PAD: f32 = 3.;

enum Decoration<'a> {
    Code,
    Link(&'a Link, String),
}

struct DecoratedSpan<'a> {
    range: Range<usize>,
    decoration: Decoration<'a>,
}

fn layout<'a>(
    w: &Workspace,
    parts: &'a [Span],
    size: f32,
) -> (LayoutJob, Source, Vec<DecoratedSpan<'a>>) {
    let mut job = LayoutJob::default();
    let mut spans = Vec::new();
    let mut source = Source::default();
    let math = parts.iter().any(|s| s.style.math);
    let mut offset = 0;
    let mut after_code = false;
    for part in parts {
        let style = part.style;
        let mut text = part.text.as_str();
        let resolved;
        let mut color = theme::palette().ink;
        let mut decoration = style.code.then_some(Decoration::Code);
        if let Some(link) = &part.link {
            if let Some(label) = link.label(w, text) {
                resolved = label;
                text = &resolved;
                decoration = Some(Decoration::Link(link, resolved.clone()));
                color = theme::palette().accent;
            } else {
                text = "Unavailable";
                color = theme::palette().muted;
            }
        }
        let start = offset;
        offset += text.chars().count();
        if math {
            // The equation shaper needs one mark per source run. Only parsed
            // math nodes are eligible. Code and escaped dollars stay literal.
            source.runs.push(Run {
                text: text.into(),
                marks: Marks {
                    code: !style.math,
                    ..Default::default()
                },
            });
        }
        if text.is_empty() {
            continue;
        }
        if let Some(decoration) = decoration {
            spans.push(DecoratedSpan {
                range: start..offset,
                decoration,
            });
        }
        // Reserve padding during layout without adding spaces to copied text.
        let mut gap = if after_code { CODE_PAD } else { 0. };
        if style.code && start > 0 && !job.text.ends_with('\n') {
            gap += CODE_PAD;
        }
        after_code = style.code;
        job.append(
            text,
            gap,
            TextFormat {
                font_id: if style.code {
                    FontId::monospace(size)
                } else if style.bold {
                    theme::bold(size)
                } else {
                    FontId::proportional(size)
                },
                color,
                italics: style.italic,
                strikethrough: if style.strike {
                    Stroke::new(1., color)
                } else {
                    Stroke::NONE
                },
                valign: Align::Center,
                line_height: Some((size * 1.40).round()),
                ..Default::default()
            },
        );
    }
    (job, source, spans)
}

pub(super) fn show(
    ui: &mut Ui,
    w: &Workspace,
    parts: &[Span],
    size: f32,
    actions: &mut Vec<Action>,
) {
    let (mut job, source, spans) = layout(w, parts, size);
    if job.text.is_empty() {
        return;
    }
    job.wrap.max_width = ui.available_width().max(1.);
    let (galley, math) = if source.runs.is_empty() {
        (ui.fonts_mut(|fonts| fonts.layout_job(job)), Arc::default())
    } else {
        crate::editor::inline_math::layout(ui, job, &source, None)
    };
    // egui's built-in background and underline start from the font's top and
    // extend by a whole line height, spilling into the next line with our
    // extra leading. Draw each wrapped fragment relative to its actual row.
    let backdrop = spans
        .iter()
        .any(|s| matches!(s.decoration, Decoration::Code))
        .then(|| ui.painter().add(Shape::Noop));
    let response = ui.add(Label::new(galley.clone()).selectable(true));
    if !ui.is_rect_visible(response.rect) {
        return;
    }
    // A justified or centered label can allocate a larger response than the
    // galley. Match the text position selected by Label::layout_in_ui.
    let origin = ui
        .layout()
        .align_size_within_rect(galley.size(), response.rect)
        .min
        .to_vec2();
    ui.painter().extend(math.iter().cloned().map(|mut s| {
        s.translate(origin);
        s
    }));
    if spans.is_empty() {
        return;
    }
    let mut fills = Vec::new();
    let mut row_start = 0;
    for (line, row) in galley.rows.iter().enumerate() {
        let end = row_start + row.glyphs.len();
        let first = spans.partition_point(|span| span.range.end <= row_start);
        for (i, span) in spans.iter().enumerate().skip(first) {
            if span.range.start >= end {
                break;
            }
            let range =
                span.range.start.saturating_sub(row_start)..span.range.end.min(end) - row_start;
            let glyphs = &row.glyphs[range];
            let Some(last) = glyphs.iter().rfind(|g| !g.chr.is_whitespace()) else {
                continue;
            };
            let mut rect = row.rect().translate(origin);
            rect.min.x += glyphs[0].pos.x;
            rect.max.x = origin.x + row.pos.x + last.max_x();
            match &span.decoration {
                Decoration::Code => {
                    let height = (size * 1.2).round().min(rect.height() - 2.);
                    let bounds = egui::Rect::from_center_size(
                        rect.center(),
                        vec2(rect.width() + CODE_PAD * 2., height),
                    );
                    fills.push(Shape::rect_filled(bounds, 4, theme::palette().line));
                }
                Decoration::Link(target, text) => {
                    let r = ui.interact(rect, response.id.with((i, line)), Sense::click());
                    let baseline = rect.top() + glyphs[0].pos.y;
                    let color =
                        theme::palette()
                            .accent
                            .gamma_multiply(if r.hovered() { 1. } else { 0.55 });
                    ui.painter().hline(
                        rect.x_range(),
                        (baseline + 3.).min(rect.bottom() - 1.),
                        Stroke::new(1., color),
                    );
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Link, ui.is_enabled(), text)
                    });
                    target.interact(r, actions);
                }
            }
        }
        row_start = end + usize::from(row.ends_with_newline);
    }
    if let Some(backdrop) = backdrop {
        ui.painter().set(backdrop, fills);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_code_follow_their_lines_without_changing_the_text() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let doc =
            parse("See [local function add(x, y)](https://example.org) and `add(first, second)`.");
        let [Part::Paragraph(parts, size)] = doc.parts.as_slice() else {
            panic!("expected a paragraph");
        };
        for width in [520., 108.] {
            let out = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                show(ui, &Workspace::default(), parts, *size, &mut Vec::new());
            });
            let mut fills = Vec::new();
            let mut lines = Vec::new();
            let mut label = None;
            for shape in &out.shapes {
                match &shape.shape {
                    Shape::Text(text) => label = Some(text),
                    Shape::Vec(shapes) => {
                        for s in shapes {
                            if let Shape::Rect(bg) = s
                                && bg.fill == theme::palette().line
                            {
                                fills.push(bg.rect);
                            }
                        }
                    }
                    Shape::LineSegment { points, .. } => lines.push(points[0].y),
                    _ => {}
                }
            }
            let label = label.unwrap();
            assert_eq!(
                label.galley.text(),
                "See local function add(x, y) and add(first, second)."
            );
            let rows = &label.galley.rows;
            let baseline = rows[0].glyphs[0].pos.y;
            for row in rows {
                assert!(row.glyphs.iter().all(|g| g.pos.y == baseline));
            }
            let wrapped = rows.len() > 1;
            assert_eq!(wrapped, width < 200.);
            assert!(fills.len() > usize::from(wrapped));
            assert!(lines.len() > usize::from(wrapped));
            for bg in fills {
                assert!(rows.iter().any(|row| {
                    let rect = row.rect().translate(label.pos.to_vec2());
                    bg.top() > rect.top()
                        && bg.bottom() < rect.bottom()
                        && (bg.center().y - rect.center().y).abs() < 0.5
                }));
            }
            for y in lines {
                assert!(rows.iter().any(|row| {
                    let rect = row.rect().translate(label.pos.to_vec2());
                    y > rect.top() + baseline && y < rect.bottom()
                }));
            }
            out.drop_without_applying_deltas();
        }
    }
}
