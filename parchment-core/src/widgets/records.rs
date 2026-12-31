//! Keep order and identity, never a second copy of the records.
use crate::model::Id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub database: Option<Id>,
    pub records: Vec<Id>,
    pub differences_only: bool,
}

impl Comparison {
    pub fn search_text(&self) -> String {
        String::new()
    }

    pub(crate) fn valid(&self) -> bool {
        (self.database.is_some() || self.records.is_empty())
            && self.records.iter().collect::<BTreeSet<_>>().len() == self.records.len()
    }
}
