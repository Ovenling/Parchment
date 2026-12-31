//! Operators are parsed separately from literal FTS terms. The same page and
//! field predicates also constrain replacements, without the result-list cap.
use super::*;
use crate::{
    database::{Value, computed::ComputedValues},
    model::Block,
    storage::{SEARCH_LIMIT, searchable_text},
    widgets::{Kind, pdf::is_pdf},
};
use anyhow::ensure;
use chrono::{Local, NaiveDate};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

mod advanced;
mod expression;
pub(super) use expression::Expr;
mod supplement;
#[cfg(test)]
mod tests;

/// Source offsets are byte indices in the original query, including any
/// whitespace between a prefix and its value. Keep the spelling of a value
/// intact so completing a filter never modifies unrelated search terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Operator {
    pub name: String,
    pub value: String,
    pub range: Range<usize>,
    pub colon: usize,
    pub value_start: usize,
    pub quoted: bool,
    pub valid: bool,
}

pub(super) fn is_operator(name: &str) -> bool {
    ["in", "type", "is", "before", "after", "on"]
        .iter()
        .any(|key| key.eq_ignore_ascii_case(name))
}

fn prefix(raw: &str) -> Option<&str> {
    let len = raw.find(|c: char| !c.is_ascii_alphabetic())?;
    let name = &raw[..len];
    (raw.as_bytes()[len] == b':' && is_operator(name)).then_some(name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lexeme<'a> {
    Text,
    Filter(&'a str),
    Pattern {
        flags: &'a str,
        delimiter: Option<char>,
    },
    Open,
    Close,
    And,
    Or,
    Not,
}

struct Token<'a> {
    kind: Lexeme<'a>,
    value: String,
    range: Range<usize>,
    value_start: usize,
    quoted: bool,
    closed: bool,
}

fn boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | ')')
}

fn keyword(raw: &str) -> Option<(Lexeme<'_>, usize)> {
    use Lexeme::*;
    for (word, kind) in [
        ("(", Open),
        (")", Close),
        ("AND", And),
        ("OR", Or),
        ("NOT", Not),
    ] {
        if let Some(tail) = raw.strip_prefix(word)
            && (word.len() == 1 || tail.chars().next().is_none_or(boundary))
        {
            return Some((kind, word.len()));
        }
    }
    None
}

fn regex_prefix(raw: &str) -> bool {
    raw.get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("regex:"))
}

/// Consume a whole pattern before looking for chips or Boolean operators.
/// Keep escapes (including \/ and \") for the regex parser. A bare regex:
/// may contain its own groups inside a parenthesized Boolean expression.
fn pattern<'a>(rest: &mut &'a str, delimiter: Option<char>) -> (Lexeme<'a>, String, bool) {
    let input = *rest;
    let start = &input[usize::from(delimiter.is_some())..];
    let mut chars = start.char_indices();
    let mut classes = 0usize;
    let mut groups = 0usize;
    let mut end = start.len();
    let mut closed = delimiter.is_none();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if delimiter == Some(c) && (c == '"' || classes == 0) {
            end = i;
            closed = true;
            break;
        } else if c == '[' {
            classes += 1;
        } else if c == ']' {
            classes = classes.saturating_sub(1);
        } else if delimiter.is_none() && classes == 0 {
            if c.is_whitespace() || (c == ')' && groups == 0) {
                end = i;
                break;
            }
            if c == '(' {
                groups += 1;
            } else if c == ')' {
                groups -= 1;
            }
        }
    }
    let tail = &start[end + usize::from(closed && delimiter.is_some())..];
    let (flags, tail) = if delimiter == Some('/') {
        tail.split_at(tail.find(boundary).unwrap_or(tail.len()))
    } else {
        ("", tail)
    };
    *rest = tail;
    (
        Lexeme::Pattern { flags, delimiter },
        start[..end].to_owned(),
        closed,
    )
}

/// Both the editor and the parser use this scanner. An incomplete filter
/// still has a range for suggestions, even when a later filter is valid.
fn tokens(raw: &str) -> impl Iterator<Item = Token<'_>> {
    let mut rest = raw;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let start = raw.len() - rest.len();
        if let Some((kind, len)) = keyword(rest) {
            rest = &rest[len..];
            return Some(Token {
                kind,
                value: String::new(),
                range: start..start + len,
                value_start: start,
                quoted: false,
                closed: true,
            });
        }
        if rest.starts_with('/') || regex_prefix(rest) {
            let delimiter = if rest.starts_with('/') {
                Some('/')
            } else {
                rest = rest[6..].trim_start();
                rest.starts_with('"').then_some('"')
            };
            let value_start = raw.len() - rest.len();
            let (kind, value, closed) = pattern(&mut rest, delimiter);
            return Some(Token {
                kind,
                value,
                closed,
                range: start..raw.len() - rest.len(),
                value_start,
                quoted: delimiter == Some('"'),
            });
        }
        let name = prefix(rest);
        let mut missing = false;
        if let Some(name) = name {
            let after_colon = &rest[name.len() + 1..];
            rest = after_colon.trim_start();
            // In "type: is:open", leave the second filter independently editable.
            missing = rest.len() < after_colon.len()
                && (prefix(rest).is_some()
                    || keyword(rest).is_some()
                    || regex_prefix(rest)
                    || rest.starts_with('/'));
        }
        let value_start = raw.len() - rest.len();
        let quoted = rest.starts_with('"');
        let mut value = String::new();
        let mut in_quotes = false;
        if !missing {
            let mut chars = rest.chars();
            let mut parens = 0usize;
            while let Some(c) = chars.next() {
                match c {
                    '"' if in_quotes || value.is_empty() || value.ends_with(':') => {
                        in_quotes = !in_quotes;
                    }
                    '\\' if in_quotes && chars.as_str().starts_with(['"', '\\']) => {
                        value.push(chars.next().unwrap());
                    }
                    c if !in_quotes && c.is_whitespace() => break,
                    // Keep balanced parentheses in words and URLs, but leave
                    // a group's closing parenthesis outside the last chip.
                    ')' if !in_quotes && parens == 0 => break,
                    '(' if !in_quotes => {
                        parens += 1;
                        value.push(c);
                    }
                    ')' if !in_quotes => {
                        parens -= 1;
                        value.push(c);
                    }
                    c => value.push(c),
                }
                rest = chars.as_str();
            }
        }
        Some(Token {
            kind: name.map_or(Lexeme::Text, Lexeme::Filter),
            value,
            range: start..raw.len() - rest.len(),
            value_start,
            quoted,
            closed: !in_quotes,
        })
    })
}

/// Used while painting the search toolbar. Never compiles a regular expression.
pub(super) fn is_advanced(raw: &str) -> bool {
    tokens(raw).any(|t| !matches!(t.kind, Lexeme::Text | Lexeme::Filter(_)))
}

pub(super) fn operators(raw: &str) -> Vec<Operator> {
    tokens(raw)
        .filter_map(|token| {
            let Lexeme::Filter(name) = token.kind else {
                return None;
            };
            let name = name.to_ascii_lowercase();
            let valid = token.closed
                && Query::default()
                    .operator(&name, &token.value, token.quoted)
                    .is_ok();
            Some(Operator {
                colon: token.range.start + name.len() + 1,
                name,
                value: token.value,
                range: token.range,
                value_start: token.value_start,
                quoted: token.quoted,
                valid,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Source {
    Title,
    Property,
    Text,
    Heading,
    Task,
    Code,
    Quote,
    List,
    Bookmark,
    Link,
    Image,
    File,
    Pdf,
    Table,
    Equation,
    Widget,
    Callout,
    Toggle,
}

impl Source {
    fn matches(self, block: &Block) -> bool {
        use BlockKind as B;
        match self {
            Self::Title | Self::Property => false,
            Self::Text => matches!(
                block.kind,
                B::Paragraph
                    | B::Heading1
                    | B::Heading2
                    | B::Heading3
                    | B::Bullet
                    | B::Numbered
                    | B::Checklist { .. }
                    | B::Quote
                    | B::Callout { .. }
                    | B::Toggle { .. }
                    | B::ToggleHeading { .. }
                    | B::Progress
                    | B::Code { .. }
            ),
            Self::Heading => block.kind.heading_level().is_some(),
            Self::Task => matches!(block.kind, B::Checklist { .. }),
            Self::Code => matches!(block.kind, B::Code { .. } | B::Widget(Kind::Json)),
            Self::Quote => block.kind == B::Quote,
            Self::List => matches!(block.kind, B::Bullet | B::Numbered | B::Checklist { .. }),
            Self::Bookmark => block.kind == B::Bookmark,
            Self::Link => {
                matches!(
                    block.kind,
                    B::PageLink { .. } | B::PageEmbed { .. } | B::ChildPage { .. }
                ) || block.text.runs.iter().any(|r| r.marks.link.is_some())
            }
            Self::Image => matches!(
                block.kind,
                B::Image { .. }
                    | B::Widget(Kind::Drawing | Kind::Compare | Kind::Qr | Kind::Gallery)
            ),
            Self::File => {
                matches!(block.kind, B::File | B::Widget(Kind::Pdf))
                    || (block.kind == B::Widget(Kind::PdfExcerpt) && block.attachment.is_some())
            }
            Self::Pdf => {
                matches!(block.kind, B::Widget(Kind::Pdf | Kind::PdfExcerpt))
                    || (block.kind == B::File && block.attachment.as_deref().is_some_and(is_pdf))
            }
            Self::Table => matches!(
                block.kind,
                B::Widget(Kind::Table | Kind::RecordComparison) | B::DatabaseView { .. }
            ),
            Self::Equation => block.kind == B::Widget(Kind::Equation),
            Self::Widget => matches!(block.kind, B::Widget(_)),
            Self::Callout => matches!(block.kind, B::Callout { .. }),
            Self::Toggle => matches!(block.kind, B::Toggle { .. } | B::ToggleHeading { .. }),
        }
    }
}

#[derive(Clone)]
struct Location {
    name: String,
    exact: bool,
}

impl Location {
    fn named(&self, name: &str) -> bool {
        let lower = name.trim().to_lowercase();
        if self.exact {
            lower == self.name
        } else {
            lower.contains(&self.name)
        }
    }
}

#[derive(Clone, Default)]
pub(in crate::app) struct Query {
    pub(in crate::app) text: String,
    pub(super) expression: Option<Box<Expr>>,
    locations: Vec<Location>,
    sources: Vec<Source>,
    pages: bool,
    records: bool,
    favorite: bool,
    locked: bool,
    open: bool,
    done: bool,
    before: Option<NaiveDate>,
    after: Option<NaiveDate>,
    on: Option<NaiveDate>,
}

fn date(value: &str) -> Result<NaiveDate> {
    let today = Local::now().date_naive();
    match value {
        "today" => Ok(today),
        "yesterday" => today.pred_opt().context("Date out of range"),
        "tomorrow" => today.succ_opt().context("Date out of range"),
        _ => value
            .parse()
            .context("Use a date like 2026-12-31, today, yesterday or tomorrow."),
    }
}

impl Query {
    pub(in crate::app) fn advanced(&self) -> bool {
        self.expression.is_some()
    }

    pub(in crate::app) fn parse(raw: &str) -> Result<Self> {
        if is_advanced(raw) {
            return expression::parse(raw);
        }
        let mut query = Self::default();
        let mut terms = Vec::new();
        for token in tokens(raw) {
            ensure!(
                token.closed,
                "Close the quotation mark to finish your search."
            );
            if let Lexeme::Filter(name) = token.kind {
                query.operator(&name.to_ascii_lowercase(), &token.value, token.quoted)?;
            } else if !token.value.is_empty() {
                terms.push(token.value);
            }
        }
        query.text = terms.join(" ");
        Ok(query)
    }

    fn operator(&mut self, name: &str, value: &str, exact: bool) -> Result<()> {
        let value = value.trim().to_lowercase();
        let value = value.as_str();
        match name {
            "in" => {
                ensure!(
                    !value.is_empty(),
                    "Enter a page or database name, such as in:\"Winter projects\"."
                );
                self.locations.push(Location {
                    name: value.to_owned(),
                    exact,
                });
            }
            "type" => match value {
                "page" => self.pages = true,
                "record" | "database" => self.records = true,
                _ => self.sources.push(match value {
                    "title" => Source::Title,
                    "property" => Source::Property,
                    "text" => Source::Text,
                    "heading" => Source::Heading,
                    "task" | "checklist" => Source::Task,
                    "code" => Source::Code,
                    "quote" => Source::Quote,
                    "list" => Source::List,
                    "bookmark" => Source::Bookmark,
                    "link" => Source::Link,
                    "image" => Source::Image,
                    "file" => Source::File,
                    "pdf" => Source::Pdf,
                    "table" => Source::Table,
                    "equation" => Source::Equation,
                    "widget" => Source::Widget,
                    "callout" => Source::Callout,
                    "toggle" => Source::Toggle,
                    _ => bail!("Try a type such as page, record, task, code, property or pdf."),
                }),
            },
            "is" => match value {
                "favorite" => self.favorite = true,
                "locked" => self.locked = true,
                "open" | "unchecked" => self.open = true,
                "done" | "checked" => self.done = true,
                _ => bail!("Use is:favorite, is:locked, is:open or is:done."),
            },
            "before" => self.before = Some(date(value)?),
            "after" => self.after = Some(date(value)?),
            "on" => self.on = Some(date(value)?),
            _ => bail!("Unknown search operator."),
        }
        Ok(())
    }

    fn date_filter(&self) -> bool {
        self.before.is_some() || self.after.is_some() || self.on.is_some()
    }

    pub(in crate::app) fn filtered(&self) -> bool {
        self.date_filter()
            || !self.locations.is_empty()
            || !self.sources.is_empty()
            || self.pages
            || self.records
            || self.favorite
            || self.locked
            || self.open
            || self.done
    }

    fn accepts(&self, source: Source) -> bool {
        !self.open && !self.done && (self.sources.is_empty() || self.sources.contains(&source))
    }

    pub(in crate::app) fn scope<'a>(
        &'a self,
        w: &'a Workspace,
        store: &Store,
    ) -> Result<Scope<'a>> {
        self.with_visibility(w, store, &Visibility::new(w))
    }

    pub(super) fn with_visibility<'a>(
        &'a self,
        w: &'a Workspace,
        store: &Store,
        visibility: &Visibility,
    ) -> Result<Scope<'a>> {
        let Visibility {
            hidden,
            records,
            visible,
        } = visibility;
        let mut children: BTreeMap<Id, Vec<Id>> = BTreeMap::new();
        let locations = !self.locations.is_empty();
        if locations {
            for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
                children
                    .entry(db.id)
                    .or_default()
                    .extend(db.records.keys().copied());
                for (&child, &parent) in &db.tracking.parents {
                    children.entry(parent).or_default().push(child);
                }
                if let Some(parent) = db.parent {
                    children.entry(parent).or_default().push(db.id);
                }
            }
        }
        let dates = if self.date_filter() {
            store.page_edit_dates()?
        } else {
            BTreeMap::new()
        };
        let mut pages = visible.clone();
        if self.favorite
            || self.locked
            || self.pages != self.records
            || self.date_filter()
            || locations
        {
            let pages = Arc::make_mut(&mut pages);
            pages.retain(|&id| {
                let page = &w.pages[&id];
                if locations && let Some(parent) = page.parent {
                    children.entry(parent).or_default().push(id);
                }
                if (self.favorite && !w.library.favorites.contains(&id))
                    || (self.locked && !page.locked)
                    || (self.pages != self.records && self.records != records.contains_key(&id))
                {
                    return false;
                }
                if self.date_filter() {
                    let Some(day) = records
                        .get(&id)
                        .and_then(|db| w.collections[db].tracking.edited(id))
                        .map(|stamp| stamp.date())
                        .or_else(|| dates.get(&id).copied())
                    else {
                        return false;
                    };
                    if self.before.is_some_and(|d| day >= d)
                        || self.after.is_some_and(|d| day <= d)
                        || self.on.is_some_and(|d| day != d)
                    {
                        return false;
                    }
                }
                true
            });
            // Scope selection walks down from all matching roots once. This also
            // covers database records, sub-items and sidebar-only children.
            for location in &self.locations {
                let root = (!location.exact)
                    .then(|| Id::parse_str(&location.name).ok())
                    .flatten();
                let mut pending: Vec<_> = w
                    .pages
                    .keys()
                    .chain(w.collections.keys())
                    .copied()
                    .filter(|id| {
                        !hidden.contains(id)
                            && !w.library.trashed_databases.contains(id)
                            && root.map_or_else(
                                || location.named(w.item_name(*id)),
                                |root| root == *id,
                            )
                    })
                    .collect();
                let mut seen = BTreeSet::new();
                while let Some(id) = pending.pop() {
                    if seen.insert(id)
                        && let Some(descendants) = children.get(&id)
                    {
                        pending.extend(descendants.iter().copied());
                    }
                }
                pages.retain(|id| seen.contains(id));
            }
        }
        Ok(Scope {
            query: self,
            workspace: w,
            visibility: visibility.clone(),
            pages,
        })
    }
}

#[derive(Clone)]
pub(super) struct Visibility {
    pub(in crate::app) hidden: Arc<BTreeSet<Id>>,
    visible: Arc<BTreeSet<Id>>,
    records: Arc<BTreeMap<Id, Id>>,
}

impl Visibility {
    pub(super) fn new(w: &Workspace) -> Self {
        let hidden = w.hidden_pages();
        let visible = w
            .pages
            .keys()
            .filter(|id| !hidden.contains(*id))
            .copied()
            .collect::<BTreeSet<_>>();
        let records = w
            .collections
            .values()
            .filter(|db| !w.is_hidden(db.id))
            .flat_map(|db| db.records.keys().map(|&row| (row, db.id)))
            .collect::<BTreeMap<_, _>>();
        Self {
            hidden: Arc::new(hidden),
            visible: Arc::new(visible),
            records: Arc::new(records),
        }
    }
}

pub(in crate::app) struct Scope<'a> {
    query: &'a Query,
    workspace: &'a Workspace,
    pub(super) visibility: Visibility,
    pages: Arc<BTreeSet<Id>>,
}

impl Scope<'_> {
    pub(in crate::app) fn replace_pages(&self) -> BTreeSet<Id> {
        (*self.pages).clone()
    }
    pub(in crate::app) fn replace_title(&self) -> bool {
        self.query.accepts(Source::Title)
    }
    pub(in crate::app) fn replace_block(&self, block: &Block) -> bool {
        let q = self.query;
        if q.open || q.done {
            let BlockKind::Checklist { checked } = block.kind else {
                return false;
            };
            if (checked && !q.done) || (!checked && !q.open) {
                return false;
            }
        }
        if matches!(block.kind, BlockKind::ChildPage { page } if self.visibility.hidden.contains(&page))
        {
            return false;
        }
        q.sources.is_empty() || q.sources.iter().any(|s| s.matches(block))
    }
    pub(in crate::app) fn include_properties(&self) -> bool {
        self.query.accepts(Source::Property)
    }
    pub(in crate::app) fn property(&self, page: Id) -> bool {
        self.include_properties() && self.pages.contains(&page)
    }
    pub(in crate::app) fn include_pdf(&self) -> bool {
        self.query.accepts(Source::Pdf)
            || self.query.accepts(Source::File)
            || self.include_properties()
    }
    pub(in crate::app) fn pdf(&self, page: Id) -> bool {
        self.pages.contains(&page)
            && (self.query.accepts(Source::Pdf) || self.query.accepts(Source::File))
    }
    pub(in crate::app) fn pdf_property(&self, page: Id) -> bool {
        self.pages.contains(&page) && self.include_pdf()
    }

    pub(in crate::app) fn results(&self, store: &Store) -> Result<Vec<SearchHit>> {
        if self.query.advanced() {
            return Ok(self
                .advanced_results(store, None)?
                .into_iter()
                .map(|row| row.hit)
                .collect());
        }
        if self.query.text.is_empty() {
            return Ok(self.browse());
        }
        let restrict = self.query.open || self.query.done || !self.query.sources.is_empty();
        let blocks = self.query.sources.is_empty()
            || self
                .query
                .sources
                .iter()
                .any(|source| !matches!(source, Source::Title | Source::Property));
        let mut extra = Vec::new();
        let mut allowed = BTreeSet::new();
        if restrict && blocks {
            for &page in self.pages.iter() {
                for block in &self.workspace.pages[&page].blocks {
                    if self.replace_block(block) {
                        allowed.insert(block.id);
                    }
                    if let Some(widget) = &block.widget {
                        for panel in widget.panels() {
                            panel.visit_blocks(&mut |b| {
                                if self.replace_block(b) {
                                    extra.push(SearchHit {
                                        page,
                                        block: Some(b.id),
                                        property: None,
                                        preview: searchable_text(b),
                                    });
                                }
                            });
                        }
                    }
                }
                if !self.include_properties() {
                    self.files(page, |hit| extra.push(hit));
                }
            }
        }
        let mut results = store.search_filtered(
            &self.query.text,
            self.replace_title(),
            blocks,
            |page, block| {
                self.pages.contains(&page)
                    && (!restrict || block.is_none_or(|id| allowed.contains(&id)))
            },
        )?;
        supplement::merge(&self.query.text, extra, &mut results)?;
        Ok(results)
    }

    fn files(&self, page: Id, mut add: impl FnMut(SearchHit)) {
        if !self.pdf(page) {
            return;
        }
        let Some(db) = self
            .visibility
            .records
            .get(&page)
            .map(|id| &self.workspace.collections[id])
        else {
            return;
        };
        for field in db.properties.iter().filter(|p| !p.archived) {
            if let Some(Value::Files(files)) = db.records[&page].get(&field.id) {
                for file in files
                    .iter()
                    .filter(|f| self.query.accepts(Source::File) || is_pdf(f))
                {
                    add(SearchHit {
                        page,
                        block: None,
                        property: Some(field.id),
                        preview: file.name.clone(),
                    });
                }
            }
        }
    }

    fn browse(&self) -> Vec<SearchHit> {
        let mut pages: Vec<_> = self.pages.iter().copied().collect();
        pages.sort_by_cached_key(|id| self.workspace.item_name(*id).to_lowercase());
        let mut hits = Vec::new();
        let mut computed = BTreeMap::new();
        for page in pages {
            if hits.len() >= SEARCH_LIMIT {
                break;
            }
            if self.replace_title() {
                hits.push(SearchHit {
                    page,
                    block: None,
                    property: None,
                    preview: String::new(),
                });
                continue;
            }
            if self.include_properties()
                && let Some(db) = self
                    .visibility
                    .records
                    .get(&page)
                    .map(|id| &self.workspace.collections[id])
            {
                let values = computed.entry(db.id).or_insert_with(|| {
                    ComputedValues::for_collection(self.workspace, db.id, &self.visibility.hidden)
                });
                for field in db.properties.iter().filter(|p| !p.archived) {
                    if let Some(value) = values.value(&db.records[&page], page, field.id) {
                        let display = properties::display(
                            self.workspace,
                            &self.visibility.hidden,
                            field,
                            value,
                        );
                        if !display.trim().is_empty() {
                            hits.push(SearchHit {
                                page,
                                block: None,
                                property: Some(field.id),
                                preview: format!(
                                    "{} · {}",
                                    field.name,
                                    display.chars().take(200).collect::<String>()
                                ),
                            });
                            break;
                        }
                    }
                }
            } else {
                let mut seen = BTreeSet::new();
                self.files(page, |hit| {
                    if hits.len() < SEARCH_LIMIT && seen.insert(hit.property) {
                        hits.push(hit);
                    }
                });
            }
            self.workspace.pages[&page].visit_blocks(&mut |b| {
                if hits.len() < SEARCH_LIMIT && self.replace_block(b) {
                    let mut preview = searchable_text(b).chars().take(200).collect::<String>();
                    if let BlockKind::PageEmbed { page: Some(source) } = b.kind
                        && !self.visibility.hidden.contains(&source)
                    {
                        preview = preview::page_label(self.workspace, source, &b.embedded_blocks);
                    } else if preview.trim().is_empty() {
                        preview = match b.kind {
                            BlockKind::Widget(kind) => kind.label(),
                            BlockKind::Checklist { .. } => "Untitled task",
                            BlockKind::Image { .. } => "Image",
                            BlockKind::File => "File",
                            BlockKind::ChildPage { page }
                            | BlockKind::PageLink { page: Some(page) }
                                if !self.visibility.hidden.contains(&page) =>
                            {
                                self.workspace.item_name(page)
                            }
                            BlockKind::PageLink { .. } => "Page link",
                            BlockKind::PageEmbed { .. } => "Embedded page",
                            BlockKind::DatabaseView { .. } => "Database view",
                            _ => "Empty block",
                        }
                        .into();
                    }
                    hits.push(SearchHit {
                        page,
                        block: Some(b.id),
                        property: None,
                        preview,
                    });
                }
            });
        }
        hits
    }
}
