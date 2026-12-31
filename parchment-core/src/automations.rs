//! Local, trigger-driven changes. Rules and execution checkpoints live with the notebook.
use crate::{
    database::{Filter, Schedule, Value},
    model::{Id, Workspace, new_id},
};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod actions;
mod engine;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Automations {
    pub rules: Vec<Rule>,
    pub history: Vec<Run>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: Id,
    pub name: String,
    pub database: Id,
    pub enabled: bool,
    pub trigger: Trigger,
    pub conditions: Vec<Filter>,
    pub actions: Vec<Action>,
    pub since: NaiveDateTime,
    pub last: BTreeMap<Id, NaiveDateTime>,
}
impl Rule {
    pub fn new(database: Id, now: NaiveDateTime) -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            database,
            enabled: true,
            trigger: Trigger::Created,
            conditions: vec![],
            actions: vec![],
            since: now,
            last: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Trigger {
    Created,
    Changed(Id),
    Date(Id),
    Scheduled(Schedule),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Set { property: Id, value: Option<Value> },
    Create { database: Id, title: String },
    Template(Id),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub rule: Id,
    pub name: String,
    pub database: Id,
    pub record: Option<Id>,
    pub at: NaiveDateTime,
    pub success: bool,
    pub message: String,
}

impl Automations {
    pub fn restore_checkpoints(&mut self, current: &Self) {
        for rule in &mut self.rules {
            if let Some(newer) = current
                .rules
                .iter()
                .find(|r| r.id == rule.id && r.trigger == rule.trigger)
            {
                for (&id, &time) in &newer.last {
                    rule.last
                        .entry(id)
                        .and_modify(|t| *t = (*t).max(time))
                        .or_insert(time);
                }
            }
        }
        self.history.clone_from(&current.history);
    }
}
