use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub notes: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub page: usize,
    pub region: Option<[u16; 4]>,
    pub text: String,
}

impl State {
    pub fn search_text(&self) -> String {
        self.notes
            .iter()
            .map(|note| note.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A block reference follows the original through moves. A directly imported
/// PDF lives in the excerpt block's own attachment instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt {
    pub source: Option<crate::model::Id>,
    pub page: usize,
    pub region: [u16; 4],
}

impl Default for Excerpt {
    fn default() -> Self {
        Self {
            source: None,
            page: 1,
            region: Self::FULL,
        }
    }
}

impl Excerpt {
    pub const FULL: [u16; 4] = [0, 0, 10000, 10000];

    pub fn search_text(&self) -> String {
        format!("PDF excerpt · Page {}", self.page)
    }

    pub(crate) fn valid(&self) -> bool {
        let [x0, y0, x1, y1] = self.region;
        self.page > 0 && x0 < x1 && y0 < y1 && x1 <= 10000 && y1 <= 10000
    }
}
