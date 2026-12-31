//! Read the optional HTML flavor of a native paste only in editable rich text.
//! Never navigate to URLs or request files and images referenced by markup.
use super::*;
use crate::model::TextColor;
use scraper::{ElementRef, Html, Node};

const MAX_BYTES: usize = 2 * 1024 * 1024;

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum Source {
    Wayland(usize),
    X11,
}

#[cfg(target_os = "linux")]
pub(crate) fn bind(ctx: &egui::Context, display: raw_window_handle::RawDisplayHandle) {
    use raw_window_handle::RawDisplayHandle::*;
    let source = match display {
        Wayland(d) => Source::Wayland(d.display.as_ptr() as usize),
        Xcb(_) | Xlib(_) => Source::X11,
        _ => return,
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("html-clipboard"), source));
}

#[cfg(target_os = "linux")]
fn native(ui: &Ui, text: &str) -> Option<String> {
    match ui
        .ctx()
        .data(|d| d.get_temp::<Source>(egui::Id::unique("html-clipboard")))?
    {
        Source::Wayland(display) => smithay_clipboard::html_for_paste(display, MAX_BYTES),
        Source::X11 => {
            let mut clipboard = arboard::Clipboard::new().ok()?;
            let html = clipboard.get().html().ok()?;
            // If the selection changed, keep the plain text from egui.
            (html.len() <= MAX_BYTES && clipboard.get_text().ok()?.replace("\r\n", "\n") == text)
                .then_some(html)
        }
    }
}

#[cfg(windows)]
fn native(_: &Ui, text: &str) -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let html = clipboard.get().html().ok()?;
    (html.len() <= MAX_BYTES
        && clipboard.get_text().ok()?.replace("\r\n", "\n") == text.replace("\r\n", "\n"))
    .then_some(html)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn native(_: &Ui, _: &str) -> Option<String> {
    None
}

pub(super) fn paste(ui: &Ui, editor: &mut Editor, page: &mut Page, text: &str) -> bool {
    paste_with(editor, page, text, || native(ui, text))
}

fn paste_with(
    editor: &mut Editor,
    page: &mut Page,
    text: &str,
    read: impl FnOnce() -> Option<String>,
) -> bool {
    let Some(selection) = editor.selection else {
        return false;
    };
    if page.locked
        || text.len() > MAX_BYTES
        || blocks::bookmark_url(text).is_some()
        || editor.clip.as_ref().is_some_and(|(plain, _)| plain == text)
    {
        return false;
    }
    let mut depth = 0;
    if !selection.structural() {
        let Some(((i, _), _)) = bounds(page, selection) else {
            return false;
        };
        let block = &page.blocks[i];
        if plain_text(block.kind) || !editable(block.kind) {
            return false;
        }
        depth = block.depth;
    }
    let Some(mut parts) = read().as_deref().and_then(parse) else {
        return false;
    };
    for block in &mut parts {
        block.depth = depth.saturating_add(block.depth).min(16);
    }
    let structural = parts.len() > 1 || parts[0].kind != BlockKind::Paragraph;
    editor.paste_blocks(page, parts, structural);
    editor.paste_offer = None;
    editor.desired_x = None;
    true
}

fn parse(source: &str) -> Option<Vec<Block>> {
    if source.len() > MAX_BYTES {
        return None;
    }
    let source = source.trim_matches(['\u{feff}', '\0']);
    let html = Html::parse_fragment(source);
    let mut reader = Reader::default();
    reader.element(
        html.root_element(),
        Marks::default(),
        BlockKind::Paragraph,
        0,
        0,
    )?;
    reader.flush();
    // Plain single lines inherit the destination's formatting.
    let blocks = reader.blocks;
    if blocks.is_empty()
        || (!reader.semantic
            && blocks.len() == 1
            && blocks[0].kind == BlockKind::Paragraph
            && blocks[0]
                .text
                .runs
                .iter()
                .all(|r| r.marks == Marks::default()))
    {
        return None;
    }
    Some(blocks)
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    line: Option<Block>,
    space: Option<Marks>,
    nodes: usize,
    semantic: bool,
}

impl Reader {
    fn flush(&mut self) {
        if let Some(block) = self.line.take() {
            self.blocks.push(block);
        }
        self.space = None;
    }

    fn push(&mut self, s: &str, marks: &Marks, kind: BlockKind, depth: u8) {
        if s.is_empty() {
            return;
        }
        let block = self.line.get_or_insert_with(|| {
            let mut b = Block::of(kind);
            b.depth = depth;
            b
        });
        block.text.append(RichText::with_marks(s, marks.clone()));
    }

    fn text(&mut self, s: &str, marks: &Marks, kind: BlockKind, depth: u8) {
        if matches!(kind, BlockKind::Code { .. }) {
            self.push(s, &Marks::default(), kind, depth);
            return;
        }
        // Pending whitespace belongs to the run it came from. Do not
        // extend a link or highlight into the preceding separator.
        if s.starts_with(|c: char| c.is_ascii_whitespace()) && self.space.is_none() {
            self.space = Some(marks.clone());
        }
        let mut words = s.split_ascii_whitespace();
        let Some(first) = words.next() else {
            return;
        };
        if let Some(space) = self.space.take()
            && self
                .line
                .as_ref()
                .and_then(|b| b.text.runs.last())
                .is_some_and(|r| !r.text.ends_with(['\n', '\t']))
        {
            self.push(" ", &space, kind, depth);
        }
        let mut line = first.to_owned();
        for word in words {
            line.push(' ');
            line.push_str(word);
        }
        self.push(&line, marks, kind, depth);
        if s.ends_with(|c: char| c.is_ascii_whitespace()) {
            self.space = Some(marks.clone());
        }
    }

    fn element(
        &mut self,
        el: ElementRef<'_>,
        mut marks: Marks,
        mut kind: BlockKind,
        list_level: u8,
        level: u8,
    ) -> Option<()> {
        self.nodes += 1;
        if level > 64 || self.nodes > 50_000 || self.blocks.len() > 10_000 {
            return None;
        }
        let tag = el.value().name();
        if matches!(
            tag,
            "script"
                | "style"
                | "noscript"
                | "head"
                | "meta"
                | "link"
                | "iframe"
                | "object"
                | "embed"
                | "template"
                | "svg"
                | "title"
                | "button"
        ) || el.attr("hidden").is_some()
            || el.attr("aria-hidden") == Some("true")
            || !inline_style(el, &mut marks)
        {
            return Some(());
        }
        let code = matches!(kind, BlockKind::Code { .. });
        let boundary = !code
            && matches!(
                tag,
                "p" | "div"
                    | "section"
                    | "article"
                    | "header"
                    | "footer"
                    | "main"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "li"
                    | "ul"
                    | "ol"
                    | "blockquote"
                    | "pre"
                    | "hr"
                    | "tr"
            );
        if boundary {
            self.flush();
        }
        let depth = list_level.saturating_sub(1).min(16);
        let children_level = if !code && matches!(tag, "ol" | "ul") {
            list_level + 1
        } else {
            list_level
        };
        if !code {
            match tag {
                "h1" => kind = BlockKind::Heading1,
                "h2" => kind = BlockKind::Heading2,
                "h3" | "h4" | "h5" | "h6" => kind = BlockKind::Heading3,
                "blockquote" => kind = BlockKind::Quote,
                "li" => {
                    kind = if let Some(input) = el
                        .child_elements()
                        .find(|c| c.value().name() == "input" && c.attr("type") == Some("checkbox"))
                    {
                        BlockKind::Checklist {
                            checked: input.attr("checked").is_some(),
                        }
                    } else if el
                        .parent()
                        .and_then(ElementRef::wrap)
                        .is_some_and(|p| p.value().name() == "ol")
                    {
                        BlockKind::Numbered
                    } else {
                        BlockKind::Bullet
                    };
                }
                "pre" => {
                    let language = el
                        .child_elements()
                        .find(|c| c.value().name() == "code")
                        .and_then(|c| c.attr("class"))
                        .or_else(|| el.attr("class"))
                        .and_then(|class| {
                            class
                                .split_whitespace()
                                .find_map(|token| token.strip_prefix("language-"))
                        })
                        .and_then(|name| Language::ALL.into_iter().find(|l| l.exact_match(name)))
                        .unwrap_or(Language::Auto);
                    kind = BlockKind::Code { language };
                    marks = Marks::default();
                }
                "hr" => {
                    self.blocks.push(Block::of(BlockKind::Divider));
                    return Some(());
                }
                "b" | "strong" | "th" => marks.bold = true,
                "i" | "em" => marks.italic = true,
                "u" | "ins" => marks.underline = true,
                "del" | "s" | "strike" => marks.strike = true,
                "code" | "kbd" | "samp" => marks.code = true,
                "mark" => marks.highlight = marks.highlight.or(Some(TextColor::Yellow)),
                "a" => {
                    marks.link = el
                        .attr("href")
                        .filter(|url| url.len() <= 8192)
                        .and_then(blocks::bookmark_url)
                        .map(|url| Link::Url(url.into()))
                }
                "img" => self.text(el.attr("alt").unwrap_or_default(), &marks, kind, depth),
                _ => {}
            }
            // MathML copied by many renderers includes the original TeX source.
            if tag == "math"
                && let Some(annotation) = el.descendent_elements().find(|node| {
                    node.value().name() == "annotation"
                        && node.attr("encoding") == Some("application/x-tex")
                })
            {
                let tex = annotation.text().collect::<String>();
                self.semantic = true;
                self.text(&["$", tex.trim(), "$"].concat(), &marks, kind, depth);
                return Some(());
            }
        }
        if tag == "br" || (matches!(tag, "td" | "th") && self.line.is_some()) {
            self.semantic = true;
            self.space = None;
            self.push(
                if tag == "br" { "\n" } else { "\t" },
                &Marks::default(),
                kind,
                depth,
            );
        }
        for child in el.children() {
            match child.value() {
                Node::Text(text) => self.text(text, &marks, kind, depth),
                Node::Element(_) => self.element(
                    ElementRef::wrap(child)?,
                    marks.clone(),
                    kind,
                    children_level,
                    level + 1,
                )?,
                _ => {}
            }
        }
        if boundary {
            self.flush();
        }
        Some(())
    }
}

fn inline_style(el: ElementRef<'_>, marks: &mut Marks) -> bool {
    for declaration in el.attr("style").unwrap_or_default().split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim().to_ascii_lowercase();
        let value = value.trim_end_matches("!important").trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "display" if value == "none" => return false,
            "visibility" if value == "hidden" => return false,
            "font-weight" => {
                marks.bold = matches!(value, "bold" | "bolder")
                    || value.parse::<u16>().is_ok_and(|weight| weight >= 600)
            }
            "font-style" => marks.italic = matches!(value, "italic" | "oblique"),
            "text-decoration" | "text-decoration-line" => {
                marks.underline = value.contains("underline");
                marks.strike = value.contains("line-through");
            }
            "color" => marks.color = color(value),
            "background-color" | "background" => marks.highlight = color(value),
            _ => {}
        }
    }
    true
}

pub(crate) fn color(s: &str) -> Option<TextColor> {
    use TextColor::*;
    let rgb = match s {
        "red" => return Some(Red),
        "blue" => return Some(Blue),
        "green" => return Some(Green),
        "gray" | "grey" => return Some(Gray),
        "purple" | "violet" => return Some(Purple),
        "pink" => return Some(Pink),
        "brown" => return Some(Brown),
        "yellow" => return Some(Yellow),
        "orange" => return Some(Orange),
        _ if s.starts_with('#') => Color32::from_hex(s).ok()?.to_array()[0..3]
            .try_into()
            .ok()?,
        _ => {
            let mut values = s.strip_prefix("rgb(")?.strip_suffix(')')?.split(',');
            [
                values.next()?.trim().parse::<u8>().ok()?,
                values.next()?.trim().parse().ok()?,
                values.next()?.trim().parse().ok()?,
            ]
        }
    };
    let [r, g, b] = rgb;
    // Near-neutral browser defaults should inherit the editor's contrast.
    if r.max(g).max(b) - r.min(g).min(b) < 28 {
        return None;
    }
    let hue =
        egui::ecolor::Hsva::from_rgb([r as f32 / 255., g as f32 / 255., b as f32 / 255.]).h * 360.;
    Some(match hue as u16 {
        0..=15 | 345..=360 => Red,
        16..=40 if r < 175 => Brown,
        16..=40 => Orange,
        41..=68 => Yellow,
        69..=171 => Green,
        172..=252 => Blue,
        253..=301 => Purple,
        _ => Pink,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_fragment_converts_structure_marks_and_source() {
        let content = r#"<h2>Résumé &amp; notes</h2>
            <p>Hello <a href="https://example.org/guide"><strong>world</strong></a><br><code>foo()</code></p>
            <ol><li>One<ul><li>Nested</li></ul></li><li>Two</li></ol>
            <blockquote><p>Words</p></blockquote><hr>
            <pre><code class="language-rust">fn main() {
    &lt;T&gt;
}</code></pre>"#;
        let b = parse(content).unwrap();
        assert_eq!(b.len(), 8);
        assert_eq!(b[0].kind, BlockKind::Heading2);
        assert_eq!(b[0].text.plain(), "Résumé & notes");
        assert_eq!(b[1].text.plain(), "Hello world\nfoo()");
        assert!(b[1].text.marks_at(6).link.is_none());
        let marks = b[1].text.marks_at(8);
        assert!(marks.bold);
        assert_eq!(
            marks.link,
            Some(Link::Url("https://example.org/guide".into()))
        );
        assert!(b[1].text.marks_at(14).code);
        assert_eq!(b[2].kind, BlockKind::Numbered);
        assert_eq!((b[3].kind, b[3].depth), (BlockKind::Bullet, 1));
        assert_eq!((b[4].kind, b[4].depth), (BlockKind::Numbered, 0));
        assert_eq!(b[5].kind, BlockKind::Quote);
        assert_eq!(b[6].kind, BlockKind::Divider);
        assert_eq!(
            b[7].kind,
            BlockKind::Code {
                language: Language::Rust
            }
        );
        assert_eq!(b[7].text.plain(), "fn main() {\n    <T>\n}");
    }

    #[test]
    fn inline_styles_math_and_non_content() {
        let html = r#"<style>ignored</style><script>no()</script><div hidden>hidden</div>
            <span style="display:none">ignored</span>
            <a href="javascript:void(0)">Words</a> <span style="color: rgb(255,0,0);font-weight:700;font-style:italic"><u>red</u></span>
            <img src="https://example.org/external.jpg" alt="simple text">"#;
        let b = parse(html).unwrap();
        assert_eq!(b[0].text.plain(), "Words red simple text");
        assert!(b[0].text.runs.iter().all(|r| r.marks.link.is_none()));
        let red = b[0].text.marks_at(9);
        assert!(red.bold && red.italic && red.underline);
        assert_eq!(red.color, Some(TextColor::Red));
        let math=parse(r#"<math><semantics>x<annotation encoding="application/x-tex">x^2</annotation></semantics></math>"#).unwrap();
        assert_eq!(math[0].text.plain(), "$x^2$");
    }

    #[test]
    fn rich_inline_insertion_preserves_surrounding_content_and_caret() {
        let mut page = Page::new("");
        page.blocks[0].text = RichText::from_plain("🍊AB");
        let mut editor = Editor::default();
        editor.set_point(page.blocks[0].id, 1, false);
        editor.set_point(page.blocks[0].id, 2, true);
        assert!(paste_with(&mut editor, &mut page, "test", || Some(
            "<strong>test</strong>".into()
        )));
        assert_eq!(page.blocks[0].text.plain(), "🍊testB");
        assert!(page.blocks[0].text.marks_at(2).bold);
        assert!(!page.blocks[0].text.marks_at(6).bold);
        assert_eq!(editor.selection.unwrap().focus.offset, 5);
    }

    #[test]
    fn ordinary_urls_internal_copies_and_code_keep_their_normal_paste() {
        let mut editor = Editor::default();
        let mut page = Page::new("");
        editor.focus_block(page.blocks[0].id);
        for s in [
            "<div>plain</div>",
            "<script>noop()</script>",
            "<img src='http://example.org/p'>",
        ] {
            assert!(!paste_with(&mut editor, &mut page, "plain", || Some(
                s.into()
            )));
        }
        assert!(!paste_with(
            &mut editor,
            &mut page,
            "https://example.org/",
            || unreachable!()
        ));
        editor.clip = Some(("internal".into(), page.blocks.clone()));
        assert!(!paste_with(
            &mut editor,
            &mut page,
            "internal",
            || unreachable!()
        ));
        page.blocks[0].kind = BlockKind::Code {
            language: Language::Auto,
        };
        assert!(!paste_with(
            &mut editor,
            &mut page,
            "code",
            || unreachable!()
        ));
        assert!(page.blocks[0].text.is_empty());
    }
}
