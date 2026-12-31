//! Chat cards resolve workspace IDs at display time. Only explicit UI actions
//! may navigate, write data, or open a browser. A model can only propose a card.
use super::*;
use crate::model::{Block, Page};
use egui::{Label, ScrollArea, vec2};
use serde::{Deserialize, Serialize};

mod actions;
mod cards;
mod controls;
pub(super) use controls::options;
mod data;
mod media;
mod notes;
mod presentation;
#[cfg(test)]
mod tests;

pub(super) use actions::diff;
pub(super) use cards::{Card, Content};
pub(super) use data::Cache;
pub(super) use presentation::{INSTRUCTIONS, definition, present};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Spec {
    pub kind: String,
    pub id: Option<Id>,
    pub ids: Vec<Id>,
    pub view: Option<String>,
    pub layout: Option<String>,
    pub columns: Vec<String>,
    pub filters: Vec<Rule>,
    pub sorts: Vec<SortRule>,
    pub group_by: Option<String>,
    pub property: Option<String>,
    pub operation: Option<String>,
    pub limit: Option<usize>,
    pub title: Option<String>,
    pub query: Option<String>,
    pub snapshot: Option<bool>,
    pub page: Option<usize>,
    pub region: Option<[f32; 4]>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub text: Option<String>,
    pub format: Option<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub(super) struct Rule {
    pub property: String,
    pub op: String,
    #[serde(default)]
    pub value: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub(super) struct SortRule {
    pub property: String,
    #[serde(default)]
    pub descending: bool,
}

pub(super) enum Action {
    Open(Id),
    Block(Id),
    Shortcut(Id, menu::PageOpen),
    External(String),
    Expand(Box<Spec>),
    SaveView(Id, Box<crate::database::View>),
    Insert(Box<Spec>),
    Task(Id, bool),
    Pdf(Id, usize),
    Generate(Box<Spec>),
    Search(String),
    Popout(Box<Card>),
}

impl Spec {
    pub(super) fn database(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "database" | "metric" | "chart" | "calendar" | "timeline" | "progress"
        )
    }
    fn block(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "block" | "pdf" | "bookmark" | "code" | "equation"
        ) && self.id.is_some()
    }
    fn target(&self) -> Result<Id> {
        self.id.context("This card needs a workspace item.")
    }
    fn page_ref<'a>(&self, w: &'a Workspace) -> Result<&'a Page> {
        let id = self.target()?;
        w.pages
            .get(&id)
            .filter(|_| !w.is_hidden(id))
            .context("Page unavailable")
    }
    fn source<'a>(&self, w: &'a Workspace) -> Result<(&'a Page, &'a Block)> {
        let id = self.target()?;
        let page = w
            .block_owner(id)
            .and_then(|p| w.pages.get(&p))
            .context("Block unavailable")?;
        Ok((
            page,
            page.find_block(|b| b.id == id)
                .context("Block unavailable")?,
        ))
    }
    fn count(&self, ui: &Ui) -> usize {
        self.limit
            .unwrap_or(if ui.available_width() > 500. { 30 } else { 5 })
            .clamp(1, 100)
    }
    fn title<'a>(&'a self, w: &'a Workspace) -> &'a str {
        if let Some(id) = self.id {
            if !w.is_hidden(id) && (w.pages.contains_key(&id) || w.collections.contains_key(&id)) {
                return w.item_name(id);
            }
            if let Ok((p, _)) = self.source(w) {
                return p.display_title();
            }
        }
        self.title.as_deref().unwrap_or(match self.kind.as_str() {
            "search" => "Search results",
            "tasks" => "Tasks",
            "gallery" => "Gallery",
            "tree" => "Page tree",
            "graph" => "Relationships",
            "generated" => "Draft",
            "comparison" => "Comparison",
            "diff" => "Changes",
            "equation" => "Equation",
            _ => "Workspace",
        })
    }
    fn go(&self) -> Option<Action> {
        self.id.map(|id| {
            if self.block() {
                if self.kind == "pdf" {
                    Action::Pdf(id, self.page.unwrap_or(1))
                } else {
                    Action::Block(id)
                }
            } else {
                Action::Open(id)
            }
        })
    }
    pub(super) fn fence(&self) -> String {
        let mut v = serde_json::to_value(self).expect("serializable card");
        if let Some(fields) = v.as_object_mut() {
            fields.retain(|_, v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty));
        }
        format!("\x60\x60\x60parchment\n{v}\n\x60\x60\x60")
    }
}
fn short(text: &str, n: usize) -> String {
    let mut it = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((i, _)) = it.char_indices().nth(n) {
        it.truncate(i);
        it.push('…');
    }
    it
}
const KINDS: &[&str] = &[
    "page",
    "database",
    "block",
    "record",
    "property",
    "tasks",
    "chart",
    "metric",
    "calendar",
    "timeline",
    "gallery",
    "pdf",
    "code",
    "diff",
    "search",
    "tree",
    "graph",
    "bookmark",
    "equation",
    "progress",
    "comparison",
    "generated",
];

pub(super) fn parse(s: &str) -> Result<Spec> {
    ensure!(s.len() <= 128 * 1024, "Embed exceeds 128 KiB");
    let spec: Spec = serde_json::from_str(s)?;
    ensure!(KINDS.contains(&spec.kind.as_str()), "Unknown chat embed");
    ensure!(
        spec.filters.len() <= 32
            && spec.sorts.len() <= 32
            && spec.columns.len() <= 64
            && spec.ids.len() <= 100
            && spec.rows.len() <= 500
            && spec.rows.iter().all(|r| r.len() <= 65),
        "Too many items for a chat embed"
    );
    if let Some(n) = spec.limit {
        ensure!((1..=100).contains(&n), "Use a limit of 1 to 100");
    }
    if let Some(n) = spec.page {
        ensure!((1..=100_000).contains(&n), "Invalid PDF page");
    }
    if let Some([l, t, r, b]) = spec.region {
        ensure!(
            0. <= l && l < r && r <= 1. && 0. <= t && t < b && b <= 1.,
            "Invalid PDF region"
        );
    }
    Ok(spec)
}
