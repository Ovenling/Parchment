//! A layout's persisted FTS row includes every panel. A type filter must
//! instead match the words in one eligible child. The same small auxiliary
//! index can restrict a Files property to just the names of its PDF files.
use super::*;
use crate::storage::search_terms;

pub(super) fn merge(
    query: &str,
    mut extra: Vec<SearchHit>,
    hits: &mut Vec<SearchHit>,
) -> Result<()> {
    if extra.is_empty() {
        return Ok(());
    }
    let titles = hits.iter().take_while(|h| h.block.is_none()).count();
    let available = SEARCH_LIMIT - titles;
    if available == 0 {
        return Ok(());
    }
    crate::security::initialize()?;
    let mut index = rusqlite::Connection::open_in_memory()?;
    let tx = index.transaction()?;
    tx.execute_batch("CREATE VIRTUAL TABLE detail USING fts5(text)")?;
    {
        let mut insert = tx.prepare("INSERT INTO detail(rowid,text) VALUES(?1,?2)")?;
        for (i, item) in extra.iter_mut().enumerate() {
            insert.execute(rusqlite::params![
                i as i64,
                std::mem::take(&mut item.preview)
            ])?;
        }
    }
    tx.commit()?;
    let mut select = index.prepare(
        "SELECT rowid, snippet(detail, 0, '', '', '…', 16) FROM detail
         WHERE detail MATCH ?1 ORDER BY rank LIMIT ?2",
    )?;
    // Reserve space for hits from both the primary and auxiliary indexes.
    let limit = available - (hits.len() - titles).min(available / 2);
    let mut rows = select.query(rusqlite::params![search_terms(query), limit as i64])?;
    let mut matched = Vec::new();
    let mut properties = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let candidate = &extra[row.get::<_, i64>(0)? as usize];
        if let Some(field) = candidate.property
            && !properties.insert((candidate.page, field))
        {
            continue;
        }
        matched.push(SearchHit {
            page: candidate.page,
            block: candidate.block,
            property: candidate.property,
            preview: row.get(1)?,
        });
    }
    hits.truncate(SEARCH_LIMIT - matched.len());
    hits.extend(matched);
    Ok(())
}
