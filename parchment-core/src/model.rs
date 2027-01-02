use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::database::{Collection, validate_collections};

mod duplicate;
mod library;
mod links;
mod mind_map;
mod navigation;
mod shared;
pub use crate::storage::Media;
pub(crate) use duplicate::remap_locations;
pub use duplicate::{Bundle, MergePreview, remap_blocks};
pub use library::{DailyNotes, Deletion, Library, Pattern, SavedSearch, Template};
pub use mind_map::{MapNode, MindMap};
pub use navigation::DropPosition;
pub use shared::SharedMap;

pub type Id = Uuid;

pub fn new_id() -> Id {
    Uuid::new_v4()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub pages: SharedMap<Page>,
    pub collections: SharedMap<Collection>,
    #[serde(default)]
    pub library: Library,
}

impl Workspace {
    pub fn page_parents(&self) -> BTreeMap<Id, Id> {
        self.pages
            .values()
            .filter_map(|page| page.parent.map(|parent| (page.id, parent)))
            .collect()
    }

    pub fn hidden_pages(&self) -> BTreeSet<Id> {
        let mut hidden = BTreeSet::new();
        let mut pending: Vec<_> = self
            .pages
            .values()
            .filter(|page| page.trashed)
            .map(|page| page.id)
            .collect();
        // Keep the original per-page trash flags so restoring a database
        // doesn't also restore records deleted before it went into Trash.
        for id in &self.library.trashed_databases {
            if let Some(db) = self.collections.get(id) {
                pending.extend(db.records.keys().copied());
            }
        }
        if pending.is_empty() {
            return hidden;
        }
        let mut children: BTreeMap<Id, Vec<Id>> = BTreeMap::new();
        for page in self.pages.values() {
            if let Some(parent) = page.parent {
                children.entry(parent).or_default().push(page.id);
            }
        }
        while let Some(page) = pending.pop() {
            if hidden.insert(page)
                && let Some(descendants) = children.get(&page)
            {
                pending.extend(descendants);
            }
        }
        hidden
    }

    pub fn parent(&self, child: Id) -> Option<Id> {
        self.pages.get(&child)?.parent
    }

    /// Reparenting removes an explicit child block from its former parent.
    /// A sidebar-only child leaves its parent's content untouched.
    pub fn can_detach(&self, child: Id) -> bool {
        let Some(page) = self.pages.get(&child) else {
            return false;
        };
        !page.locked
            && !page
                .parent
                .and_then(|id| self.pages.get(&id))
                .is_some_and(|old| {
                    old.locked
                        && old
                            .find_block(|b| b.kind == (BlockKind::ChildPage { page: child }))
                            .is_some()
                })
    }

    /// Move a page in the hierarchy. Only an explicit editor action inserts a
    /// ChildPage block. Ordinary links to the moved page remain valid anywhere.
    pub fn set_parent(&mut self, child: Id, parent: Option<Id>) -> bool {
        let Some(page) = self.pages.get(&child) else {
            return false;
        };
        if page.parent == parent
            || !self.can_detach(child)
            || parent.is_some_and(|id| {
                id == child || !self.pages.contains_key(&id) || self.ancestors(id).contains(&child)
            })
        {
            return false;
        }
        if let Some(old) = page.parent.and_then(|id| self.pages.get_mut(&id)) {
            old.remove_blocks(|kind| kind == (BlockKind::ChildPage { page: child }));
        }
        self.pages.get_mut(&child).unwrap().parent = parent;
        true
    }

    pub fn ancestors(&self, mut id: Id) -> Vec<Id> {
        let mut seen = BTreeSet::from([id]);
        let mut ancestors = Vec::new();
        while let Some(parent) = self.parent(id) {
            if !seen.insert(parent) {
                break;
            }
            ancestors.push(parent);
            id = parent;
        }
        ancestors
    }

    pub fn is_hidden(&self, id: Id) -> bool {
        if self.collections.contains_key(&id) {
            return self.library.trashed_databases.contains(&id);
        }
        std::iter::once(id).chain(self.ancestors(id)).any(|page| {
            self.pages.get(&page).is_none_or(|p| p.trashed)
                || self.library.trashed_databases.iter().any(|db| {
                    self.collections
                        .get(db)
                        .is_some_and(|db| db.records.contains_key(&page))
                })
        })
    }

    pub fn add_page(&mut self, title: impl Into<String>, parent: Option<Id>) -> Id {
        let mut page = Page::new(title);
        page.parent = parent.filter(|id| self.pages.contains_key(id));
        let id = page.id;
        self.pages.insert(id, page);
        id
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_library()?;
        // Validation needs membership only. Reserve a slot per page and
        // reuse the panel stack across the entire traversal.
        let mut blocks = std::collections::HashSet::with_capacity(self.pages.len());
        let mut bodies = Vec::new();
        let mut placed = BTreeSet::new();
        let mut panels = BTreeSet::new();
        for (id, page) in &self.pages {
            ensure!(*id == page.id, "Page ID mismatch");
            if let Some(parent) = page.parent {
                ensure!(self.pages.contains_key(&parent), "Parent page is missing");
            }
            // Panel IDs identify local editors only. Child placements still
            // belong to the outer page and all block IDs are workspace-wide.
            bodies.push(page);
            while let Some(body) = bodies.pop() {
                if let Some(map) = &body.mind_map {
                    ensure!(body.id == *id, "A layout panel cannot be a mind map");
                    map.validate(&body.blocks)?;
                }
                for block in &body.blocks {
                    ensure!(blocks.insert(block.id), "Duplicate block ID");
                    ensure!(
                        block.callout_icon.is_none()
                            || matches!(block.kind, BlockKind::Callout { .. }),
                        "Unexpected callout icon"
                    );
                    if let Some(progress) = &block.progress {
                        ensure!(
                            block.kind == BlockKind::Progress && progress.valid(),
                            "Invalid progress source"
                        );
                    }
                    if !block.embedded_blocks.is_empty() {
                        ensure!(
                            matches!(block.kind, BlockKind::PageEmbed { page: Some(_) }),
                            "Block selection without an embedded page"
                        );
                    }
                    if let Some(schedule) = block.reminder {
                        ensure!(
                            matches!(block.kind, BlockKind::Checklist { .. }) && schedule.valid(),
                            "Invalid task schedule"
                        );
                    }
                    ensure!(
                        block.attachment.is_none()
                            || matches!(
                                block.kind,
                                BlockKind::Image { .. } | BlockKind::File | BlockKind::Widget(_)
                            ),
                        "Unexpected file on a non-attachment block"
                    );
                    ensure!(
                        block.secondary.is_none()
                            || matches!(
                                block.kind,
                                BlockKind::Widget(
                                    crate::widgets::Kind::Compare | crate::widgets::Kind::Qr
                                )
                            ),
                        "Unexpected second image on this block"
                    );
                    if let BlockKind::Widget(kind) = block.kind {
                        let Some(state) = block.widget.as_deref() else {
                            anyhow::bail!("Missing block settings");
                        };
                        ensure!(state.kind() == kind, "Inconsistent block settings");
                        match state {
                            crate::widgets::Widget::PdfExcerpt(s) => {
                                ensure!(
                                    s.valid() && (s.source.is_none() || block.attachment.is_none()),
                                    "Invalid PDF excerpt"
                                );
                            }
                            crate::widgets::Widget::RecordComparison(s) => {
                                ensure!(s.valid(), "Invalid record comparison");
                            }
                            _ => {}
                        }
                        if let crate::widgets::Widget::Gallery(gallery) = state {
                            let mut items = BTreeSet::new();
                            ensure!(
                                gallery.images.iter().all(|item| items.insert(item.id)),
                                "Duplicate image ID in gallery"
                            );
                        }
                        if matches!(
                            kind,
                            crate::widgets::Kind::Columns | crate::widgets::Kind::Tabs
                        ) {
                            ensure!(!state.panels().is_empty(), "Layout has no panels");
                        }
                        for panel in state.panels() {
                            ensure!(
                                panels.insert(panel.id) && !self.pages.contains_key(&panel.id),
                                "Duplicate panel ID"
                            );
                            bodies.push(panel);
                        }
                    } else {
                        ensure!(block.widget.is_none(), "Unexpected block settings");
                    }
                    if let BlockKind::ChildPage { page: child } = block.kind {
                        ensure!(
                            self.parent(child) == Some(*id),
                            "Invalid child page placement"
                        );
                        ensure!(placed.insert(child), "Duplicate child page placement");
                    }
                }
            }
        }
        // A deep import can have thousands of pages sharing each prefix.
        // Stop as soon as the remaining ancestry is known to be acyclic.
        let mut checked = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for (&id, page) in &self.pages {
            if page.parent.is_none() || checked.contains(&id) {
                continue;
            }
            let mut current = id;
            while let Some(parent) = self.parent(current) {
                if checked.contains(&current) {
                    break;
                }
                ensure!(seen.insert(current), "Page tree has a cycle");
                current = parent;
            }
            checked.extend(seen.iter().copied());
            seen.clear();
        }
        validate_collections(self)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub id: Id,
    /// Sidebar ownership is independent of optional inline child links.
    pub parent: Option<Id>,
    pub title: String,
    pub icon: Option<Arc<str>>,
    pub cover: Option<Media>,
    pub position: i64,
    pub blocks: Vec<Block>,
    pub mind_map: Option<MindMap>,
    pub trashed: bool,
    pub wide: bool,
    #[serde(default)]
    pub locked: bool,
}

impl Page {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            parent: None,
            title: title.into(),
            icon: None,
            cover: None,
            position: 0,
            blocks: vec![Block::of(BlockKind::Paragraph)],
            mind_map: None,
            trashed: false,
            wide: false,
            locked: false,
        }
    }

    pub fn find_block(&self, matches: impl Fn(&Block) -> bool + Copy) -> Option<&Block> {
        self.blocks.iter().find_map(|block| {
            if matches(block) {
                return Some(block);
            }
            block
                .widget
                .as_ref()?
                .panels()
                .iter()
                .find_map(|panel| panel.find_block(matches))
        })
    }

    /// Resolve specific IDs in reading order, including blocks in layout
    /// panels. Never expand a missing selection to the rest of the page.
    pub fn selected_blocks(&self, ids: &[Id]) -> Vec<&Block> {
        match ids {
            [] => Vec::new(),
            [id] => self.find_block(|b| b.id == *id).into_iter().collect(),
            _ => {
                let selected: BTreeSet<_> = ids.iter().copied().collect();
                let mut blocks = Vec::new();
                self.visit_blocks(&mut |block| {
                    if selected.contains(&block.id) {
                        blocks.push(block);
                    }
                });
                blocks
            }
        }
    }

    fn remove_blocks(&mut self, remove: impl Fn(BlockKind) -> bool + Copy) {
        for i in (0..self.blocks.len()).rev() {
            let block = &mut self.blocks[i];
            if remove(block.kind) {
                self.remove_block(i);
            } else if let Some(widget) = block.widget.as_mut().filter(|w| !w.panels().is_empty()) {
                for panel in Arc::make_mut(widget).panels_mut() {
                    panel.remove_blocks(remove);
                }
            }
        }
    }

    pub fn remove_block(&mut self, index: usize) {
        let removed = self.blocks.remove(index);
        let node = self
            .mind_map
            .as_mut()
            .map(|map| map.owners.remove(&removed.id).unwrap_or(map.root));
        if let Some(crate::widgets::Widget::Footnotes(section)) = removed.widget.as_deref() {
            for block in &mut self.blocks {
                block.text.runs.retain(|run| {
                    run.marks
                        .footnote
                        .is_none_or(|id| !section.notes.contains_key(&id))
                });
            }
        }
        let depth = removed.depth;
        for block in self.blocks[index..]
            .iter_mut()
            .filter(|b| self.mind_map.as_ref().map(|map| map.owner(b.id)) == node)
            .take_while(|b| b.depth > depth)
        {
            block.depth -= 1;
        }
        if self.blocks.is_empty() {
            self.blocks.push(Block::of(BlockKind::Paragraph));
        }
    }

    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            "Untitled"
        } else {
            &self.title
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub id: Id,
    pub depth: u8,
    pub kind: BlockKind,
    /// Page embeds store references only. Empty selects the entire page.
    /// Keep unresolved IDs so deleting the last source block cannot disclose
    /// other content and restoring it revives the reference.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_blocks: Vec<Id>,
    pub text: RichText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<TextColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callout_icon: Option<Arc<str>>,
    /// No override means the meter counts this block's own child tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Box<crate::widgets::progress::Source>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder: Option<crate::database::Schedule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<Arc<crate::widgets::Widget>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary: Option<Arc<Attachment>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<Arc<Attachment>>,
    pub bookmark: Option<Arc<BookmarkMetadata>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_bookmark: Option<Arc<PreviousBookmark>>,
}

/// Original local file, shared across edits and undo snapshots. Captions and
/// presentation settings live on the block so they can change independently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub bytes: Media,
}

/// The last successful preview while waiting for an accepted replacement URL.
/// Keep its original address distinct from the bookmark's current target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousBookmark {
    pub target: String,
    pub card: Arc<BookmarkMetadata>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkMetadata {
    /// Always the user-entered target, even when a site publishes a different og:url.
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    pub icon: Option<Arc<str>>,
    pub image: Option<BookmarkImage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkImage {
    /// Bounded JPEG or PNG thumbnail embedded in the block JSON.
    pub data: Arc<str>,
    pub alt: Option<String>,
}

impl Block {
    pub fn is_collapsed(&self) -> bool {
        self.kind.is_collapsed() || (self.kind.regular_heading() && self.folded)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_layout(mut blocks: Vec<Block>) -> Self {
        use crate::widgets::Kind;
        // The second tab is initially hidden. Operations must visit its
        // contents even if no UI was ever rendered for it.
        for kind in [Kind::Tabs, Kind::Columns] {
            let mut container = Self::of(BlockKind::Widget(kind));
            Arc::make_mut(container.widget.as_mut().unwrap()).panels_mut()[1].blocks = blocks;
            blocks = vec![container];
        }
        blocks.pop().unwrap()
    }

    pub fn of(kind: BlockKind) -> Self {
        Self {
            id: new_id(),
            depth: 0,
            kind,
            embedded_blocks: Vec::new(),
            text: RichText::default(),
            background: None,
            callout_icon: None,
            progress: None,
            folded: false,
            reminder: None,
            widget: match kind {
                BlockKind::Widget(kind) => Some(Arc::new(kind.create())),
                _ => None,
            },
            secondary: None,
            attachment: None,
            bookmark: None,
            previous_bookmark: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockKind {
    Widget(crate::widgets::Kind),
    Paragraph,
    Heading1,
    Heading2,
    Heading3,
    Bullet,
    Numbered,
    Checklist {
        checked: bool,
    },
    Quote,
    Callout {
        tone: CalloutTone,
    },
    Toggle {
        collapsed: bool,
    },
    ToggleHeading {
        level: HeadingLevel,
        collapsed: bool,
    },
    Progress,
    PageLink {
        page: Option<Id>,
    },
    /// A live view of another page. Embeds never establish sidebar ownership.
    PageEmbed {
        page: Option<Id>,
    },
    Code {
        language: crate::syntax::Language,
    },
    Bookmark,
    Image {
        width: Option<u16>,
    },
    File,
    TableOfContents,
    Divider,
    ChildPage {
        page: Id,
    },
    DatabaseView {
        view: Id,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HeadingLevel {
    One,
    Two,
    Three,
}

impl BlockKind {
    pub fn regular_heading(self) -> bool {
        matches!(self, Self::Heading1 | Self::Heading2 | Self::Heading3)
    }

    pub fn heading_level(self) -> Option<HeadingLevel> {
        match self {
            Self::Heading1 => Some(HeadingLevel::One),
            Self::Heading2 => Some(HeadingLevel::Two),
            Self::Heading3 => Some(HeadingLevel::Three),
            Self::ToggleHeading { level, .. } => Some(level),
            _ => None,
        }
    }

    pub fn is_collapsed(self) -> bool {
        matches!(
            self,
            Self::Toggle { collapsed: true }
                | Self::ToggleHeading {
                    collapsed: true,
                    ..
                }
        )
    }

    pub fn collapsed_mut(&mut self) -> Option<&mut bool> {
        match self {
            Self::Toggle { collapsed } | Self::ToggleHeading { collapsed, .. } => Some(collapsed),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalloutTone {
    Note,
    Tip,
    Warning,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichText {
    pub runs: Vec<Run>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub text: String,
    pub marks: Marks,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footnote: Option<Id>,
    pub bold: bool,
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<TextColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<TextColor>,
    pub strike: bool,
    pub code: bool,
    pub link: Option<Link>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextColor {
    Gray,
    Brown,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Link {
    Page(Id),
    /// The collection itself, independent of the currently selected view.
    Database(Id),
    /// Block IDs are unique across the workspace and survive moves between pages.
    Block(Id),
    Url(String),
}

impl RichText {
    pub fn from_plain(text: impl Into<String>) -> Self {
        Self::with_marks(text, Marks::default())
    }

    pub fn with_marks(text: impl Into<String>, marks: Marks) -> Self {
        let text = text.into();
        if text.is_empty() {
            return Self::default();
        }
        Self {
            runs: vec![Run { text, marks }],
        }
    }

    pub fn plain(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(|run| run.text.chars().count()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.iter().all(|run| run.text.is_empty())
    }

    /// Formatting inherited by text inserted at this character offset.
    pub fn marks_at(&self, offset: usize) -> Marks {
        let mut end = 0;
        for run in &self.runs {
            end += run.text.chars().count();
            if offset <= end {
                let mut marks = run.marks.clone();
                marks.footnote = None;
                return marks;
            }
        }
        Marks::default()
    }

    pub fn slice(&self, range: Range<usize>) -> Self {
        let mut result = Self::default();
        let mut start = 0;
        for run in &self.runs {
            let end = start + run.text.chars().count();
            let overlap = range.start.max(start)..range.end.min(end);
            if !overlap.is_empty() {
                let text: String = run
                    .text
                    .chars()
                    .skip(overlap.start - start)
                    .take(overlap.len())
                    .collect();
                result.append(Self::with_marks(text, run.marks.clone()));
            }
            if end >= range.end {
                break;
            }
            start = end;
        }
        result
    }

    pub fn append(&mut self, other: Self) {
        for run in other.runs.into_iter().filter(|run| !run.text.is_empty()) {
            if let Some(last) = self.runs.last_mut().filter(|last| last.marks == run.marks) {
                last.text.push_str(&run.text);
            } else {
                self.runs.push(run);
            }
        }
    }

    pub fn replace(&mut self, range: Range<usize>, text: Self) {
        let mut result = self.slice(0..range.start);
        result.append(text);
        result.append(self.slice(range.end..self.len()));
        *self = result;
    }

    pub fn format(&mut self, range: Range<usize>, mut change: impl FnMut(&mut Marks)) {
        let mut selected = self.slice(range.clone());
        for run in &mut selected.runs {
            change(&mut run.marks);
        }
        self.replace(range, selected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_survives_splitting_and_recombining_unicode_text() {
        let mut paragraph = RichText::from_plain("A ёж 🦔");
        paragraph.format(2..4, |marks| marks.bold = true);
        let mut first = paragraph.slice(0..3);
        let second = paragraph.slice(3..paragraph.len());
        assert_eq!(second.runs[0].text, "ж");
        assert!(second.runs[0].marks.bold);
        first.append(second);
        assert_eq!(first, paragraph);
    }

    #[test]
    fn deep_import_checks_each_ancestor_and_rejects_a_cycle() -> Result<()> {
        let mut w = Workspace::default();
        let root = w.add_page("Top", None);
        let mut parent = root;
        for _ in 0..4096 {
            parent = w.add_page("Nested", Some(parent));
        }
        w.validate()?;
        w.pages.get_mut(&root).unwrap().parent = Some(parent);
        assert!(w.validate().unwrap_err().to_string().contains("cycle"));
        Ok(())
    }

    #[test]
    fn child_pages_have_one_owner_and_inherit_trash() {
        let mut workspace = Workspace::default();
        let parent = workspace.add_page("Parent", None);
        let body = workspace.pages[&parent].blocks.clone();
        let child = workspace.add_page("Child", Some(parent));
        assert_eq!(workspace.pages[&parent].blocks, body);
        assert_eq!(workspace.ancestors(child), [parent]);
        workspace.pages.get_mut(&parent).unwrap().trashed = true;
        assert!(workspace.is_hidden(child));
        assert_eq!(workspace.hidden_pages(), BTreeSet::from([parent, child]));
        workspace.pages.get_mut(&parent).unwrap().trashed = false;
        assert!(!workspace.is_hidden(child));
        assert!(workspace.hidden_pages().is_empty());
        assert!(!workspace.set_parent(parent, Some(child)));
        assert!(!workspace.set_parent(parent, Some(parent)));
        assert!(!workspace.set_parent(child, Some(new_id())));
        assert_eq!(workspace.parent(child), Some(parent));
        workspace.pages.get_mut(&parent).unwrap().parent = Some(child);
        assert!(workspace.validate().is_err());
        workspace.pages.get_mut(&parent).unwrap().parent = None;
        workspace
            .pages
            .get_mut(&child)
            .unwrap()
            .blocks
            .push(Block::of(BlockKind::ChildPage { page: parent }));
        assert!(workspace.validate().is_err());
    }

    #[test]
    fn locked_parent_protects_child_blocks_but_allows_sidebar_only_moves() {
        let mut w = Workspace::default();
        let parent = w.add_page("Parent", None);
        let placed = w.add_page("Placed", Some(parent));
        let other = w.add_page("Other", Some(parent));
        let page = w.pages.get_mut(&parent).unwrap();
        page.blocks[0].kind = BlockKind::ChildPage { page: placed };
        page.locked = true;
        assert!(!w.set_parent(placed, None));
        assert!(w.set_parent(other, None));
        assert_eq!(w.parent(placed), Some(parent));
        assert_eq!(
            w.pages[&parent].blocks[0].kind,
            BlockKind::ChildPage { page: placed }
        );
    }

    #[test]
    fn only_explicit_child_placements_are_removed_on_reparent() {
        let mut workspace = Workspace::default();
        let owner = workspace.add_page("Old", None);
        let other = workspace.add_page("New", None);
        let child = workspace.add_page("Child", Some(owner));
        let blocks = &mut workspace.pages.get_mut(&owner).unwrap().blocks;
        blocks[0].kind = BlockKind::PageLink { page: Some(child) };
        blocks.push(Block::of(BlockKind::ChildPage { page: child }));
        let mut nested = Block::of(BlockKind::Bullet);
        nested.depth = 1;
        blocks.push(nested);
        assert!(workspace.validate().is_ok());
        assert!(!workspace.set_parent(child, Some(owner)));
        assert_eq!(workspace.pages[&owner].blocks.len(), 3);
        assert!(workspace.set_parent(child, Some(other)));
        let blocks = &workspace.pages[&owner].blocks;
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::PageLink { page: Some(child) });
        assert_eq!(blocks[1].depth, 0);
        assert_eq!(workspace.pages[&other].blocks.len(), 1);
        assert!(workspace.validate().is_ok());
    }

    #[test]
    fn nested_placements_use_the_outer_parent_and_workspace_block_ids() -> Result<()> {
        let mut w = Workspace::default();
        let root = w.add_page("Old", None);
        let other = w.add_page("New", None);
        let child = w.add_page("Child", Some(root));
        let hidden = w.add_page("Trashed", Some(root));
        w.pages.get_mut(&hidden).unwrap().trashed = true;
        let placement = BlockKind::ChildPage { page: child };
        let mut indented = Block::of(BlockKind::Bullet);
        indented.depth = 1;
        let bullet = indented.id;
        w.pages.get_mut(&root).unwrap().blocks = vec![Block::in_layout(vec![
            Block::of(placement),
            indented,
            Block::of(BlockKind::ChildPage { page: hidden }),
        ])];
        w.validate()?;
        w.pages
            .get_mut(&root)
            .unwrap()
            .blocks
            .push(Block::of(placement));
        assert!(w.validate().is_err());
        w.pages.get_mut(&root).unwrap().blocks.pop();
        let original = w.pages[&other].blocks[0].id;
        w.pages.get_mut(&other).unwrap().blocks[0].id = bullet;
        assert!(w.validate().is_err());
        w.pages.get_mut(&other).unwrap().blocks[0].id = original;
        let copy = w.duplicate(root, true)?;
        let mut copied = Vec::new();
        w.pages[&copy].visit_blocks(&mut |b| {
            if let BlockKind::ChildPage { page } = b.kind {
                copied.push(page);
            }
        });
        assert_eq!(copied.len(), 1);
        assert_eq!(w.parent(copied[0]), Some(copy));
        assert_ne!(copied[0], child);
        assert!(w.set_parent(child, Some(other)));
        assert!(w.pages[&root].find_block(|b| b.kind == placement).is_none());
        assert_eq!(
            w.pages[&root].find_block(|b| b.id == bullet).unwrap().depth,
            0
        );
        w.delete_forever(Some(hidden))?;
        assert!(
            w.pages[&root]
                .find_block(|b| matches!(b.kind, BlockKind::ChildPage { .. }))
                .is_none()
        );
        w.validate()
    }

    #[test]
    fn deleting_a_layout_target_clears_links_in_pages_and_snapshots() -> Result<()> {
        let mut w = Workspace::default();
        let root = w.add_page("Dashboard", None);
        let target = w.add_page("External", None);
        let db = Collection::new("Tasks");
        let view = db.views[0].id;
        let db_id = db.id;
        w.collections.insert(db_id, db);
        let mut text = Block::of(BlockKind::Paragraph);
        text.text = RichText::with_marks(
            "Keep this",
            Marks {
                link: Some(Link::Page(target)),
                ..Default::default()
            },
        );
        w.pages.get_mut(&root).unwrap().blocks = vec![Block::in_layout(vec![
            Block::of(BlockKind::DatabaseView { view }),
            Block::of(BlockKind::PageLink { page: Some(target) }),
            text,
        ])];
        let template = w.save_template(root, "Exercise", true)?;
        w.pages.get_mut(&target).unwrap().trashed = true;
        w.library.trashed_databases.insert(db_id);
        w.delete_forever(None)?;
        let created = w.use_template(template, None)?;
        for id in [root, created] {
            let page = &w.pages[&id];
            assert!(
                page.find_block(|b| matches!(b.kind, BlockKind::DatabaseView { .. }))
                    .is_none()
            );
            assert!(
                page.find_block(|b| b.kind == (BlockKind::PageLink { page: None }))
                    .is_some()
            );
            let retained = page.find_block(|b| b.text.plain() == "Keep this").unwrap();
            assert_eq!(retained.text.runs[0].marks.link, None);
        }
        w.validate()
    }

    #[test]
    fn removing_a_footnote_section_only_clears_its_own_markers() {
        let mut page = Page::new("");
        page.blocks[0].text = RichText::from_plain("Notes");
        for marker in ["¹", "²"] {
            let id = new_id();
            let mut section = Block::of(BlockKind::Widget(crate::widgets::Kind::Footnotes));
            let crate::widgets::Widget::Footnotes(notes) =
                Arc::make_mut(section.widget.as_mut().unwrap())
            else {
                unreachable!()
            };
            notes.notes.insert(id, "Reference".into());
            page.blocks.push(section);
            page.blocks[0].text.append(RichText::with_marks(
                marker,
                Marks {
                    footnote: Some(id),
                    ..Default::default()
                },
            ));
        }
        page.remove_block(1);
        assert_eq!(page.blocks[0].text.plain(), "Notes²");
    }
}
