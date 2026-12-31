use super::{BlockKind, Id, Kind, Page, Widget, Workspace, new_id};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    pub group: Id,
    pub name: String,
    pub body: String,
}

impl Default for Synced {
    fn default() -> Self {
        Self {
            group: new_id(),
            name: String::new(),
            body: String::new(),
        }
    }
}

/// A saved template can predate edits to a linked block. Prefer the live
/// copy, falling back to the saved text if the last copy has been deleted.
pub fn refresh_synced(page: &mut Page, workspace: &Workspace) {
    if page
        .find_block(|b| b.kind == BlockKind::Widget(Kind::Synced))
        .is_none()
    {
        return;
    }
    page.visit_blocks_mut(&mut |b| {
        if let Some(Widget::Synced(saved)) = b.widget.as_deref()
            && let Some(live) = workspace.pages.values().find_map(|page| {
                page.find_block(|block| {
                    matches!(block.widget.as_deref(), Some(Widget::Synced(s)) if s.group == saved.group)
                })
            })
        {
            b.widget.clone_from(&live.widget);
        }
    });
}

impl Synced {
    pub fn search_text(&self) -> String {
        format!("{}\n{}", self.name, self.body)
    }

    pub fn propagate(&self, workspace: &mut Workspace) {
        for page in workspace.pages.values_mut() {
            page.visit_blocks_mut(&mut |b| {
                if matches!(b.widget.as_deref(), Some(Widget::Synced(other)) if other.group == self.group && other != self) {
                    b.widget = Some(Arc::new(Widget::Synced(self.clone())));
                }
            });
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Display {
    #[default]
    List,
    Cards,
    Tree,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub mode: Display,
}
impl Index {
    pub fn search_text(&self) -> String {
        String::new()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Backlinks {}
impl Backlinks {
    pub fn search_text(&self) -> String {
        String::new()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    Open,
    Done,
    Tasks,
    Headings,
    Text,
    Code,
    Files,
    Workspace,
    Saved(Id),
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Query {
    pub filter: Filter,
    pub search: String,
}
impl Query {
    pub fn expression<'a>(&'a self, w: &'a Workspace) -> Option<Result<&'a str, &'static str>> {
        match self.filter {
            Filter::Workspace => Some(Ok(self.search.as_str())),
            Filter::Saved(id) => Some(
                w.library
                    .searches
                    .get(&id)
                    .map(|s| s.query.as_str())
                    .ok_or("This saved search was removed. Choose another search."),
            ),
            _ => None,
        }
    }

    pub fn search_text(&self) -> String {
        String::new()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Footnotes {
    pub notes: BTreeMap<Id, String>,
}
impl Footnotes {
    pub fn search_text(&self) -> String {
        self.notes.values().cloned().collect::<Vec<_>>().join("\n")
    }
}

#[test]
fn shared_edits_reach_nested_copies_and_later_template_uses() -> anyhow::Result<()> {
    use super::{Block, block_text};
    let mut workspace = Workspace::default();
    let owner = workspace.add_page("One", None);
    let other = workspace.add_page("Two", None);
    let mut shared = Synced {
        body: "First".into(),
        ..Default::default()
    };
    let mut block = Block::of(BlockKind::Widget(Kind::Synced));
    block.widget = Some(Arc::new(Widget::Synced(shared.clone())));
    workspace
        .pages
        .get_mut(&owner)
        .unwrap()
        .blocks
        .push(block.clone());
    let template = workspace.save_template(owner, "Copy", false)?;
    let mut tabs = Block::of(BlockKind::Widget(Kind::Tabs));
    block.id = new_id();
    Arc::make_mut(tabs.widget.as_mut().unwrap()).panels_mut()[1]
        .blocks
        .push(block);
    let page = workspace.pages.get_mut(&other).unwrap();
    page.blocks.push(tabs);
    page.blocks.push(Block::of(BlockKind::Widget(Kind::Synced)));

    shared.body = "Second".into();
    shared.propagate(&mut workspace);
    let copy = workspace.use_template(template, None)?;
    for id in [owner, other, copy] {
        assert!(
            workspace.pages[&id]
                .find_block(|b| {
                    matches!(b.widget.as_deref(), Some(Widget::Synced(s)) if s == &shared)
                })
                .is_some()
        );
    }
    assert_eq!(block_text(&workspace.pages[&other].blocks[2]).trim(), "");
    workspace.validate()
}
