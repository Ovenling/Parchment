//! Keep the original source, including incomplete edits, whitespace and key order.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub source: String,
}

impl State {
    pub fn search_text(&self) -> String {
        self.source.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_drafts_survive_storage_and_remain_searchable() {
        let state = State {
            source: "{\n  \"未完成\": ".into(),
        };
        let restored: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(restored.search_text(), state.source);
    }
}
