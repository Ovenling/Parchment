//! Store matches as source ranges. Even when a field has thousands of
//! matches we keep just one copy of its text, shared by the preview rows.
use super::*;
use crate::{
    database::{PropertyKind, Value},
    editor::{FindPattern, replace_text},
    model::RichText as Body,
};
use std::{collections::BTreeMap, ops::Range};

#[derive(PartialEq, Eq)]
enum Target {
    Title,
    Block(Id),
    Property(Id, Id),
}

#[derive(PartialEq, Eq)]
struct Change {
    target: Target,
    name: String,
    original: String,
    chars: Vec<Range<usize>>,
    bytes: Vec<Range<usize>>,
    rows: Range<usize>,
}

impl Change {
    fn new(target: Target, name: &str, original: String, ranges: Vec<Range<usize>>) -> Self {
        // Only visible rows need a snippet. Map their Unicode character
        // ranges to bytes once so scrolling through a long block stays cheap.
        let mut iter = original
            .char_indices()
            .map(|(byte, _)| byte)
            .enumerate()
            .peekable();
        let mut byte_at = |at| {
            while iter.peek().is_some_and(|&(i, _)| i < at) {
                iter.next();
            }
            iter.peek().map_or(original.len(), |&(_, byte)| byte)
        };
        let bytes = ranges
            .iter()
            .map(|r| byte_at(r.start)..byte_at(r.end))
            .collect();
        Self {
            target,
            name: name.into(),
            original,
            chars: ranges,
            bytes,
            rows: 0..0,
        }
    }

    fn apply(&self, text: &mut Body, enabled: &[bool], replacement: &str) {
        let mut hits = self
            .chars
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                enabled[self.rows.start + *i]
                    && &self.original[self.bytes[*i].clone()] != replacement
            })
            .map(|(_, range)| range.clone())
            .peekable();
        if hits.peek().is_some() {
            replace_text(text, hits, replacement);
        }
    }

    fn plain(&self, enabled: &[bool], replacement: &str) -> String {
        let mut text = Body::from_plain(self.original.clone());
        self.apply(&mut text, enabled, replacement);
        text.plain()
    }
}

#[derive(PartialEq, Eq)]
struct Group {
    id: Id,
    title: String,
    changes: Vec<Change>,
    rows: Range<usize>,
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Preview {
    groups: Vec<Group>,
    // One row per page header or occurrence. The indices stay stable while
    // checking and unchecking entries in the virtualized list.
    rows: Vec<(usize, Option<usize>)>,
}

pub(super) struct Excerpt<'a> {
    pub label: &'a str,
    pub before: &'a str,
    pub matched: &'a str,
    pub after: &'a str,
}

pub(super) enum Row<'a> {
    Heading(Id, &'a str, Range<usize>),
    Match(Excerpt<'a>),
}

impl Preview {
    pub(super) fn scan(w: &Workspace, options: &Replace) -> Self {
        let mut result = Self::default();
        if options.query.is_empty() {
            return result;
        }
        let filter = options.scope.as_ref();
        let pattern = FindPattern::new(&options.query, options.case, options.whole);
        let hidden = w.hidden_pages();
        let mut changes: BTreeMap<Id, Vec<Change>> = BTreeMap::new();
        let allowed = |page: &crate::model::Page| {
            !page.locked
                && !hidden.contains(&page.id)
                && filter.is_none_or(|s| s.pages.contains(&page.id))
        };
        for page in w.pages.values().filter(|p| allowed(p)) {
            if options.titles && filter.is_none_or(|s| s.titles) {
                let hits = pattern.plain(&page.title);
                if !hits.is_empty() {
                    changes.entry(page.id).or_default().push(Change::new(
                        Target::Title,
                        "Title",
                        page.title.clone(),
                        hits,
                    ));
                }
            }
            if options.blocks {
                page.visit_blocks(&mut |block| {
                    if filter.is_some_and(|s| !s.blocks.contains(&block.id)) {
                        return;
                    }
                    let hits = pattern.block(block);
                    if !hits.is_empty() {
                        let label = match block.kind {
                            BlockKind::File | BlockKind::Image { .. } => "Caption",
                            BlockKind::Code { .. } => "Code",
                            BlockKind::Checklist { .. } => "Task",
                            kind if kind.heading_level().is_some() => "Heading",
                            _ => "Block",
                        };
                        changes.entry(page.id).or_default().push(Change::new(
                            Target::Block(block.id),
                            label,
                            block.text.plain(),
                            hits,
                        ));
                    }
                });
            }
        }
        if options.properties && filter.is_none_or(|s| s.properties) {
            for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
                let fields: Vec<_> = db
                    .properties
                    .iter()
                    .filter(|p| !p.archived && p.kind == PropertyKind::Text)
                    .collect();
                for (&id, cells) in &db.records {
                    if !w.pages.get(&id).is_some_and(allowed) {
                        continue;
                    }
                    for p in &fields {
                        if let Some(Value::Text(value)) = cells.get(&p.id) {
                            let hits = pattern.plain(value);
                            if !hits.is_empty() {
                                changes.entry(id).or_default().push(Change::new(
                                    Target::Property(db.id, p.id),
                                    &p.name,
                                    value.clone(),
                                    hits,
                                ));
                            }
                        }
                    }
                }
            }
        }
        for (id, changes) in changes {
            result.groups.push(Group {
                id,
                title: w.item_name(id).to_owned(),
                changes,
                rows: 0..0,
            });
        }
        result
            .groups
            .sort_by_cached_key(|group| group.title.to_lowercase());
        for (index, group) in result.groups.iter_mut().enumerate() {
            result.rows.push((index, None));
            let start = result.rows.len();
            for (i, change) in group.changes.iter_mut().enumerate() {
                let from = result.rows.len();
                result
                    .rows
                    .extend(std::iter::repeat_n((index, Some(i)), change.chars.len()));
                change.rows = from..result.rows.len();
            }
            group.rows = start..result.rows.len();
        }
        result
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn row(&self, index: usize) -> Row<'_> {
        let (page, field) = self.rows[index];
        let group = &self.groups[page];
        let Some(field) = field else {
            return Row::Heading(group.id, &group.title, group.rows.clone());
        };
        let change = &group.changes[field];
        let range = change.bytes[index - change.rows.start].clone();
        Row::Match(Excerpt {
            label: &change.name,
            before: &change.original[..range.start],
            matched: &change.original[range.clone()],
            after: &change.original[range.end..],
        })
    }

    pub(super) fn selected(&self, enabled: &[bool], replacement: &str) -> (usize, usize) {
        let mut count = 0;
        let mut pages = 0;
        for group in &self.groups {
            let n: usize = group
                .changes
                .iter()
                .map(|change| {
                    change
                        .bytes
                        .iter()
                        .zip(&enabled[change.rows.clone()])
                        .filter(|(r, on)| **on && &change.original[(*r).clone()] != replacement)
                        .count()
                })
                .sum();
            count += n;
            pages += usize::from(n != 0);
        }
        (count, pages)
    }

    /// The caller re-runs the scan and checks exact equality immediately
    /// before this pass. No stale range can be applied to a newer field.
    pub(super) fn apply(&self, w: &mut Workspace, enabled: &[bool], replacement: &str) {
        for group in &self.groups {
            let page = w.pages.get_mut(&group.id).unwrap();
            let mut blocks = BTreeMap::new();
            for change in &group.changes {
                if !enabled[change.rows.clone()].contains(&true) {
                    continue;
                }
                match change.target {
                    Target::Title => page.title = change.plain(enabled, replacement),
                    Target::Property(db, field) => {
                        let cells = w
                            .collections
                            .get_mut(&db)
                            .unwrap()
                            .records
                            .get_mut(&group.id)
                            .unwrap();
                        let text = change.plain(enabled, replacement);
                        if text.is_empty() {
                            cells.remove(&field);
                        } else {
                            cells.insert(field, Value::Text(text));
                        }
                    }
                    Target::Block(id) => {
                        blocks.insert(id, change);
                    }
                }
            }
            if !blocks.is_empty() {
                page.visit_blocks_mut(&mut |b| {
                    if let Some(change) = blocks.get(&b.id) {
                        change.apply(&mut b.text, enabled, replacement);
                    }
                });
            }
        }
    }
}
