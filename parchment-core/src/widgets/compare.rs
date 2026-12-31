use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub split: f32,
    pub zoom: f32,
    pub pan: [f32; 2],
}

impl Default for State {
    fn default() -> Self {
        Self {
            split: 0.5,
            zoom: 1.0,
            pan: [0.0; 2],
        }
    }
}

impl State {
    pub fn search_text(&self) -> String {
        String::new()
    }
}
