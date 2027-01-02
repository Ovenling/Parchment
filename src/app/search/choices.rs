//! Suggestions insert values understood by the same parser as saved searches.
use super::{Icon, Id, Workspace};
use chrono::{Datelike, Local, Months, NaiveDate, TimeDelta};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) struct Choice {
    pub label: String,
    pub detail: String,
    pub value: String,
    pub icon: Icon,
    pub location: Option<Id>,
}

pub(super) const TYPES: &[(&str, &str, Icon)] = &[
    ("Pages", "page", Icon::FileText),
    ("Records", "record", Icon::Table),
    ("Page titles", "title", Icon::Type),
    ("Properties", "property", Icon::SlidersHorizontal),
    ("Text", "text", Icon::Pilcrow),
    ("Headings", "heading", Icon::Heading1),
    ("Tasks", "task", Icon::CheckSquare),
    ("Code", "code", Icon::SquareCode),
    ("PDFs", "pdf", Icon::FileText),
    ("Files", "file", Icon::Glyph("paperclip")),
    ("Images", "image", Icon::Image),
    ("Bookmarks", "bookmark", Icon::Bookmark),
    ("Links", "link", Icon::Link),
    ("Quotes", "quote", Icon::Quote),
    ("Lists", "list", Icon::List),
    ("Tables", "table", Icon::Table),
    ("Equations", "equation", Icon::FunctionSquare),
    ("Callouts", "callout", Icon::MessageSquare),
    ("Toggles", "toggle", Icon::ListCollapse),
    ("Widgets", "widget", Icon::Shapes),
];

pub(super) const STATES: &[(&str, &str, Icon)] = &[
    ("Favorites", "favorite", Icon::Star),
    ("Locked pages", "locked", Icon::Glyph("lock")),
    ("Open tasks", "open", Icon::Glyph("square")),
    ("Completed tasks", "done", Icon::CheckSquare),
];

#[derive(Default)]
pub(super) struct Locations(Option<std::sync::Arc<[Location]>>);

pub(super) struct Location {
    id: Id,
    lower: String,
    owner: Option<Id>,
    duplicate: bool,
}

pub(super) enum Items {
    Fixed(Vec<Choice>),
    Places {
        index: std::sync::Arc<[Location]>,
        matches: Vec<usize>,
        selected: Option<Id>,
    },
}

impl Items {
    pub fn len(&self) -> usize {
        match self {
            Self::Fixed(items) => items.len(),
            Self::Places { matches, .. } => matches.len(),
        }
    }

    pub fn get(&self, w: &Workspace, i: usize) -> Option<Choice> {
        match self {
            Self::Fixed(items) => items.get(i).cloned(),
            Self::Places {
                index,
                matches,
                selected,
            } => {
                let entry = &index[*matches.get(i)?];
                Some(entry.choice(w, *selected == Some(entry.id)))
            }
        }
    }

    pub fn position(&self, w: &Workspace, raw: &str, value: &str) -> usize {
        match self {
            Self::Fixed(items) => items
                .iter()
                .position(|c| c.value == raw || c.value.eq_ignore_ascii_case(value)),
            Self::Places { index, matches, .. } => {
                let id = Id::parse_str(raw).ok();
                matches.iter().position(|&i| {
                    let entry = &index[i];
                    if entry.duplicate {
                        Some(entry.id) == id
                    } else {
                        w.item_name(entry.id).trim() == value
                    }
                })
            }
        }
        .unwrap_or(0)
    }
}

impl Locations {
    pub fn all(&mut self, w: &Workspace) -> &[Location] {
        self.0.get_or_insert_with(|| locations(w))
    }

    pub fn matching(&mut self, w: &Workspace, partial: &str, literal: bool) -> Items {
        let index = self.0.get_or_insert_with(|| locations(w)).clone();
        let query = partial.trim().to_lowercase();
        let selected = Id::parse_str(&query).ok();
        // The index already orders equal scores by normalized title and ID.
        let mut buckets: [Vec<usize>; 5] = Default::default();
        let folded = literal.then(|| partial.to_lowercase());
        for (i, entry) in index.iter().enumerate() {
            if folded.as_ref().is_some_and(|s| !entry.lower.contains(s)) {
                continue;
            }
            let score = if selected == Some(entry.id) {
                0
            } else if let Some(score) = rank(&entry.lower, &query) {
                score
            } else {
                continue;
            };
            buckets[score as usize].push(i);
        }
        Items::Places {
            index,
            matches: buckets.into_iter().flatten().collect(),
            selected,
        }
    }

    pub fn choices(&mut self, w: &Workspace, name: &str, partial: &str) -> Items {
        if name == "in" {
            return self.matching(w, partial, false);
        }
        let query = partial.trim().to_lowercase();
        Items::Fixed(match name {
            "type" => keywords(TYPES, name, &query),
            "is" => keywords(STATES, name, &query),
            "on" | "before" | "after" => dates(Local::now().date_naive(), &query),
            _ => vec![],
        })
    }
}

fn rank(lower: &str, query: &str) -> Option<u8> {
    if lower == query {
        return Some(0);
    }
    if lower.starts_with(query) {
        return Some(1);
    }
    let words = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty());
    if words.clone().any(|s| s.starts_with(query)) {
        return Some(2);
    }
    if words
        .filter_map(|s| s.chars().next())
        .take(query.chars().count())
        .eq(query.chars())
    {
        return Some(3);
    }
    lower.contains(query).then_some(4)
}

fn keywords(items: &[(&str, &str, Icon)], name: &str, query: &str) -> Vec<Choice> {
    let mut rows = Vec::new();
    for &(label, canonical, icon) in items {
        let alias = match canonical {
            "record" => Some("database"),
            "task" => Some("checklist"),
            "open" => Some("unchecked"),
            "done" => Some("checked"),
            _ => None,
        };
        let Some((score, value)) = std::iter::once(canonical)
            .chain(alias)
            .filter_map(|value| rank(value, query).map(|r| (r, value)))
            .chain(rank(&label.to_lowercase(), query).map(|r| (r, canonical)))
            .min_by_key(|(score, _)| *score)
        else {
            continue;
        };
        rows.push((
            score,
            Choice {
                label: label.into(),
                value: value.into(),
                detail: format!("{name}:{value}"),
                icon,
                location: None,
            },
        ));
    }
    rows.sort_by_key(|(score, _)| *score);
    rows.into_iter().map(|(_, row)| row).collect()
}

fn locations(w: &Workspace) -> std::sync::Arc<[Location]> {
    let hidden = w.hidden_pages();
    let mut owners = BTreeMap::new();
    let mut ids = Vec::new();
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        ids.push(db.id);
        for &row in db.records.keys() {
            owners.insert(row, db.tracking.parents.get(&row).copied().unwrap_or(db.id));
        }
    }
    ids.extend(w.pages.keys().filter(|id| !hidden.contains(id)).copied());
    let mut entries: Vec<_> = ids
        .into_iter()
        .map(|id| Location {
            id,
            lower: w.item_name(id).trim().to_lowercase(),
            owner: owners.get(&id).copied(),
            duplicate: false,
        })
        .collect();
    entries.sort_unstable_by(|a, b| (&a.lower, a.id).cmp(&(&b.lower, b.id)));
    for group in entries.chunk_by_mut(|a, b| a.lower == b.lower) {
        if group.len() > 1 {
            for entry in group {
                entry.duplicate = true;
            }
        }
    }
    entries.into()
}

impl Location {
    pub fn choice(&self, w: &Workspace, by_id: bool) -> Choice {
        let id = self.id;
        let label = w.item_name(id).trim();
        let value = if self.duplicate || by_id {
            id.to_string()
        } else {
            format!("\"{}\"", label.replace('\\', "\\\\").replace('"', "\\\""))
        };
        let (kind, icon, parent) = if let Some(db) = w.collections.get(&id) {
            ("Database", Icon::Table, db.parent)
        } else if let Some(owner) = self.owner {
            ("Record", Icon::FileText, Some(owner))
        } else {
            ("Page", Icon::FileText, w.parent(id))
        };
        let detail = match parent.filter(|p| !w.is_hidden(*p)) {
            Some(p) => format!("{kind} · {}", w.item_name(p)),
            None => kind.to_owned(),
        };
        Choice {
            label: label.into(),
            value,
            detail,
            icon,
            location: Some(id),
        }
    }
}

fn dates(today: NaiveDate, query: &str) -> Vec<Choice> {
    let mut rows = Vec::new();
    let mut add = |day: NaiveDate, label: String, keyword: Option<&str>| {
        let iso = day.to_string();
        rows.push(Choice {
            label,
            detail: iso.clone(),
            value: keyword.map_or(iso, str::to_owned),
            icon: Icon::Calendar,
            location: None,
        });
    };
    if query.starts_with(|c: char| c.is_ascii_digit()) {
        // Once the year is entered, suggest month starts. Once a month is
        // entered, complete only days that actually occur in that month.
        let Some(year) = query.get(..4).and_then(|s| s.parse::<i32>().ok()) else {
            for delta in 0..7 {
                let day = today - TimeDelta::days(delta);
                if day.to_string().starts_with(query) {
                    add(day, day.format("%A, %B %-d").to_string(), None);
                }
            }
            return rows;
        };
        let (months, days) = if query.len() >= 7 {
            let Some(month) = query.get(5..7).and_then(|s| s.parse::<u32>().ok()) else {
                return rows;
            };
            (month..=month, 31)
        } else {
            (1..=12, 1)
        };
        for month in months {
            for day in 1..=days {
                if let Some(date) = NaiveDate::from_ymd_opt(year, month, day)
                    && date.to_string().starts_with(query)
                {
                    add(date, date.format("%A, %B %-d").to_string(), None);
                }
            }
        }
    } else {
        let suggestions = [
            ("Today", Some("today"), today),
            ("Yesterday", Some("yesterday"), today - TimeDelta::days(1)),
            ("Tomorrow", Some("tomorrow"), today + TimeDelta::days(1)),
            ("One week ago", None, today - TimeDelta::weeks(1)),
            ("One month ago", None, today - Months::new(1)),
            ("Start of this month", None, today.with_day(1).unwrap()),
            ("Start of this year", None, today.with_ordinal(1).unwrap()),
        ];
        let mut matches: Vec<_> = suggestions
            .into_iter()
            .filter_map(|(label, keyword, date)| {
                rank(&label.to_lowercase(), query).map(|score| (score, label, keyword, date))
            })
            .collect();
        matches.sort_by_key(|item| item.0);
        for (_, label, keyword, date) in matches {
            add(date, label.into(), keyword);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::super::query::Query;
    use super::*;
    use crate::database::Collection;

    fn choices(w: &Workspace, name: &str, partial: &str) -> Vec<Choice> {
        let items = Locations::default().choices(w, name, partial);
        (0..items.len()).map(|i| items.get(w, i).unwrap()).collect()
    }

    #[test]
    fn location_queries_share_the_index_until_workspace_invalidation() {
        let mut w = Workspace::default();
        let id = w.add_page("Coffee break", None);
        let mut search = super::super::Search::default();
        let cache = &mut search.completion.locations;
        let first = cache.matching(&w, "cb", false);
        let next = cache.matching(&w, "Coffee b", true);
        assert_eq!(first.get(&w, 0).unwrap().location, Some(id));
        let (Items::Places { index: a, .. }, Items::Places { index: b, .. }) = (&first, &next)
        else {
            panic!()
        };
        assert!(std::sync::Arc::ptr_eq(a, b));
        w.pages.get_mut(&id).unwrap().title = "Tea".into();
        search.invalidate();
        let cache = &mut search.completion.locations;
        assert_eq!(cache.matching(&w, "Coffee", false).len(), 0);
        assert_eq!(cache.matching(&w, "Tea", false).len(), 1);
    }

    #[test]
    fn keyword_suggestions_use_supported_operator_spellings() {
        let w = Workspace::default();
        for (name, items) in [("type", TYPES), ("is", STATES)] {
            let results = choices(&w, name, "");
            assert_eq!(results.len(), items.len());
            for (result, (_, keyword, _)) in results.iter().zip(items) {
                assert_eq!(&result.value, keyword);
                assert!(Query::parse(&result.detail).unwrap().filtered());
            }
        }
        for (name, prefix, value) in [
            ("type", "check", "checklist"),
            ("type", "DATA", "database"),
            ("is", "unche", "unchecked"),
            ("is", "che", "checked"),
        ] {
            assert_eq!(choices(&w, name, prefix)[0].value, value);
        }
        assert!(choices(&w, "from", "").is_empty());
    }

    #[test]
    fn locations_use_exact_escaped_names_or_unique_ids_and_skip_trash() {
        let mut w = Workspace::default();
        let root = w.add_page("Winter projects", None);
        let nested = w.add_page(r#"A "quote" \ memo"#, Some(root));
        let duplicate = w.add_page("Invoices", Some(root));
        let deleted = w.add_page("Hidden", None);
        w.add_page("Invoices", Some(deleted));
        w.pages.get_mut(&deleted).unwrap().trashed = true;
        let mut db = Collection::new("Orders");
        let record = db.add_record(&mut w.pages, "INVOICES");
        let db_id = db.id;
        w.collections.insert(db_id, db);
        assert_eq!(choices(&w, "in", "wp")[0].location, Some(root));
        let quoted = choices(&w, "in", "uot").remove(0);
        assert_eq!(quoted.location, Some(nested));
        assert_eq!(quoted.value, r#""A \"quote\" \\ memo""#);
        assert!(
            Query::parse(&format!("in:{}", quoted.value))
                .unwrap()
                .filtered()
        );
        let rows = choices(&w, "in", "Invoice");
        assert_eq!(rows.len(), 2);
        for id in [duplicate, record] {
            let row = rows.iter().find(|r| r.location == Some(id)).unwrap();
            assert_eq!(row.value, id.to_string());
        }
        assert!(rows.iter().any(|r| r.detail.contains("Orders")));
        w.library.trashed_databases.insert(db_id);
        let rows = choices(&w, "in", "Invoice");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value, "\"Invoices\"");
        assert!(choices(&w, "in", "Orders").is_empty());
    }

    #[test]
    fn relative_dates_stay_relative_and_iso_prefixes_respect_leap_years() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        let yesterday = dates(today, "yest").remove(0);
        assert_eq!(yesterday.value, "yesterday");
        assert_eq!(yesterday.detail, "2024-02-29");
        let days = dates(today, "2024-02-2");
        assert_eq!(days.len(), 10);
        assert_eq!(days[9].value, "2024-02-29");
        assert!(dates(today, "2025-02-29").is_empty());
        assert_eq!(dates(today, "2025-1").len(), 3);
    }
}
