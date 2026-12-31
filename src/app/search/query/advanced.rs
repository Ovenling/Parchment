//! Evaluate an expression at the same location that Enter will reveal.
//! Neither branches nor intermediate intersections use the visible row cap.
use super::*;
use crate::fuzzy::{self, Rank};
use icu_normalizer::DecomposingNormalizer;
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

#[derive(Clone, Copy)]
enum Location<'a> {
    Title,
    Block(&'a Block),
    Property,
    File(bool), // a filename in a Files property, and whether it is a PDF
    Pdf(bool),  // selectable text, and whether it belongs to a property
}

impl Scope<'_> {
    fn allows(&self, page: Id, at: Location<'_>) -> bool {
        self.pages.contains(&page)
            && match at {
                Location::Title => self.replace_title(),
                Location::Block(b) => self.replace_block(b),
                Location::Property => self.include_properties(),
                Location::File(pdf) => {
                    self.include_properties()
                        || self.query.accepts(Source::File)
                        || pdf && self.query.accepts(Source::Pdf)
                }
                Location::Pdf(true) => self.pdf_property(page),
                Location::Pdf(false) => self.pdf(page),
            }
    }
}

// Smaller is better. A negative predicate or a page filter constrains an
// existing hit. On its own it yields a single page, never every empty block.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Evidence {
    Text(Rank, usize, usize),
    Source,
    Page,
}

struct Words {
    lower: String,
    compact: String,
    len: usize,
    words: Vec<String>,
}

fn fold(text: &str) -> String {
    DecomposingNormalizer::new_nfd()
        .normalize_iter(text.chars())
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .flat_map(char::to_lowercase)
        .collect()
}

static WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{L}\p{N}][\p{L}\p{M}\p{N}]*").unwrap());

impl Words {
    fn new(text: &str) -> Self {
        let lower = text.to_lowercase();
        let compact: String = lower.split_whitespace().collect();
        let len = compact.chars().count();
        let words = WORDS.find_iter(text).map(|m| fold(m.as_str())).collect();
        Self {
            lower,
            compact,
            len,
            words,
        }
    }

    fn find(&self, text: &str, title: bool) -> Option<Evidence> {
        let mut first = None;
        let prefixes = !self.words.is_empty()
            && self.words.iter().all(|prefix| {
                WORDS.find_iter(text).any(|m| {
                    let word = m.as_str();
                    let ok = if word.is_ascii() {
                        word.as_bytes()
                            .get(..prefix.len())
                            .is_some_and(|s| s.eq_ignore_ascii_case(prefix.as_bytes()))
                    } else {
                        fold(word).starts_with(prefix)
                    };
                    if ok && first.is_none() {
                        first = Some(m.range());
                    }
                    ok
                })
            });
        if title {
            let rank = fuzzy::rank(
                &text.trim().to_lowercase(),
                &self.lower,
                &self.compact,
                self.len,
                prefixes,
            )?;
            let found = first.unwrap_or(0..0);
            Some(Evidence::Text(rank, found.start, found.end))
        } else if prefixes {
            let range = first?;
            Some(Evidence::Text(Rank::Words, range.start, range.end))
        } else {
            None
        }
    }
}

// Negation is pushed down to the leaves, without expanding to DNF. The
// resulting tree stays linear in the number of operands, including NOT groups.
enum Plan<'a> {
    Words(Words, bool),
    Pattern(&'a Regex, bool),
    Filter(Box<Scope<'a>>, bool),
    And(Box<Self>, Box<Self>),
    Or(Box<Self>, Box<Self>),
}

impl<'a> Plan<'a> {
    fn build(
        expr: &'a Expr,
        w: &'a Workspace,
        store: &Store,
        visibility: &Visibility,
        neg: bool,
    ) -> Result<Self> {
        Ok(match expr {
            Expr::Text(s) => Self::Words(Words::new(s), neg),
            Expr::Pattern(pattern) => Self::Pattern(pattern, neg),
            Expr::Filter(q) => {
                Self::Filter(Box::new(q.with_visibility(w, store, visibility)?), neg)
            }
            Expr::Not(inner) => Self::build(inner, w, store, visibility, !neg)?,
            Expr::And(a, b) | Expr::Or(a, b) => {
                let left = Box::new(Self::build(a, w, store, visibility, neg)?);
                let right = Box::new(Self::build(b, w, store, visibility, neg)?);
                if matches!(expr, Expr::And(..)) != neg {
                    Self::And(left, right)
                } else {
                    Self::Or(left, right)
                }
            }
        })
    }

    // None means text could change either inclusion or the best evidence.
    // Even if a file passes a filter in one branch of OR, the other
    // branch can still point to a specific page inside that file.
    fn predicate(&self, page: Id, at: Location<'_>) -> Option<bool> {
        match self {
            Self::Filter(scope, neg) => Some(scope.allows(page, at) != *neg),
            Self::Words(..) | Self::Pattern(..) => None,
            Self::And(a, b) => match (a.predicate(page, at), b.predicate(page, at)) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), other) | (other, Some(true)) => other,
                _ => None,
            },
            Self::Or(a, b) => Some(a.predicate(page, at)? | b.predicate(page, at)?),
        }
    }

    fn evaluate(&self, page: Id, at: Location<'_>, text: &str) -> Option<Evidence> {
        let check = |found: Option<Evidence>, neg: bool| {
            if neg {
                found.is_none().then_some(Evidence::Page)
            } else {
                found
            }
        };
        match self {
            Self::Filter(scope, neg) => {
                if scope.allows(page, at) == *neg {
                    return None;
                }
                let q = scope.query;
                Some(if !neg && (q.open || q.done || !q.sources.is_empty()) {
                    Evidence::Source
                } else {
                    Evidence::Page
                })
            }
            Self::Words(words, neg) => check(words.find(text, matches!(at, Location::Title)), *neg),
            Self::Pattern(re, neg) => check(
                re.find(text).map(|m| {
                    let rank = if m.as_str() == text {
                        Rank::Exact
                    } else if m.start() == 0 {
                        Rank::Prefix
                    } else {
                        Rank::Substring(m.start())
                    };
                    Evidence::Text(rank, m.start(), m.end())
                }),
                *neg,
            ),
            Self::And(a, b) => Some(a.evaluate(page, at, text)?.min(b.evaluate(page, at, text)?)),
            Self::Or(a, b) => a
                .evaluate(page, at, text)
                .into_iter()
                .chain(b.evaluate(page, at, text))
                .min(),
        }
    }
}

#[derive(Default)]
struct Results {
    // Track all titles until negated clauses have seen the rest of each page.
    pages: BTreeSet<Id>,
    titles: Vec<(Evidence, Row)>,
    fields: BTreeMap<Id, (Evidence, Row)>,
    blocks: Vec<Row>,
    documents: Vec<Row>,
}

fn snippet(text: &str, start: usize) -> String {
    let left = text[..start]
        .char_indices()
        .rev()
        .nth(42)
        .map_or(0, |(i, _)| i);
    let mut out = if left == 0 {
        String::new()
    } else {
        "…".into()
    };
    let mut chars = text[left..].chars();
    out.extend(chars.by_ref().take(210));
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

impl Results {
    fn consider(
        &mut self,
        plan: &Plan<'_>,
        page: Id,
        at: Location<'_>,
        text: &str,
        field: (Option<Id>, &str),
        pdf: Option<(Id, usize)>,
    ) {
        let (property, label) = field;
        let Some(evidence) = plan.evaluate(page, at, text) else {
            self.pages.remove(&page);
            return;
        };
        let (start, matched) = match &evidence {
            Evidence::Text(_, start, end) => {
                (*start, text[*start..*end].chars().take(128).collect())
            }
            Evidence::Page => {
                if matches!(at, Location::Title) {
                    self.pages.insert(page);
                }
                return;
            }
            Evidence::Source if pdf.is_some() => return, // metadata already represents a file
            Evidence::Source => (0, String::new()),
        };
        let block = match at {
            Location::Block(b) => Some(b.id),
            Location::Pdf(false) => pdf.map(|(id, _)| id),
            _ => None,
        };
        let excerpt = snippet(text, start);
        let preview = if let Some((_, n)) = pdf {
            format!("{label} · p. {n} · {excerpt}")
        } else if !label.is_empty() {
            format!("{label} · {excerpt}")
        } else if excerpt.is_empty() {
            "Empty block".into()
        } else {
            excerpt
        };
        let row = Row {
            hit: SearchHit {
                page,
                block,
                property,
                preview,
            },
            pdf,
            matched: Some(matched),
        };
        if pdf.is_some() {
            if self.documents.len() < SEARCH_LIMIT {
                self.documents.push(row);
            }
        } else if property.is_some() {
            if self
                .fields
                .get(&page)
                .is_none_or(|(old, _)| evidence < *old)
            {
                self.fields.insert(page, (evidence, row));
            }
        } else if block.is_some() {
            if self.blocks.len() < SEARCH_LIMIT {
                self.blocks.push(row);
            }
        } else {
            self.titles.push((evidence, row));
        }
    }

    fn finish(mut self, w: &Workspace, pdf: Option<&pdf::Index>) -> Vec<Row> {
        for page in self.pages {
            if pdf.is_some_and(|index| index.pending_on(page)) {
                continue;
            }
            self.titles.push((
                Evidence::Page,
                Row {
                    hit: SearchHit {
                        page,
                        block: None,
                        property: None,
                        preview: String::new(),
                    },
                    pdf: None,
                    matched: Some(String::new()),
                },
            ));
        }
        self.titles
            .sort_by_cached_key(|(_, row)| w.item_name(row.hit.page).to_lowercase());
        self.titles.sort_by(|a, b| a.0.cmp(&b.0));
        let mut rows: Vec<_> = self
            .titles
            .into_iter()
            .take(SEARCH_LIMIT)
            .map(|(_, row)| {
                self.fields
                    .remove(&row.hit.page)
                    .map_or(row, |(_, field)| field)
            })
            .collect();
        let available = SEARCH_LIMIT - rows.len();
        let count = available - self.blocks.len().min(available / 2);
        rows.extend(self.fields.into_values().take(count).map(|(_, row)| row));
        rows.extend(self.blocks.into_iter().take(SEARCH_LIMIT - rows.len()));
        rows.truncate(SEARCH_LIMIT - self.documents.len().min(SEARCH_LIMIT / 4));
        rows.extend(self.documents.into_iter().take(SEARCH_LIMIT - rows.len()));
        rows
    }
}

impl Scope<'_> {
    pub(in crate::app::search) fn advanced_results(
        &self,
        store: &Store,
        pdf: Option<(&egui::Context, &mut pdf::Index, &mut bool)>,
    ) -> Result<Vec<Row>> {
        let w = self.workspace;
        let expr = self
            .query
            .expression
            .as_deref()
            .context("Missing search expression")?;
        let plan = Plan::build(expr, w, store, &self.visibility, false)?;
        let mut results = Results::default();
        let mut computed = BTreeMap::new();
        for &id in self.pages.iter() {
            let page = &w.pages[&id];
            results.consider(
                &plan,
                id,
                Location::Title,
                page.display_title(),
                (None, ""),
                None,
            );
            page.visit_blocks(&mut |block| {
                if !self.replace_block(block) {
                    return;
                }
                let at = Location::Block(block);
                if plan.predicate(id, at) == Some(false) {
                    results.pages.remove(&id);
                    return;
                }
                // Index panel headings here. Their bodies are visited separately,
                // so sibling blocks cannot accidentally satisfy one conjunction.
                let text = if let Some(widget) =
                    block.widget.as_ref().filter(|s| !s.panels().is_empty())
                {
                    Cow::Owned(
                        widget
                            .panels()
                            .iter()
                            .map(|p| p.title.as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                } else if block.widget.is_none()
                    && block.attachment.is_none()
                    && block.bookmark.is_none()
                    && block.text.runs.len() == 1
                {
                    Cow::Borrowed(block.text.runs[0].text.as_str())
                } else {
                    Cow::Owned(searchable_text(block))
                };
                results.consider(&plan, id, at, &text, (None, ""), None);
            });
            let Some(db) = self
                .visibility
                .records
                .get(&id)
                .map(|db| &w.collections[db])
            else {
                continue;
            };
            let properties = plan.predicate(id, Location::Property) != Some(false);
            let files = plan.predicate(id, Location::File(true)) != Some(false)
                || plan.predicate(id, Location::File(false)) != Some(false);
            // An exclusion-only result must survive every populated field.
            // Even a statically rejected location can disqualify this page.
            if !properties && !files && !results.pages.contains(&id) {
                continue;
            }
            let values = computed.entry(db.id).or_insert_with(|| {
                ComputedValues::for_collection(w, db.id, &self.visibility.hidden)
            });
            for field in db.properties.iter().filter(|f| !f.archived) {
                let Some(value) = values.value(&db.records[&id], id, field.id) else {
                    continue;
                };
                if let Value::Files(items) = value {
                    for file in items {
                        results.consider(
                            &plan,
                            id,
                            Location::File(is_pdf(file)),
                            &file.name,
                            (Some(field.id), &field.name),
                            None,
                        );
                    }
                } else if properties || results.pages.contains(&id) {
                    let text = properties::display(w, &self.visibility.hidden, field, value);
                    if !text.trim().is_empty() {
                        results.consider(
                            &plan,
                            id,
                            Location::Property,
                            &text,
                            (Some(field.id), &field.name),
                            None,
                        );
                    }
                }
            }
        }
        let mut index = None;
        if let Some((ctx, pdfs, reading)) = pdf {
            *reading = false;
            pdfs.select(ctx, w, |page, property| {
                plan.predicate(page, Location::Pdf(property.is_some()))
                    .is_none()
            });
            *reading = pdfs.reading() || pdfs.status().is_some();
            pdfs.visit_pages(|page, block, property, number, name, body| {
                results.consider(
                    &plan,
                    page,
                    Location::Pdf(property.is_some()),
                    body,
                    (property, name),
                    Some((block, number)),
                );
            });
            index = Some(&*pdfs);
        }
        Ok(results.finish(w, index))
    }
}
