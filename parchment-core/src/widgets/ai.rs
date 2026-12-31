use super::{Block, Widget};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub instructions: String,
    pub result: Option<String>,
    /// Keep an unsent or failed edit visible across app restarts.
    pub edited: bool,
}

pub fn ai_instructions(block: &Block) -> Option<&str> {
    match block.widget.as_deref()? {
        Widget::Ai(s) => Some(&s.instructions),
        _ => None,
    }
}

pub fn set_ai_result(block: &mut Block, result: String) {
    if let Some(Widget::Ai(state)) = block.widget.as_mut().map(Arc::make_mut) {
        state.result = Some(result);
        state.edited = false;
    }
}

impl State {
    pub(super) fn search_text(&self) -> String {
        if let Some(result) = &self.result {
            format!("{}\n{result}", self.instructions)
        } else {
            self.instructions.clone()
        }
    }
}
