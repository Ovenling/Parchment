use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Tool {
    #[default]
    Pen,
    Arrow,
    Box,
    Oval,
    Text,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub tool: Tool,
    pub points: Vec<[f32; 2]>,
    pub color: [u8; 3],
    pub weight: f32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct State {
    pub marks: Vec<Mark>,
}

impl State {
    pub fn search_text(&self) -> String {
        self.marks
            .iter()
            .filter(|m| m.tool == Tool::Text)
            .map(|m| m.label.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}
