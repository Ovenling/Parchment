//! Bookmark URL parsing and identity checks shared by storage and the editor.
use crate::model::{Block, BlockKind};
use url::Url;

pub fn bookmark_url(text: &str) -> Option<Url> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        || rest.starts_with('/')
        || text
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return None;
    }
    Url::parse(text)
        .ok()
        .filter(|url| url.has_host() && url.username().is_empty() && url.password().is_none())
}

pub fn matches(block: &Block, url: &str) -> bool {
    block.kind == BlockKind::Bookmark
        && bookmark_url(&block.text.plain()).is_some_and(|current| current.as_str() == url)
}
