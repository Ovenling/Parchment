use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub before: String,
    pub after: String,
}

impl State {
    pub fn search_text(&self) -> String {
        format!("{}\n{}", self.before, self.after)
    }
}
