use super::*;
use std::fmt::Write;

pub(crate) fn export(workspace: &Workspace, page: Id) -> Result<String> {
    let page = workspace
        .pages
        .get(&page)
        .filter(|p| !workspace.is_hidden(p.id))
        .context("Page unavailable")?;
    let mut output = format!("# {}\n\n", escaped(page.display_title()));
    let start = output.len();
    let mut writer = Writer {
        workspace,
        image_budget: MAX_DOCUMENT / 2,
        references: BTreeMap::new(),
        media_error: None,
    };
    writer.body(page, &mut output);
    // Large notes should still fit through the text importer. If necessary,
    // use the same filename and caption fallback as an oversized image.
    if output.len() > MAX_DOCUMENT && writer.image_budget < MAX_DOCUMENT / 2 {
        output.truncate(start);
        writer.image_budget = 0;
        writer.references.clear();
        writer.body(page, &mut output);
    }
    if let Some(error) = writer.media_error {
        return Err(error);
    }
    Ok(output)
}

pub(crate) fn inline_source(text: &RichText) -> (String, Vec<Id>) {
    let workspace = Workspace::default();
    let mut writer = Writer {
        workspace: &workspace,
        image_budget: 0,
        references: BTreeMap::new(),
        media_error: None,
    };
    let source = writer.rich(text).replace("  \n", "\n");
    let mut notes: Vec<_> = writer.references.into_iter().collect();
    notes.sort_by_key(|(_, n)| *n);
    (source, notes.into_iter().map(|(id, _)| id).collect())
}

struct Writer<'a> {
    workspace: &'a Workspace,
    image_budget: usize,
    references: BTreeMap<Id, usize>,
    media_error: Option<anyhow::Error>,
}

impl Writer<'_> {
    fn body(&mut self, page: &Page, out: &mut String) {
        // Markdown nests relative to the current list marker width. A task
        // uses the bullet width even though its checkbox adds visible text.
        // Quoted blank lines keep a callout's children in the same blockquote.
        let mut prefixes = vec![String::new()];
        let mut previous = false;
        for block in &page.blocks {
            let depth = usize::from(block.depth);
            prefixes.truncate(depth + 1);
            let prefix = prefixes.last().unwrap().clone();
            let (marker, extra) = match block.kind {
                BlockKind::Bullet | BlockKind::Toggle { .. } => ("- ", "  "),
                BlockKind::Numbered => ("1. ", "   "),
                BlockKind::Checklist { checked: true } => ("- [x] ", "  "),
                BlockKind::Checklist { checked: false } => ("- [ ] ", "  "),
                _ => ("", ""),
            };
            let child = if matches!(block.kind, BlockKind::Callout { .. }) {
                "> "
            } else {
                extra
            };
            prefixes.push(format!("{prefix}{child}"));
            let body = self.block(block);
            if body.is_empty() && marker.is_empty() {
                continue;
            }
            if previous {
                out.push_str(prefix.trim_end());
                out.push('\n');
            }
            previous = true;
            for (i, line) in body.split('\n').enumerate() {
                if i == 0 {
                    out.push_str(&prefix);
                    out.push_str(marker);
                } else if !line.is_empty() {
                    out.push_str(&prefix);
                    out.push_str(extra);
                } else {
                    out.push_str(prefix.trim_end());
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        if previous {
            out.push('\n');
        }
    }

    fn block(&mut self, block: &Block) -> String {
        use BlockKind::*;
        if let Some(level) = block.kind.heading_level() {
            let prefix = match level {
                crate::model::HeadingLevel::One => "#",
                crate::model::HeadingLevel::Two => "##",
                crate::model::HeadingLevel::Three => "###",
            };
            return format!("{prefix} {}", self.rich(&block.text).replace('\n', "<br>"));
        }
        match block.kind {
            Code { language } => {
                let source = block.text.plain();
                let info = match language {
                    Language::Auto => String::new(),
                    Language::Plain => "text".into(),
                    _ => language.label().to_ascii_lowercase(),
                };
                code_fence(&source, &info)
            }
            Divider => "---".into(),
            Quote | Callout { .. } => {
                let alert = match block.kind {
                    Callout {
                        tone: CalloutTone::Note,
                    } => "> [!NOTE]\n",
                    Callout {
                        tone: CalloutTone::Tip,
                    } => "> [!TIP]\n",
                    Callout {
                        tone: CalloutTone::Warning,
                    } => "> [!WARNING]\n",
                    _ => "",
                };
                format!("{alert}> {}", self.rich(&block.text).replace('\n', "\n> "))
            }
            PageLink { page: Some(id) } | PageEmbed { page: Some(id) } | ChildPage { page: id } => {
                self.workspace
                    .pages
                    .get(&id)
                    .filter(|_| !self.workspace.is_hidden(id))
                    .map_or_else(String::new, |page| {
                        let title = escaped(page.display_title());
                        if matches!(block.kind, PageEmbed { .. }) {
                            let target = embed_url(id, &block.embedded_blocks);
                            format!(r#"[{title}]({target} "{EMBED_TITLE}")"#)
                        } else {
                            format!("[{title}](parchment://page/{id})")
                        }
                    })
            }
            DatabaseView { view } => self
                .workspace
                .collections
                .values()
                .find(|db| {
                    !self.workspace.is_hidden(db.id) && db.views.iter().any(|v| v.id == view)
                })
                .map_or_else(
                    || "*Database view*".into(),
                    |db| format!("**Database** · {}", escaped(&db.name)),
                ),
            Bookmark => {
                let address = block.text.plain();
                let label = block
                    .bookmark
                    .as_deref()
                    .and_then(|meta| meta.title.as_deref())
                    .unwrap_or(&address);
                web_link(&escaped(label), &address)
            }
            Image { .. } | File => {
                let Some(file) = &block.attachment else {
                    return self.rich(&block.text);
                };
                let caption = escaped(&block.text.plain());
                if matches!(block.kind, Image { .. })
                    && let Some(image) = self.attachment_image(file, &caption)
                {
                    return image;
                }
                let kind = if matches!(block.kind, Image { .. }) {
                    "Image"
                } else {
                    "File"
                };
                let mut label = format!("**{kind}** · {}", escaped(&file.name));
                if !caption.is_empty() {
                    let _ = write!(label, " — {caption}");
                }
                label
            }
            Progress if block.progress.is_some() => {
                escaped(&crate::widgets::linked_text(self.workspace, block).unwrap_or_default())
            }
            TableOfContents => "*Table of contents*".into(),
            Widget(_) => self.widget(block),
            _ => self.rich(&block.text),
        }
    }

    fn attachment_image(&mut self, file: &Attachment, caption: &str) -> Option<String> {
        if file.bytes.len() > self.image_budget {
            return None;
        }
        match file.bytes.load() {
            Ok(bytes) => self.embedded_image(&bytes, &file.name, caption),
            Err(error) => {
                self.media_error = Some(error.context(format!("Could not read {}", file.name)));
                None
            }
        }
    }

    fn embedded_image(&mut self, bytes: &[u8], name: &str, caption: &str) -> Option<String> {
        if bytes.len() > self.image_budget {
            return None;
        }
        let mime = image_mime(bytes)?;
        self.image_budget -= bytes.len();
        let name = escaped(name).replace('"', "&quot;");
        Some(format!(
            "![{caption}](data:{mime};base64,{} \"{name}\")",
            STANDARD.encode(bytes)
        ))
    }

    fn reference(&mut self, id: Id) -> usize {
        let next = self.references.len() + 1;
        *self.references.entry(id).or_insert(next)
    }

    fn widget(&mut self, block: &Block) -> String {
        let Some(widget) = block.widget.as_deref() else {
            return String::new();
        };
        let mut body = String::new();
        match widget {
            Widget::RecordComparison(s) => {
                if let Some(matrix) = crate::widgets::records::matrix(self.workspace, s)
                    && !matrix.records.is_empty()
                {
                    for (i, row) in matrix.cells(self.workspace).enumerate() {
                        let cells = row
                            .iter()
                            .map(|s| escaped(s).replace('\n', "<br>"))
                            .collect::<Vec<_>>();
                        let _ = writeln!(body, "| {} |", cells.join(" | "));
                        if i == 0 {
                            let _ = writeln!(body, "|{}", " --- |".repeat(cells.len()));
                        }
                    }
                } else {
                    body.push_str("*Record comparison unavailable*");
                }
            }
            Widget::PdfExcerpt(s) => {
                use crate::widgets::pdf::excerpt;
                let label = escaped(&excerpt::label(self.workspace, block, s));
                if self.image_budget > 0
                    && let Ok(png) = excerpt::png(self.workspace, block, s)
                    && let Some(image) = self.embedded_image(&png, "pdf-excerpt.png", &label)
                {
                    let _ = writeln!(body, "{image}\n");
                }
                if let Some(id) = s.source
                    && excerpt::source(self.workspace, id).is_some()
                {
                    let _ = write!(body, "[{label}](parchment://block/{id})");
                } else {
                    body.push_str(&label);
                }
            }
            Widget::Query(_) => {
                body =
                    escaped(&crate::widgets::linked_text(self.workspace, block).unwrap_or_default())
            }
            Widget::Table(table) => {
                for (i, row) in table.text_rows().enumerate() {
                    let cells = row
                        .iter()
                        .map(|s| escaped(s).replace('\n', "<br>"))
                        .collect::<Vec<_>>();
                    let _ = writeln!(body, "| {} |", cells.join(" | "));
                    if i == 0 {
                        let _ = writeln!(body, "|{}", " --- |".repeat(row.len()));
                    }
                }
            }
            Widget::Columns(_) | Widget::Tabs(_) => {
                for panel in widget.panels() {
                    if !panel.title.trim().is_empty() {
                        let _ = writeln!(body, "### {}\n", escaped(&panel.title));
                    }
                    self.body(panel, &mut body);
                }
            }
            Widget::Footnotes(section) => {
                for (&id, text) in &section.notes {
                    let _ = writeln!(
                        body,
                        "[^{}]: {}",
                        self.reference(id),
                        escaped(text).replace('\n', "\n    ")
                    );
                }
            }
            Widget::Json(json) => return code_fence(&json.source, "json"),
            Widget::QuickLog(log) => {
                for entry in &log.entries {
                    let _ = writeln!(
                        body,
                        "- **{}** · {}",
                        entry.at.format("%Y-%m-%d %H:%M:%S %:z"),
                        escaped(&entry.text).replace('\n', "<br>")
                    );
                }
            }
            Widget::Gallery(gallery) => {
                for item in &gallery.images {
                    let file = &item.image;
                    let caption = escaped(&item.caption).replace('\n', " ");
                    let video = matches!(
                        crate::gallery_media::Format::of(file),
                        crate::gallery_media::Format::Video(_)
                    );
                    if !video && let Some(image) = self.attachment_image(file, &caption) {
                        let _ = writeln!(body, "{image}\n");
                    } else {
                        let kind = if video { "Video" } else { "Image" };
                        let _ = write!(body, "**{kind}** · {}", escaped(&file.name));
                        if !caption.is_empty() {
                            let _ = write!(body, " — {caption}");
                        }
                        body.push_str("\n\n");
                    }
                }
            }
            Widget::Qr(code) => {
                let label = widget.kind().label();
                if self.image_budget > 0
                    && let Ok(png) =
                        code.png(block.attachment.as_deref(), block.secondary.as_deref())
                    && let Some(image) = self.embedded_image(&png, "qr-code.png", label)
                {
                    return image;
                }
                let _ = write!(body, "**{label}**");
                if !code.value.is_empty() {
                    let _ = write!(body, " · {}", escaped(&code.value));
                }
            }
            _ => {
                let _ = write!(body, "**{}**", widget.kind().label());
                let text = crate::storage::searchable_text(block);
                if !text.trim().is_empty() {
                    let _ = write!(body, " · {}", escaped(text.trim()));
                }
            }
        }
        body.trim_end().to_owned()
    }

    fn rich(&mut self, text: &RichText) -> String {
        let mut out = String::new();
        for (index, run) in text.runs.iter().enumerate() {
            let marks = &run.marks;
            if let Some(id) = marks.footnote {
                let _ = write!(out, "[^{}]", self.reference(id));
                continue;
            }
            let plain = run.text.trim();
            if plain.is_empty() {
                out.push_str(&run.text);
                continue;
            }
            let mut span = if marks.code {
                let fence = "`".repeat(longest_tick_run(plain) + 1);
                let pad = if plain.starts_with('`') || plain.ends_with('`') {
                    " "
                } else {
                    ""
                };
                format!("{fence}{pad}{plain}{pad}{fence}")
            } else {
                escaped(plain)
            };
            if marks.underline {
                span = format!("<u>{span}</u>");
            }
            if marks.color.is_some() || marks.highlight.is_some() {
                let mut declarations = Vec::new();
                if let Some(c) = marks.color {
                    declarations.push(format!("color: {c:?}").to_ascii_lowercase());
                }
                if let Some(c) = marks.highlight {
                    declarations.push(format!("background-color: {c:?}").to_ascii_lowercase());
                }
                span = format!("<span style=\"{}\">{span}</span>", declarations.join("; "));
            }
            // Adjacent delimiter runs like **a***b* are ambiguous. Prefer
            // Markdown by default, using simple inline tags for touching runs.
            let touching = !run.text.starts_with(char::is_whitespace)
                && !out.is_empty()
                && !out.ends_with(char::is_whitespace)
                || !run.text.ends_with(char::is_whitespace)
                    && text
                        .runs
                        .get(index + 1)
                        .is_some_and(|next| !next.text.starts_with(char::is_whitespace));
            for (active, delimiter, tag) in [
                (marks.bold, "**", "strong"),
                (marks.italic, "*", "em"),
                (marks.strike, "~~", "del"),
            ] {
                if active {
                    span = if touching {
                        format!("<{tag}>{span}</{tag}>")
                    } else {
                        format!("{delimiter}{span}{delimiter}")
                    };
                }
            }
            if let Some(link) = &marks.link {
                span = match link {
                    Link::Page(id) => format!("[{span}](parchment://page/{id})"),
                    Link::Database(id) => format!("[{span}](parchment://database/{id})"),
                    Link::Block(id) => format!("[{span}](parchment://block/{id})"),
                    Link::Url(url) => web_link(&span, url),
                };
            }
            out.push_str(&run.text[..run.text.len() - run.text.trim_start().len()]);
            out.push_str(&span);
            out.push_str(&run.text[run.text.trim_end().len()..]);
        }
        out.replace('\n', "  \n")
    }
}

fn web_link(label: &str, address: &str) -> String {
    match bookmark_url(address) {
        Some(url) => format!("[{label}](<{}>)", url.as_str().replace('&', "&amp;")),
        None => label.into(),
    }
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("image/png"),
        image::ImageFormat::Jpeg => Some("image/jpeg"),
        image::ImageFormat::WebP => Some("image/webp"),
        image::ImageFormat::Gif => Some("image/gif"),
        _ => None,
    }
}

fn code_fence(source: &str, info: &str) -> String {
    let fence = "`".repeat(3.max(longest_tick_run(source) + 1));
    format!("{fence}{info}\n{source}\n{fence}")
}

fn longest_tick_run(s: &str) -> usize {
    s.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split_inclusive('\n') {
        let mut digits = true;
        for (index, c) in line.chars().enumerate() {
            if matches!(
                c,
                '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '|' | '~' | '&' | '#'
            ) || index == 0 && matches!(c, '-' | '+' | '=')
                || digits && index > 0 && matches!(c, '.' | ')')
            {
                out.push('\\');
            }
            digits &= c.is_ascii_digit();
            out.push(c);
        }
    }
    out
}
