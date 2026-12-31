//! Local GFM interchange. Parsing a note must never fetch a resource, open a
//! linked file, run HTML, or create a new owner for an existing child page.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use markdown::{ParseOptions, mdast::Node};

use crate::{
    bookmarks::bookmark_url,
    model::{
        Attachment, Block, BlockKind, CalloutTone, Id, Link, Marks, Page, RichText, TextColor,
        Workspace, new_id,
    },
    syntax::{Language, LanguageExt},
    widgets::{Kind, QrRender, Widget},
};

#[cfg(test)]
mod tests;
mod write;
pub(crate) use write::{export, inline_source};

const MAX_TABLE_CELLS: usize = 100_000;
const MAX_DOCUMENT: usize = 32 * 1024 * 1024;
const EMBED_TITLE: &str = "Embed page";

/// Leading H1 is the page title. Without it, keep all content and use the stem.
pub(crate) fn import(text: &str, fallback_title: &str) -> Result<Page> {
    ensure!(
        text.len() <= MAX_DOCUMENT,
        "Markdown files must be 32 MiB or smaller"
    );
    ensure!(!text.contains('\0'), "This file contains binary data");
    let root = markdown::to_mdast(text.trim_start_matches('\u{feff}'), &ParseOptions::gfm())
        .map_err(|e| anyhow::anyhow!("Invalid Markdown. {e}"))?;
    let mut reader = Reader::default();
    reader.collect(&root, 0)?;
    ensure!(
        reader.expansion(&root, 0) <= MAX_DOCUMENT,
        "Expanded Markdown references exceed 32 MiB"
    );
    let mut nodes = children(&root);
    let mut page = Page::new(fallback_title);
    if let [Node::Heading(first), rest @ ..] = nodes
        && first.depth == 1
    {
        let title = reader.rich(&first.children).plain();
        if !title.trim().is_empty() {
            page.title = title.trim().replace('\n', " ");
            nodes = rest;
        }
    }
    let mut blocks = Vec::new();
    reader.flow(nodes, 0, &mut blocks)?;
    if !reader.notes.is_empty() {
        let mut block = Block::of(BlockKind::Widget(Kind::Footnotes));
        if let Some(Widget::Footnotes(section)) = block.widget.as_mut().map(Arc::make_mut) {
            section.notes = reader.notes.into_values().collect();
        }
        blocks.push(block);
    }
    if !blocks.is_empty() {
        page.blocks = blocks;
    }
    Ok(page)
}

/// Inline source never changes the block's identity, nesting, or structural kind.
/// Sentinels prevent leading list/heading markers and HTML from creating blocks.
pub(crate) fn parse_inline(source: &str, notes: &[Id]) -> Option<RichText> {
    if source.len() > MAX_DOCUMENT || source.contains('\0') {
        return None;
    }
    let mut line = format!("x {} x", source.replace('\n', "<br />"));
    for n in 1..=notes.len() {
        line.push_str(&format!("\n\n[^{n}]: note"));
    }
    let root = markdown::to_mdast(&line, &ParseOptions::gfm()).ok()?;
    let Node::Paragraph(p) = children(&root).first()? else {
        return None;
    };
    let mut reader = Reader::default();
    reader.collect(&root, 0).ok()?;
    if reader.expansion(&root, 0) > MAX_DOCUMENT {
        return None;
    }
    for (key, (id, _)) in &mut reader.notes {
        *id = *notes.get(key.parse::<usize>().ok()?.checked_sub(1)?)?;
    }
    let text = reader.rich(&p.children);
    Some(text.slice(2..text.len().checked_sub(2)?))
}

/// A restricted HTML span is portable in Markdown. Never execute CSS or markup.
pub(crate) fn span_colors(tag: &str) -> Option<(Option<TextColor>, Option<TextColor>)> {
    let attr = tag
        .strip_prefix("<span ")?
        .strip_suffix('>')?
        .trim()
        .strip_prefix("style=")?;
    let css = attr
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| attr.strip_prefix('\'')?.strip_suffix('\''))?;
    let mut fg = None;
    let mut bg = None;
    for part in css.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (k, v) = part.split_once(':')?;
        let color = crate::editor::html::color(&v.trim().to_ascii_lowercase())?;
        match k.trim() {
            "color" => fg = Some(color),
            "background" | "background-color" => bg = Some(color),
            _ => return None,
        }
    }
    (fg.is_some() || bg.is_some()).then_some((fg, bg))
}

#[derive(Default)]
struct Reader<'a> {
    definitions: BTreeMap<&'a str, &'a str>,
    notes: BTreeMap<&'a str, (Id, String)>,
}

fn children(node: &Node) -> &[Node] {
    node.children().map_or(&[], Vec::as_slice)
}

fn link(url: &str) -> Option<Link> {
    if let Some(id) = url.strip_prefix("parchment://database/") {
        return Id::parse_str(id).ok().map(Link::Database);
    }
    if let Some(id) = url.strip_prefix("parchment://page/") {
        return Id::parse_str(id).ok().map(Link::Page);
    }
    if let Some(id) = url.strip_prefix("parchment://block/") {
        return Id::parse_str(id).ok().map(Link::Block);
    }
    bookmark_url(url).map(|_| Link::Url(url.into()))
}

pub(crate) fn embed_url(page: Id, ids: &[Id]) -> String {
    use std::fmt::Write;
    let mut url = format!("parchment://page/{page}");
    for (index, block) in ids.iter().enumerate() {
        url.push_str(if index == 0 { "?blocks=" } else { "," });
        let _ = write!(url, "{block}");
    }
    url
}

// A malformed selector must not turn a partial embed into a whole-page embed.
pub(crate) fn page_embed(url: &str) -> Option<Block> {
    let (page, selected) = match url.split_once("?blocks=") {
        None => (url, Vec::new()),
        Some((page, ids)) => (
            page,
            ids.split(',')
                .map(Id::parse_str)
                .collect::<Result<Vec<_>, _>>()
                .ok()?,
        ),
    };
    let Link::Page(id) = link(page)? else {
        return None;
    };
    let mut block = Block::of(BlockKind::PageEmbed { page: Some(id) });
    block.embedded_blocks = selected;
    Some(block)
}

impl<'a> Reader<'a> {
    // One large reference definition can be used many times. Count the URLs
    // carried by the resulting runs before cloning or decoding any of them.
    fn expansion(&self, node: &Node, inherited: usize) -> usize {
        let target = match node {
            Node::Link(l) => l.url.len(),
            Node::LinkReference(l) => self
                .definitions
                .get(l.identifier.as_str())
                .map_or(0, |url| url.len()),
            Node::Image(_) | Node::ImageReference(_) => {
                return self.image(node).map_or(0, |(_, url, _)| url.len());
            }
            _ => inherited,
        };
        children(node).iter().fold(target, |cost, child| {
            cost.saturating_add(self.expansion(child, target))
        })
    }

    // Definitions can follow their references and can sit inside containers.
    fn collect(&mut self, node: &'a Node, level: usize) -> Result<()> {
        ensure!(level <= 96, "Markdown nesting exceeds 96 levels");
        match node {
            Node::Definition(d) => {
                self.definitions.entry(&d.identifier).or_insert(&d.url);
            }
            Node::FootnoteDefinition(d) => {
                self.notes.entry(&d.identifier).or_insert_with(|| {
                    (
                        new_id(),
                        d.children
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("\n\n"),
                    )
                });
            }
            _ => {}
        }
        for child in children(node) {
            self.collect(child, level + 1)?;
        }
        Ok(())
    }

    fn image<'b>(&'b self, node: &'b Node) -> Option<(&'b str, &'b str, Option<&'b str>)> {
        match node {
            Node::Image(i) => Some((&i.alt, &i.url, i.title.as_deref())),
            Node::ImageReference(i) => {
                Some((&i.alt, self.definitions.get(i.identifier.as_str())?, None))
            }
            _ => None,
        }
    }

    fn rich(&self, nodes: &[Node]) -> RichText {
        let mut rich = RichText::default();
        self.inline(nodes, Marks::default(), &mut rich);
        rich
    }

    fn inline(&self, nodes: &[Node], mut parent: Marks, rich: &mut RichText) {
        let mut colors = Vec::new();
        for node in nodes {
            let mut marks = parent.clone();
            let text = match node {
                Node::Strong(_) => {
                    marks.bold = true;
                    self.inline(children(node), marks, rich);
                    continue;
                }
                Node::Emphasis(_) => {
                    marks.italic = true;
                    self.inline(children(node), marks, rich);
                    continue;
                }
                Node::Delete(_) => {
                    marks.strike = true;
                    self.inline(children(node), marks, rich);
                    continue;
                }
                Node::Link(_) | Node::LinkReference(_) => {
                    let url = match node {
                        Node::Link(l) => &l.url,
                        Node::LinkReference(l) => self
                            .definitions
                            .get(l.identifier.as_str())
                            .copied()
                            .unwrap_or(""),
                        _ => unreachable!(),
                    };
                    marks.link = link(url);
                    let plain = marks.link.is_none();
                    self.inline(children(node), marks, rich);
                    if plain && !url.is_empty() {
                        rich.append(RichText::with_marks(format!(" ({url})"), parent.clone()));
                    }
                    continue;
                }
                Node::InlineCode(code) => {
                    marks.code = true;
                    code.value.clone()
                }
                Node::Break(_) => "\n".to_owned(),
                Node::Html(tag) if tag.value.starts_with("<span ") => {
                    if let Some((fg, bg)) = span_colors(&tag.value) {
                        colors.push(Some((parent.color, parent.highlight)));
                        parent.color = fg.or(parent.color);
                        parent.highlight = bg.or(parent.highlight);
                        continue;
                    }
                    colors.push(None);
                    tag.value.clone()
                }
                Node::Html(tag) if tag.value == "</span>" => {
                    if let Some(Some((fg, bg))) = colors.pop() {
                        parent.color = fg;
                        parent.highlight = bg;
                        continue;
                    }
                    tag.value.clone()
                }
                Node::Html(tag) => match tag.value.as_str() {
                    "<strong>" | "</strong>" | "<b>" | "</b>" => {
                        parent.bold = !tag.value.starts_with("</");
                        continue;
                    }
                    "<em>" | "</em>" | "<i>" | "</i>" => {
                        parent.italic = !tag.value.starts_with("</");
                        continue;
                    }
                    "<s>" | "</s>" | "<del>" | "</del>" => {
                        parent.strike = !tag.value.starts_with("</");
                        continue;
                    }
                    "<u>" | "</u>" => {
                        parent.underline = tag.value == "<u>";
                        continue;
                    }
                    "<mark>" | "</mark>" => {
                        parent.highlight = (tag.value == "<mark>").then_some(TextColor::Yellow);
                        continue;
                    }
                    "<br>" | "<br/>" | "<br />" => "\n".into(),
                    _ => tag.value.clone(),
                },
                Node::FootnoteReference(note) => {
                    marks.footnote = self.notes.get(note.identifier.as_str()).map(|(id, _)| *id);
                    "¹".into()
                }
                Node::Image(_) | Node::ImageReference(_) => {
                    let Some((alt, url, _)) = self.image(node) else {
                        continue;
                    };
                    marks.link = link(url);
                    if marks.link.is_none() && !url.starts_with("data:") {
                        format!("{alt} ({url})")
                    } else if alt.is_empty() {
                        "Image".into()
                    } else {
                        alt.into()
                    }
                }
                _ => node.to_string(),
            };
            rich.append(RichText::with_marks(text, marks));
        }
    }

    fn flow(&self, nodes: &[Node], depth: u8, out: &mut Vec<Block>) -> Result<()> {
        for node in nodes {
            let mut block = match node {
                Node::Definition(_) | Node::FootnoteDefinition(_) => continue,
                Node::Paragraph(p) => {
                    if let [Node::Link(reference)] = &p.children[..]
                        && reference.title.as_deref() == Some(EMBED_TITLE)
                        && let Some(embed) = page_embed(&reference.url)
                    {
                        embed
                    } else if let [image] = &p.children[..]
                        && let Some((alt, url, name)) = self.image(image)
                        && let Some(file) = data_image(url, name)?
                    {
                        let mut block = Block::of(BlockKind::Image { width: None });
                        block.text = RichText::from_plain(alt);
                        block.attachment = Some(Arc::new(file));
                        block
                    } else {
                        let mut block = Block::of(BlockKind::Paragraph);
                        block.text = self.rich(&p.children);
                        block
                    }
                }
                Node::Heading(h) => {
                    let mut block = Block::of(match h.depth {
                        1 => BlockKind::Heading1,
                        2 => BlockKind::Heading2,
                        _ => BlockKind::Heading3,
                    });
                    block.text = self.rich(&h.children);
                    block
                }
                Node::List(list) => {
                    for child in &list.children {
                        let Node::ListItem(item) = child else {
                            continue;
                        };
                        let mut block = Block::of(match item.checked {
                            Some(checked) => BlockKind::Checklist { checked },
                            None if list.ordered => BlockKind::Numbered,
                            _ => BlockKind::Bullet,
                        });
                        block.depth = depth;
                        let mut rest = item.children.as_slice();
                        if let [Node::Paragraph(p), tail @ ..] = rest {
                            block.text = self.rich(&p.children);
                            rest = tail;
                        }
                        out.push(block);
                        self.flow(rest, depth + 1, out)?;
                    }
                    continue;
                }
                Node::Blockquote(q) => {
                    let start = out.len();
                    self.flow(&q.children, depth, out)?;
                    let mut inside_callout = false;
                    for (i, block) in out[start..].iter_mut().enumerate() {
                        if inside_callout {
                            block.depth = block.depth.saturating_add(1);
                        } else if block.kind == BlockKind::Paragraph {
                            block.kind = BlockKind::Quote;
                            if i == 0 {
                                callout(block);
                                inside_callout = matches!(block.kind, BlockKind::Callout { .. });
                            }
                        }
                    }
                    continue;
                }
                Node::Code(code) => {
                    let language = code.lang.as_deref().map_or(Language::Auto, |lang| {
                        let full = code.meta.as_ref().map(|meta| format!("{lang} {meta}"));
                        Language::ALL
                            .into_iter()
                            .find(|l| {
                                full.as_ref()
                                    .is_some_and(|name| l.label().eq_ignore_ascii_case(name))
                            })
                            .or_else(|| Language::ALL.into_iter().find(|l| l.exact_match(lang)))
                            .unwrap_or(Language::Plain)
                    });
                    let mut block = Block::of(BlockKind::Code { language });
                    block.text = RichText::from_plain(code.value.as_str());
                    block
                }
                Node::ThematicBreak(_) => Block::of(BlockKind::Divider),
                Node::Table(t) => {
                    let width = t
                        .children
                        .iter()
                        .map(|r| children(r).len())
                        .max()
                        .unwrap_or(0);
                    ensure!(
                        width.saturating_mul(t.children.len()) <= MAX_TABLE_CELLS,
                        "Table exceeds 100,000 cells"
                    );
                    let rows = t
                        .children
                        .iter()
                        .map(|r| {
                            children(r)
                                .iter()
                                .map(|c| self.rich(children(c)).plain())
                                .collect()
                        })
                        .collect();
                    let mut block = Block::of(BlockKind::Widget(Kind::Table));
                    if let Some(Widget::Table(table)) = block.widget.as_mut().map(Arc::make_mut) {
                        table.replace_text_rows(rows);
                    }
                    block
                }
                _ => {
                    let mut block = Block::of(BlockKind::Paragraph);
                    block.text = RichText::from_plain(node.to_string());
                    block
                }
            };
            block.depth = depth;
            out.push(block);
        }
        Ok(())
    }
}

fn callout(block: &mut Block) {
    let plain = block.text.plain();
    let (head, rest) = plain.split_once('\n').unwrap_or((&plain, ""));
    let tone = match head.trim().to_ascii_uppercase().as_str() {
        "[!TIP]" => CalloutTone::Tip,
        "[!WARNING]" | "[!CAUTION]" => CalloutTone::Warning,
        "[!NOTE]" | "[!IMPORTANT]" => CalloutTone::Note,
        _ => return,
    };
    block.kind = BlockKind::Callout { tone };
    block.text = block
        .text
        .slice(plain.chars().count() - rest.chars().count()..block.text.len());
}

fn data_image(url: &str, title: Option<&str>) -> Result<Option<Attachment>> {
    let Some((prefix, data)) = url.split_once(',') else {
        return Ok(None);
    };
    let extension = match prefix {
        "data:image/png;base64" => "png",
        "data:image/jpeg;base64" => "jpg",
        "data:image/webp;base64" => "webp",
        "data:image/gif;base64" => "gif",
        _ => return Ok(None),
    };
    let bytes = STANDARD
        .decode(data)
        .context("Invalid embedded image encoding")?;
    crate::gallery_media::validate("image", &bytes).context("Invalid embedded image")?;
    let name = title
        .and_then(|s| s.rsplit(['/', '\\']).next())
        .filter(|s| {
            !matches!(*s, "" | "." | "..") && s.len() <= 255 && !s.chars().any(char::is_control)
        })
        .map_or_else(|| format!("image.{extension}"), str::to_owned);
    Ok(Some(Attachment {
        name,
        bytes: bytes.into(),
    }))
}
