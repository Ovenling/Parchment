//! Read-only Markdown for the transcript. Parse once per message. Keep internal
//! destinations by ID so renames, moving a block and Trash affect existing links.
//! Images and HTML are inert. Only the parent handles navigation and embeds.
use super::embeds::{self, Action, Spec};
use crate::{
    model::{Id, Workspace},
    syntax::{self, Language, LanguageExt},
    theme::{self, Icon},
};
use ::markdown::{
    ParseOptions,
    mdast::{AlignKind, Node},
};
use eframe::egui::{
    self, Align, FontId, Frame, Label, Layout, RichText, Stroke, Ui, text::LayoutJob, vec2,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

mod inline;
pub(super) mod streaming;
use inline::{Link, Span};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Document {
    parts: Vec<Part>,
    references: Vec<Id>,
}

impl Document {
    pub(super) fn embeds(&self) -> impl Iterator<Item = &Spec> {
        self.parts.iter().filter_map(|part| match part {
            Part::Embed(spec) => Some(spec.as_ref()),
            _ => None,
        })
    }

    pub(super) fn references(&self) -> Vec<Id> {
        self.references.clone()
    }
}

enum Part {
    Paragraph(Vec<Span>, f32),
    Quote(Vec<Part>),
    Item(String, Vec<Part>),
    Code(String, Language, String),
    Equation(String),
    Table(Vec<Align>, Vec<Vec<Vec<Span>>>),
    Separator,
    Embed(Box<Spec>),
}

pub(super) fn parse(text: &str) -> Document {
    let plain = || Document {
        parts: vec![Part::Paragraph(vec![Span::plain(text)], 15.)],
        ..Default::default()
    };
    // Bound parse work for pasted logs and unusually large model output.
    if text.len() > 512 * 1024 {
        return plain();
    }
    let mut options = ParseOptions::gfm();
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    let Ok(root) = ::markdown::to_mdast(text, &options) else {
        return plain();
    };
    let mut reader = Reader {
        text,
        definitions: HashMap::new(),
        seen: HashSet::new(),
        references: Vec::new(),
    };
    // Definitions may appear after their references.
    let mut stack = vec![(&root, 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > 48 {
            return plain();
        }
        if let Node::Definition(d) = node {
            reader
                .definitions
                .entry(d.identifier.as_str())
                .or_insert_with(|| Link::parse(&d.url));
        }
        stack.extend(children(node).iter().rev().map(|n| (n, depth + 1)));
    }
    Document {
        parts: reader.parts(children(&root), true),
        references: reader.references,
    }
}

struct Reader<'a> {
    text: &'a str,
    definitions: HashMap<&'a str, Option<Link>>,
    seen: HashSet<Id>,
    references: Vec<Id>,
}

fn children(n: &Node) -> &[Node] {
    n.children().map_or(&[], Vec::as_slice)
}

impl Reader<'_> {
    fn source(&self, node: &Node) -> &str {
        node.position()
            .and_then(|p| self.text.get(p.start.offset..p.end.offset))
            .unwrap_or_default()
    }

    fn parts(&mut self, nodes: &[Node], top: bool) -> Vec<Part> {
        let mut out = Vec::new();
        for node in nodes {
            let part = match node {
                Node::Paragraph(p) => {
                    let source = self.source(node).trim();
                    if source.len() > 4
                        && (source.starts_with("$$") && source.ends_with("$$")
                            || source.starts_with(r"\[") && source.ends_with(r"\]"))
                    {
                        Part::Equation(source.to_owned())
                    } else {
                        Part::Paragraph(self.spans(&p.children, false), 15.)
                    }
                }
                Node::Heading(h) => {
                    let size = match h.depth {
                        1 => 22.,
                        2 => 19.,
                        3 => 17.,
                        _ => 15.,
                    };
                    Part::Paragraph(self.spans(&h.children, true), size)
                }
                Node::Blockquote(q) => Part::Quote(self.parts(&q.children, false)),
                Node::List(list) => {
                    for (index, item) in list.children.iter().enumerate() {
                        let Node::ListItem(item) = item else { continue };
                        let marker = match item.checked {
                            Some(true) => "☑".into(),
                            Some(false) => "☐".into(),
                            None if list.ordered => {
                                format!("{}.", list.start.unwrap_or(1) as usize + index)
                            }
                            None => "•".into(),
                        };
                        out.push(Part::Item(marker, self.parts(&item.children, false)));
                    }
                    continue;
                }
                Node::Table(t) => {
                    let alignment = t
                        .align
                        .iter()
                        .map(|a| match a {
                            AlignKind::Right => Align::Max,
                            AlignKind::Center => Align::Center,
                            _ => Align::Min,
                        })
                        .collect();
                    let rows = t
                        .children
                        .iter()
                        .enumerate()
                        .map(|(i, row)| {
                            children(row)
                                .iter()
                                .map(|cell| self.spans(children(cell), i == 0))
                                .collect()
                        })
                        .collect();
                    Part::Table(alignment, rows)
                }
                Node::Code(c) => {
                    let tag = c.lang.as_deref().unwrap_or("");
                    // Markdown accepts unclosed fences. Never promote a truncated
                    // example, nested quotation, or invalid request to a live card.
                    if top
                        && tag == "parchment"
                        && c.meta.is_none()
                        && closed_fence(self.source(node))
                        && let Ok(spec) = embeds::parse(&c.value)
                    {
                        Part::Embed(Box::new(spec))
                    } else {
                        let language = if tag.is_empty() {
                            Language::Auto
                        } else {
                            Language::ALL
                                .into_iter()
                                .find(|l| l.exact_match(tag))
                                .unwrap_or(Language::Plain)
                        };
                        Part::Code(tag.to_owned(), language, c.value.clone())
                    }
                }
                Node::Math(math) => Part::Equation(math.value.clone()),
                Node::ThematicBreak(_) => Part::Separator,
                Node::FootnoteDefinition(f) => Part::Item(
                    format!("[{}]", f.identifier),
                    self.parts(&f.children, false),
                ),
                Node::Html(h) => Part::Paragraph(vec![Span::plain(&h.value)], 15.),
                _ => continue,
            };
            out.push(part);
        }
        out
    }
}

fn closed_fence(source: &str) -> bool {
    let source = source.trim();
    let Some(marker @ ('`' | '~')) = source.chars().next() else {
        return false;
    };
    let count = source.chars().take_while(|&c| c == marker).count();
    source.rsplit_once('\n').is_some_and(|(_, tail)| {
        let tail = tail.trim();
        count >= 3 && tail.len() >= count && tail.chars().all(|c| c == marker)
    })
}

type Card<'a> = dyn FnMut(&mut Ui, &Spec, &mut Vec<Action>) + 'a;

pub(super) fn show(
    ui: &mut Ui,
    doc: &Document,
    w: &Workspace,
    actions: &mut Vec<Action>,
    embed: &mut Card<'_>,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 6.;
        ui.spacing_mut().interact_size.y = 20.;
        render(ui, &doc.parts, w, actions, embed);
    });
}

fn render(
    ui: &mut Ui,
    parts: &[Part],
    w: &Workspace,
    actions: &mut Vec<Action>,
    embed: &mut Card<'_>,
) {
    for (i, part) in parts.iter().enumerate() {
        ui.push_id(i, |ui| match part {
            Part::Paragraph(spans, size) => {
                if i > 0 && *size > 15. {
                    ui.add_space(4.);
                }
                inline::show(ui, w, spans, *size, actions);
            }
            Part::Quote(body) => {
                let r = Frame::new()
                    .fill(theme::palette().paper)
                    .corner_radius(5)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        render(ui, body, w, actions, embed);
                    })
                    .response
                    .rect;
                ui.painter().vline(
                    r.left() + 2.,
                    r.y_range().shrink(4.),
                    Stroke::new(2., theme::palette().accent),
                );
            }
            Part::Item(marker, body) => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.;
                    let tint = if marker == "☑" {
                        theme::palette().accent
                    } else {
                        theme::palette().muted
                    };
                    if matches!(marker.as_str(), "☑" | "☐") {
                        let icon = if marker == "☑" {
                            "square-check"
                        } else {
                            "square"
                        };
                        ui.add(theme::icon(ui, Icon::Glyph(icon), 15.).tint(tint));
                    } else {
                        ui.add(
                            Label::new(RichText::new(marker).size(15.).color(tint))
                                .truncate()
                                .selectable(false),
                        );
                    }
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width().max(1.));
                        ui.spacing_mut().item_spacing.y = 3.;
                        render(ui, body, w, actions, embed);
                    });
                });
            }
            Part::Code(tag, language, source) => code(ui, tag, *language, source),
            Part::Equation(source) => equation(ui, source),
            Part::Table(alignment, rows) => table(ui, w, alignment, rows, actions),
            Part::Separator => {
                ui.separator();
            }
            Part::Embed(spec) => embed(ui, spec, actions),
        });
    }
}

pub(super) fn code(ui: &mut Ui, tag: &str, language: Language, source: &str) {
    // Transcripts live longer than a theme. Cache only the current palette's
    // rendered colors, shared between Markdown fences and embedded code.
    type Cache = egui::cache::FramePublisher<egui::Id, Arc<LayoutJob>>;
    let key = egui::Id::unique(("chat-code", language.label(), source, theme::palette().ink));
    let job = ui
        .memory_mut(|m| m.caches.cache::<Cache>().get(&key).cloned())
        .unwrap_or_else(|| Arc::new(syntax::highlight(language, source, FontId::monospace(13.))));
    ui.memory_mut(|m| m.caches.cache::<Cache>().set(key, job.clone()));
    Frame::new()
        .fill(theme::palette().sidebar)
        .stroke(Stroke::new(1., theme::palette().line))
        .corner_radius(7)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                vec2(
                    ui.available_width(),
                    if theme::touch(ui.ctx()) { 42. } else { 28. },
                ),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if crate::dialog::touch_icon_button(ui, Icon::Copy, "Copy code", true).clicked()
                    {
                        ui.ctx().copy_text(job.text.clone());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(if tag.is_empty() { "Code" } else { tag })
                                    .font(theme::bold(12.5))
                                    .color(theme::palette().muted),
                            )
                            .truncate(),
                        );
                    });
                },
            );
            ui.add(Label::new(job).wrap().selectable(true));
        });
}

pub(super) fn equation(ui: &mut Ui, source: &str) {
    let Some((size, mut shapes)) =
        crate::widgets::inline_equation(ui, source, 18., theme::palette().ink)
    else {
        ui.add(
            Label::new(RichText::new(source).monospace())
                .wrap()
                .selectable(true),
        );
        return;
    };
    let width = ui.available_width().max(1.);
    egui::ScrollArea::horizontal()
        .min_scrolled_width(1.)
        .max_width(width)
        .show(ui, |ui| {
            let (_, rect) = ui.allocate_space(vec2(width.max(size.x + 12.), size.y + 16.));
            for shape in &mut shapes {
                shape.translate(rect.center().to_vec2() - size * 0.5);
            }
            ui.painter().extend(shapes);
        });
}

fn table(
    ui: &mut Ui,
    w: &Workspace,
    alignment: &[Align],
    rows: &[Vec<Vec<Span>>],
    actions: &mut Vec<Action>,
) {
    if alignment.is_empty() {
        return;
    }
    let width = ui.available_width().max(1.);
    let gap = 10.;
    let col = ((width + gap) / alignment.len() as f32 - gap).clamp(78., 260.);
    egui::ScrollArea::horizontal()
        .min_scrolled_width(1.)
        .max_width(width)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 5.);
            for (i, row) in rows.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    for (j, align) in alignment.iter().enumerate() {
                        ui.allocate_ui_with_layout(vec2(col, 0.), Layout::top_down(*align), |ui| {
                            ui.set_width(col);
                            if let Some(cell) = row.get(j) {
                                inline::show(ui, w, cell, 14., actions);
                            }
                        });
                    }
                });
                if i == 0 {
                    ui.separator();
                }
            }
        });
}
