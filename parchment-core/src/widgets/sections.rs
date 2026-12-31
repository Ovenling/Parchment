use super::{Id, Page};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub panels: Vec<Page>,
    pub active: usize,
    pub weights: Vec<f32>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            panels: vec![Page::new(""), Page::new("")],
            active: 0,
            weights: vec![1.0, 1.0],
        }
    }
}

impl State {
    pub fn search_text(&self) -> String {
        let mut text = String::new();
        for p in &self.panels {
            text.push_str(&p.title);
            text.push('\n');
            for b in &p.blocks {
                text.push_str(&super::block_text(b));
                text.push('\n');
            }
        }
        text
    }

    pub fn reveal(&mut self, id: Id) -> Option<&mut Page> {
        self.active = self
            .panels
            .iter()
            .position(|p| p.find_block(|b| b.id == id).is_some())?;
        self.panels.get_mut(self.active)
    }
}
