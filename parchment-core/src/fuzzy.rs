//! Shared title and task matching. Lowercase candidates and queries before
//! ranking. Ctrl+K also supplies the result of the SQLite word-prefix search.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Rank {
    Exact,
    Prefix,
    Words,
    Substring(usize),
    Initials,
    Subsequence { gaps: usize, start: usize },
    Typo,
}

pub fn rank(
    title: &str,
    query: &str,
    compact: &str,
    len: usize,
    matches_words: bool,
) -> Option<Rank> {
    if title == query {
        return Some(Rank::Exact);
    }
    if title.starts_with(query) {
        return Some(Rank::Prefix);
    }
    if matches_words {
        return Some(Rank::Words);
    }
    if let Some((before, _)) = title.split_once(query) {
        return Some(Rank::Substring(before.chars().count()));
    }
    if len < 2 {
        return None;
    }
    let words = || {
        title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
    };
    if words()
        .filter_map(|w| w.chars().next())
        .take(len)
        .eq(compact.chars())
    {
        return Some(Rank::Initials);
    }
    let mut chars = title.chars().enumerate();
    let mut start = None;
    let mut end = 0;
    for needle in compact.chars() {
        let Some((i, _)) = chars.find(|&(_, c)| c == needle) else {
            // A single typo is too permissive for very short queries.
            return (len >= 4 && (one_edit(query, title) || words().any(|w| one_edit(compact, w))))
                .then_some(Rank::Typo);
        };
        start.get_or_insert(i);
        end = i;
    }
    let start = start?;
    Some(Rank::Subsequence {
        gaps: end + 1 - start - len,
        start,
    })
}

// A single insertion, deletion, substitution or transposition. Only the
// suffixes at the first mismatch need comparing, even for a long title.
fn one_edit(left: &str, right: &str) -> bool {
    let mut a = left.chars();
    let mut b = right.chars();
    loop {
        let (before_a, before_b) = (a.as_str(), b.as_str());
        let (x, y) = (a.next(), b.next());
        if x != y {
            return a.as_str() == b.as_str()
                || a.as_str() == before_b
                || b.as_str() == before_a
                || (a.next() == y && b.next() == x && a.as_str() == b.as_str());
        }
        if x.is_none() {
            return true;
        }
    }
}
