//! Match Ctrl+K against titles only. Never load page bodies, icons or covers
//! for the fuzzy scan. The existing FTS index preserves token matching across
//! accents and out-of-order words.
use std::collections::BinaryHeap;

use super::{Connection, Id, Result, SearchHit};
use crate::fuzzy::rank;

struct Entry {
    row: i64,
    id: Id,
    title: String,
    lower: String,
    chars: usize,
}

struct Titles {
    version: (i64, u64),
    entries: Vec<Entry>,
}

#[derive(Default)]
pub(super) struct Cache(std::cell::RefCell<Option<Titles>>);

impl Cache {
    pub(super) fn find(
        &self,
        connection: &Connection,
        query: &str,
        terms: &str,
        limit: usize,
        visible: &impl Fn(&Id) -> bool,
    ) -> Result<Vec<SearchHit>> {
        let query = query.trim().to_lowercase();
        let compact: String = query.split_whitespace().collect();
        let len = compact.chars().count();
        // A connection's data_version sees external saves (including the
        // background writer). total_changes covers this connection's writes.
        let version = (
            connection.pragma_query_value(None, "data_version", |r| r.get::<_, i64>(0))?,
            connection.total_changes(),
        );
        let mut cache = self.0.borrow_mut();
        if cache.as_ref().is_none_or(|c| c.version != version) {
            let mut statement = connection.prepare(
                "SELECT rowid,id,title FROM pages WHERE trashed=0 AND title<>'' ORDER BY rowid",
            )?;
            let mut rows = statement.query([])?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                let title: String = row.get(2)?;
                let lower = title.trim().to_lowercase();
                let chars = lower.chars().count();
                entries.push(Entry {
                    row: row.get(0)?,
                    id: Id::parse_str(row.get_ref(1)?.as_str()?)?,
                    title,
                    lower,
                    chars,
                });
            }
            *cache = Some(Titles { version, entries });
        }
        // Keep SQLite's accent and token semantics. Walk sorted rowids alongside
        // the cached title list without allocating a new set of matching titles.
        let mut words = connection.prepare_cached(
            "SELECT rowid FROM title_search WHERE title_search MATCH ?1 ORDER BY rowid",
        )?;
        let mut hits = words.query([terms])?;
        let mut advance = || hits.next()?.map(|r| r.get::<_, i64>(0)).transpose();
        let mut matched = advance()?;
        let mut best = BinaryHeap::with_capacity(limit + 1);
        for entry in &cache.as_ref().unwrap().entries {
            while matched.is_some_and(|n| n < entry.row) {
                matched = advance()?;
            }
            if let Some(rank) = rank(
                &entry.lower,
                &query,
                &compact,
                len,
                matched == Some(entry.row),
            ) && visible(&entry.id)
            {
                best.push((rank, entry.chars, &entry.lower, entry.id, &entry.title));
                if best.len() > limit {
                    best.pop();
                }
            }
        }
        Ok(best
            .into_sorted_vec()
            .into_iter()
            .map(|(_, _, _, page, title)| SearchHit {
                page,
                block: None,
                property: None,
                preview: title.clone(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::RichText, storage::Store};

    #[test]
    fn titles_refresh_after_own_and_other_connection_writes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("titles.sqlite3");
        let (mut db, empty, _) = Store::open(&path)?;
        let mut current = empty.clone();
        let id = current.add_page("Pineapple", None);
        db.save(&empty, &current, None)?;
        assert_eq!(db.search("pine")?[0].page, id);
        let mut next = current.clone();
        next.pages.get_mut(&id).unwrap().title = "Cherries".into();
        db.save(&current, &next, None)?;
        assert!(db.search("pine")?.is_empty());
        assert_eq!(db.search("cherries")?[0].page, id);
        let (mut other, old, _) = Store::open(&path)?;
        other.save(&old, &current, None)?;
        assert!(db.search("cherries")?.is_empty());
        assert_eq!(db.search("pine")?[0].page, id);
        Ok(())
    }

    #[test]
    fn direct_titles_beat_abbreviations_and_typos_without_fuzzy_body_matches() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let (mut store, empty, _) = Store::open(&directory.path().join("notes.sqlite3"))?;
        let mut workspace = empty.clone();
        let loose = workspace.add_page("Part of today", None);
        let initials = workspace.add_page("Plan Of Day", None);
        let prefix = workspace.add_page("Podcast", None);
        let exact = workspace.add_page("Pod", None);
        let word = workspace.add_page("My pod", None);
        let other = workspace.add_page("Inbox", None);
        let block = &mut workspace.pages.get_mut(&other).unwrap().blocks[0];
        block.text = RichText::from_plain("Listen to podcasts");
        let id = block.id;
        store.save(&empty, &workspace, None)?;

        let hits = store.search("POD")?;
        assert_eq!(
            hits.iter().map(|hit| hit.page).collect::<Vec<_>>(),
            [exact, prefix, word, initials, loose, other],
        );
        assert_eq!(hits.last().unwrap().block, Some(id));
        for query in ["pdcst", "podacst", "podcazt", "poodcast"] {
            let hits = store.search(query)?;
            assert_eq!(hits.len(), 1, "{query}");
            assert_eq!((hits[0].page, hits[0].block), (prefix, None));
        }
        assert!(store.search("   ")?.is_empty());
        Ok(())
    }

    #[test]
    fn unicode_titles_keep_word_search_and_hidden_pages_do_not_consume_the_limit() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let (mut store, empty, _) = Store::open(&directory.path().join("notes.sqlite3"))?;
        let mut workspace = empty.clone();
        let hidden = workspace.add_page("Hidden", None);
        workspace.pages.get_mut(&hidden).unwrap().trashed = true;
        for _ in 0..101 {
            workspace.add_page("ЗП", Some(hidden));
        }
        let project = workspace.add_page("Зимние проекты", None);
        let drink = workspace.add_page("Café menus", None);
        store.save(&empty, &workspace, None)?;
        let hidden = workspace.hidden_pages();
        let hits = store.search_visible("зп", |id| !hidden.contains(id))?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, project);
        assert_eq!(store.search("ЗМНПР")?[0].page, project);
        assert_eq!(store.search("men cafe")?[0].page, drink);
        assert_eq!(store.search("ЗП")?.len(), 100);
        Ok(())
    }
}
