//! Expand shortcuts at the caret only. Clipboard and programmatic edits keep
//! their own insertion paths, including the URL-to-bookmark offer.
use super::*;

fn fence_or_rule(token: &str) -> Option<BlockKind> {
    if matches!(token, "---" | "***" | "___") {
        return Some(BlockKind::Divider);
    }
    let lang = token
        .strip_prefix("```")
        .or_else(|| token.strip_prefix("~~~"))?;
    let language = if lang.is_empty() {
        Language::Auto
    } else {
        Language::ALL.into_iter().find(|l| l.exact_match(lang))?
    };
    Some(BlockKind::Code { language })
}

fn prefix(kind: BlockKind, token: &str) -> Option<BlockKind> {
    // "- [ ] " and "> [!TIP] " have already expanded the first token.
    if matches!(kind, BlockKind::Paragraph | BlockKind::Bullet) {
        match token {
            "[]" | "[ ]" => return Some(BlockKind::Checklist { checked: false }),
            "[x]" | "[X]" => return Some(BlockKind::Checklist { checked: true }),
            _ => {}
        }
    }
    if matches!(kind, BlockKind::Paragraph | BlockKind::Quote) {
        let tone = match token.to_ascii_lowercase().as_str() {
            "[!note]" => Some(CalloutTone::Note),
            "[!tip]" => Some(CalloutTone::Tip),
            "[!warning]" => Some(CalloutTone::Warning),
            _ => None,
        };
        if let Some(tone) = tone {
            return Some(BlockKind::Callout { tone });
        }
    }
    if let BlockKind::Toggle { collapsed } = kind {
        let level = match token {
            "#" => HeadingLevel::One,
            "##" => HeadingLevel::Two,
            "###" => HeadingLevel::Three,
            _ => return None,
        };
        return Some(BlockKind::ToggleHeading { level, collapsed });
    }
    if kind != BlockKind::Paragraph {
        return None;
    }
    Some(match token {
        "#" => BlockKind::Heading1,
        "##" => BlockKind::Heading2,
        "###" => BlockKind::Heading3,
        "-" | "+" | "*" => BlockKind::Bullet,
        "1." | "1)" => BlockKind::Numbered,
        ">" => BlockKind::Quote,
        ">>" => BlockKind::Toggle { collapsed: false },
        _ => return None,
    })
}

/// A source draft belongs to exactly one text block. Leave child blocks,
/// IDs, indentation and non-text metadata in the existing page model.
pub(super) struct Source {
    pub(super) id: Id,
    original: RichText,
    last: RichText,
    text: String,
    notes: Vec<Id>,
    entering: bool,
}

impl Source {
    pub(super) fn new(block: &Block) -> Self {
        let (text, notes) = crate::markdown_io::inline_source(&block.text);
        Self {
            id: block.id,
            original: block.text.clone(),
            last: block.text.clone(),
            text,
            notes,
            entering: true,
        }
    }

    pub(super) fn matches(&self, block: &Block) -> bool {
        self.id == block.id
            && self.last == block.text
            && editable(block.kind)
            && !plain_text(block.kind)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, block: &mut Block) -> bool {
        let id = ui.make_persistent_id(("markdown-source", self.id));
        if self.entering {
            self.entering = false;
            ui.memory_mut(|m| m.request_focus(id));
        }
        let focused = ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id));
        let cancel = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let accept = focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let field = ui
            .add(
                egui::TextEdit::multiline(&mut self.text)
                    .id(id)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(1)
                    .desired_width(f32::INFINITY),
            )
            .accessible_name("Block Markdown");
        if cancel {
            block.text = self.original.clone();
        } else if field.changed() {
            if let Some(parsed) = crate::markdown_io::parse_inline(&self.text, &self.notes) {
                self.last = parsed.clone();
                block.text = parsed;
            } else {
                self.text = crate::markdown_io::inline_source(&self.last).0;
            }
        }
        if cancel || accept || !field.has_focus() {
            field.surrender_focus();
            ui.ctx().request_repaint();
            return false;
        }
        true
    }
}

enum Style {
    Emphasis {
        bold: bool,
        italic: bool,
    },
    Strike,
    Code,
    Link(String),
    Colors(
        Option<crate::model::TextColor>,
        Option<crate::model::TextColor>,
    ),
}

impl Style {
    fn apply(&self, marks: &mut Marks) {
        match self {
            Self::Emphasis { bold, italic } => {
                marks.bold |= *bold;
                marks.italic |= *italic;
            }
            Self::Colors(fg, bg) => {
                marks.color = fg.or(marks.color);
                marks.highlight = bg.or(marks.highlight);
            }
            Self::Strike => marks.strike = true,
            Self::Code => marks.code = true,
            Self::Link(url) => marks.link = Some(Link::Url(url.clone())),
        }
    }
}

fn opening_boundary(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || "([{\"'“‘«—".contains(c))
}

/// Returns the literal text before the shortcut and the span inside its
/// delimiters. Both are slices of the current line, not byte offsets in a run.
fn inline(line: &str) -> Option<(&str, &str, Style)> {
    let (before, body, style) = if let Some(span) = line.strip_suffix("</span>") {
        let start = span.rfind("<span ")?;
        let (before, content) = span.split_at(start);
        let end = content.find('>')? + 1;
        let (fg, bg) = crate::markdown_io::span_colors(&content[..end])?;
        (before, &content[end..], Style::Colors(fg, bg))
    } else if let Some(link) = line.strip_suffix(')') {
        let (label, address) = link.rsplit_once("](")?;
        let (before, body) = label.rsplit_once('[')?;
        // A URL such as …/Topic_(name) is unfinished at its first closing ')'.
        if address.matches('(').count() != address.matches(')').count() || address.trim() != address
        {
            return None;
        }
        let url = crate::bookmarks::bookmark_url(address)?;
        (before, body, Style::Link(url.into()))
    } else {
        let ch = line.chars().next_back()?;
        let count = line.chars().rev().take_while(|c| *c == ch).count();
        let style = match (ch, count) {
            ('*' | '_', 1..=3) => Style::Emphasis {
                bold: count >= 2,
                italic: count != 2,
            },
            ('~', 2) => Style::Strike,
            ('`', 1) => Style::Code,
            _ => return None,
        };
        // All marker characters above are single-byte ASCII.
        let (rest, marker) = line.split_at(line.len() - count);
        let (before, body) = rest.rsplit_once(marker)?;
        if body.starts_with(ch) || body.ends_with('\\') {
            return None;
        }
        (before, body, style)
    };
    if !opening_boundary(before)
        || body.is_empty()
        || body.trim() != body
        || before
            .rsplit(char::is_whitespace)
            .next()
            .is_some_and(|token| token.contains("://"))
        || !before.matches('`').count().is_multiple_of(2)
    {
        return None;
    }
    Some((before, body, style))
}

impl Editor {
    /// The caller uses a true result to start a separate undo step.
    pub(super) fn typed_text(&mut self, page: &mut Page, text: &str) -> bool {
        // Process batched key events in order, without reinterpreting long
        // IME commits, selections, or a code block's literal characters.
        if text.len() > 1024
            || text.contains(['\n', '\r'])
            || !self.selection.is_some_and(|s| {
                s.scope == SelectionScope::Text
                    && s.anchor == s.focus
                    && index(page, s.focus.block).is_some_and(|i| {
                        let kind = page.blocks[i].kind;
                        editable(kind) && !plain_text(kind)
                    })
            })
        {
            self.insert_text(page, text);
            return false;
        }
        let mut changed = false;
        for part in text.split_inclusive([' ', '*', '_', '~', '`', ')', '>']) {
            self.insert_text(page, part);
            if part.ends_with(' ') {
                changed |= self.markdown_block(page, false);
            } else if part.ends_with(['*', '_', '~', '`', ')', '>']) {
                changed |= self.markdown_inline(page);
            }
        }
        changed
    }

    pub(super) fn markdown_enter(&mut self, page: &mut Page) -> bool {
        self.markdown_block(page, true)
    }

    fn markdown_block(&mut self, page: &mut Page, enter: bool) -> bool {
        let Some(s) = self.selection else {
            return false;
        };
        let at = s.focus.offset;
        if s.anchor != s.focus || s.scope != SelectionScope::Text || at == 0 || at > 80 {
            return false;
        }
        let Some(i) = index(page, s.focus.block) else {
            return false;
        };
        let block = &mut page.blocks[i];
        if !editable(block.kind) || plain_text(block.kind) {
            return false;
        }
        let head = block.text.slice(0..at);
        if head
            .runs
            .iter()
            .any(|run| run.marks.code || run.marks.link.is_some())
        {
            return false;
        }
        let head = head.plain();
        let token = if enter {
            head.as_str()
        } else {
            head.strip_suffix(' ').unwrap_or(&head)
        };
        let whole = block.kind == BlockKind::Paragraph && at == block.text.len();
        let kind = if enter {
            None
        } else {
            prefix(block.kind, token)
        }
        .or_else(|| whole.then(|| fence_or_rule(token)).flatten());
        let Some(kind) = kind else { return false };
        block.kind = kind;
        block.text.replace(0..at, RichText::default());
        if kind == BlockKind::Divider {
            self.exit_block(page, i);
        } else {
            self.set_point(block.id, 0, false);
        }
        true
    }

    fn markdown_inline(&mut self, page: &mut Page) -> bool {
        let Some(s) = self.selection else {
            return false;
        };
        let Some(i) = index(page, s.focus.block) else {
            return false;
        };
        let block = &mut page.blocks[i];
        if !editable(block.kind) || plain_text(block.kind) {
            return false;
        }
        let at = s.focus.offset;
        let prefix = block.text.slice(0..at).plain();
        let line = prefix.rsplit('\n').next().unwrap_or_default();
        // The last keystroke can be the opening marker. Look right only
        // for an exact closing run, so a single * cannot eat half of **.
        let mut finish = at;
        let mut opening = false;
        let completed;
        let (line, before, body, style) = if let Some((before, body, style)) = inline(line) {
            (line, before, body, style)
        } else {
            let Some(ch @ ('*' | '_' | '~' | '`')) = line.chars().next_back() else {
                return false;
            };
            let before = line.trim_end_matches(ch);
            let marker = &line[before.len()..];
            if !opening_boundary(before) || marker.len() > 3 || at >= block.text.len() {
                return false;
            }
            let suffix = block.text.slice(at..block.text.len()).plain();
            let rest = suffix.split('\n').next().unwrap_or_default();
            let Some((body, after)) = rest.split_once(marker) else {
                return false;
            };
            if body.ends_with(ch) || after.starts_with(ch) || body.starts_with(ch) {
                return false;
            }
            completed = format!("{line}{body}{marker}");
            let Some((left, inside, style)) = inline(&completed) else {
                return false;
            };
            if left != before || inside != body {
                return false;
            }
            opening = true;
            finish += body.chars().count() + marker.len();
            (completed.as_str(), left, inside, style)
        };
        let start = finish - line[before.len()..].chars().count();
        let open = match style {
            Style::Link(_) => 1,
            Style::Colors(..) => {
                line[before.len()..]
                    .split_once('>')
                    .unwrap()
                    .0
                    .chars()
                    .count()
                    + 1
            }
            _ => (line.len() - before.len() - body.len()) / 2,
        };
        let body_start = start + open;
        let body_len = body.chars().count();
        let end = body_start + body_len;
        let protected = |text: &RichText| {
            text.runs
                .iter()
                .any(|run| run.marks.code || run.marks.link.is_some())
        };
        if protected(&block.text.slice(start..body_start))
            || protected(&block.text.slice(end..finish))
        {
            return false;
        }
        let mut span = block.text.slice(body_start..end);
        for run in &mut span.runs {
            if run.marks.footnote.is_none() {
                style.apply(&mut run.marks);
            }
        }
        let outside = self.typing.take();
        block.text.replace(start..finish, span);
        self.set_point(
            block.id,
            if opening { start } else { start + body_len },
            false,
        );
        self.typing = outside;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typing() -> (Editor, Page) {
        let page = Page::new("Markdown");
        let mut editor = Editor::default();
        editor.focus_block(page.blocks[0].id);
        (editor, page)
    }

    #[test]
    fn completing_opening_marker_formats_only_matching_run() {
        let (mut editor, mut page) = typing();
        editor.typed_text(&mut page, "前 test** next");
        editor.set_point(page.blocks[0].id, 2, false);
        assert!(!editor.typed_text(&mut page, "*"));
        assert!(editor.typed_text(&mut page, "*"));
        assert_eq!(page.blocks[0].text.plain(), "前 test next");
        assert_eq!(editor.selection.unwrap().focus.offset, 2);
        assert!(
            page.blocks[0]
                .text
                .runs
                .iter()
                .any(|r| r.text == "test" && r.marks.bold)
        );
        assert!(!page.blocks[0].text.runs.last().unwrap().marks.bold);
    }

    #[test]
    fn typed_colors_preserve_text_and_background() {
        let (mut editor, mut page) = typing();
        assert!(editor.typed_text(
            &mut page,
            r#"<span style="color: red; background-color: blue">Hi</span>"#
        ));
        let r = &page.blocks[0].text.runs[0];
        assert_eq!(r.text, "Hi");
        assert_eq!(r.marks.color, Some(crate::model::TextColor::Red));
        assert_eq!(r.marks.highlight, Some(crate::model::TextColor::Blue));
    }

    #[test]
    fn space_expands_block_prefixes_only_at_block_start() {
        for (source, kind) in [
            ("# ", BlockKind::Heading1),
            ("## ", BlockKind::Heading2),
            ("### ", BlockKind::Heading3),
            ("+ ", BlockKind::Bullet),
            ("* ", BlockKind::Bullet),
            ("1. ", BlockKind::Numbered),
            ("1) ", BlockKind::Numbered),
            ("- [ ] ", BlockKind::Checklist { checked: false }),
            ("- [x] ", BlockKind::Checklist { checked: true }),
            ("> ", BlockKind::Quote),
            (
                "> [!TIP] ",
                BlockKind::Callout {
                    tone: CalloutTone::Tip,
                },
            ),
            (
                "[!note] ",
                BlockKind::Callout {
                    tone: CalloutTone::Note,
                },
            ),
            (
                ">> ## ",
                BlockKind::ToggleHeading {
                    level: HeadingLevel::Two,
                    collapsed: false,
                },
            ),
        ] {
            let (mut editor, mut page) = typing();
            let id = page.blocks[0].id;
            page.blocks[0].depth = 2;
            for c in source.chars() {
                editor.typed_text(&mut page, &c.to_string());
            }
            assert_eq!(page.blocks[0].kind, kind, "{source}");
            assert_eq!(page.blocks[0].depth, 2);
            assert!(page.blocks[0].text.is_empty());
            assert_eq!(
                editor.selection.unwrap().focus,
                Point {
                    block: id,
                    offset: 0
                }
            );
            editor.typed_text(&mut page, "Čaj - # ");
            assert_eq!(page.blocks[0].text.plain(), "Čaj - # ");
        }
    }

    #[test]
    fn code_fences_and_dividers_leave_a_writable_caret() {
        for (marker, language) in [
            ("```", Language::Auto),
            ("```rust", Language::Rust),
            ("~~~js", Language::JavaScript),
        ] {
            let (mut editor, mut page) = typing();
            editor.typed_text(&mut page, marker);
            assert!(editor.markdown_enter(&mut page));
            assert_eq!(page.blocks[0].kind, BlockKind::Code { language });
            assert!(!editor.typed_text(&mut page, "**literal** # "));
            assert_eq!(page.blocks[0].text.plain(), "**literal** # ");
        }
        let (mut editor, mut page) = typing();
        editor.typed_text(&mut page, "---");
        assert!(editor.markdown_enter(&mut page));
        assert_eq!(page.blocks[0].kind, BlockKind::Divider);
        assert_eq!(page.blocks.len(), 2);
        editor.typed_text(&mut page, "Next");
        assert_eq!(page.blocks[1].text.plain(), "Next");
    }

    #[test]
    fn inline_styles_keep_unicode_offsets_and_leave_following_typing_plain() {
        let (mut editor, mut page) = typing();
        let mut text = RichText::from_plain("Привет ");
        text.append(RichText::with_marks(
            "後",
            Marks {
                italic: true,
                ..Default::default()
            },
        ));
        page.blocks[0].text = text;
        editor.set_point(page.blocks[0].id, 7, false);
        assert!(editor.typed_text(&mut page, "**чай🍵** _café_ ~~x~~ `*code*`!"));
        let body = &page.blocks[0].text;
        assert_eq!(body.plain(), "Привет чай🍵 café x *code*!後");
        assert_eq!(editor.selection.unwrap().focus.offset, body.len() - 1);
        assert!(body.runs.iter().any(|r| r.text == "чай🍵" && r.marks.bold));
        assert!(body.runs.iter().any(|r| r.text == "café" && r.marks.italic));
        assert!(body.runs.iter().any(|r| r.text == "x" && r.marks.strike));
        assert!(
            body.runs
                .iter()
                .any(|r| r.text == "*code*" && r.marks.code && !r.marks.italic)
        );
        assert_eq!(body.marks_at(body.len() - 1), Marks::default());
        assert!(body.marks_at(body.len()).italic);
    }

    #[test]
    fn links_preserve_label_marks_and_validate_urls() {
        let (mut editor, mut page) = typing();
        let url = "https://example.org/Tea_(drink)";
        assert!(editor.typed_text(&mut page, &format!("[**Tea**]({url})!")));
        let text = &page.blocks[0].text;
        assert_eq!(text.plain(), "Tea!");
        assert!(text.runs[0].marks.bold);
        assert_eq!(text.runs[0].marks.link, Some(Link::Url(url.into())));
        assert_eq!(text.runs[1].marks, Marks::default());
        assert!(editor.paste_offer.is_none());
    }

    #[test]
    fn ordinary_text_paste_and_unfinished_syntax_stay_literal() {
        for source in [
            "file_name_here",
            "2 * 3 * 4",
            "https://example.org/_a_",
            r"\*literal*",
            "[bad](file:///etc)",
            "```not-a-language",
            "#late ",
        ] {
            let (mut editor, mut page) = typing();
            assert!(!editor.typed_text(&mut page, source), "{source}");
            assert!(!editor.markdown_enter(&mut page));
            assert_eq!(page.blocks[0].text.plain(), source);
        }
        let (mut editor, mut page) = typing();
        editor.paste_with_offer(&mut page, "# **plain**");
        assert_eq!(page.blocks[0].kind, BlockKind::Paragraph);
        assert_eq!(page.blocks[0].text.plain(), "# **plain**");
    }
}
