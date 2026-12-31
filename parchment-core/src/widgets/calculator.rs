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
