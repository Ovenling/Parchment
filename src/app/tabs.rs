//! A tab owns navigation and editor state. A pane is only a place to display
//! a tab. Switching layouts must never discard a tab or copy the workspace.
use super::*;
use crate::model::{Page, new_id};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Arrangement {
    Single,
    Columns,
    Rows,
    Left,
    Right,
    Grid,
}

impl Arrangement {
    pub const ALL: [Self; 6] = [
        Self::Single,
        Self::Columns,
        Self::Rows,
        Self::Left,
        Self::Right,
        Self::Grid,
    ];

    pub fn count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Columns | Self::Rows => 2,
            Self::Left | Self::Right => 3,
            Self::Grid => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Single => "Single",
            Self::Columns => "Side by side",
            Self::Rows => "Stacked",
            Self::Left => "Large left",
            Self::Right => "Large right",
            Self::Grid => "Four panes",
        }
    }
}

pub(super) struct Tab {
    pub id: Id,
    pub route: Route,
    pub back: Vec<Route>,
    pub forward: Vec<Route>,
    pub editor: Editor,
    pub map: mind_map::State,
    // The source snapshot invalidates temporary folds and selected tabs when
    // a locked page changes elsewhere in the workspace.
    pub locked_preview: Option<(Page, Page)>,
    // Interactive embeds can read the page being edited through Workspace.
    // Keep a reusable editing buffer for those pages only.
    pub(super) page_buffer: Option<Page>,
    pub databases: DatabaseUi,
    pub cover: cover::CoverPreview,
    pub focus_title: Option<Id>,
    pub keyboard_focus: Option<egui::Id>,
    pub query: String,
    pub focus_query: bool,
    // Only the untouched placeholders created to fill a split may be
    // removed automatically. Explicit new tabs belong to the user.
    placeholder: bool,
}

impl Tab {
    fn new(route: Route) -> Self {
        let mut databases = DatabaseUi::default();
        databases.invalidate_queries();
        Self {
            id: new_id(),
            route,
            back: Vec::new(),
            forward: Vec::new(),
            editor: Editor::default(),
            map: mind_map::State::default(),
            locked_preview: None,
            page_buffer: None,
            databases,
            cover: cover::CoverPreview::default(),
            focus_title: None,
            keyboard_focus: None,
            query: String::new(),
            focus_query: route == Route::Empty,
            placeholder: false,
        }
    }

    pub fn page_for_display(&mut self, source: &Page) -> Page {
        if let Some((base, preview)) = self.locked_preview.take()
            && source.locked
            && base == *source
        {
            return preview;
        }
        source.clone()
    }

    pub(super) fn begin_page(&mut self, source: &mut Page, record: bool) -> Page {
        if source.locked {
            self.page_buffer = None;
            if let Some((base, preview)) = self.locked_preview.as_mut()
                && *base == *source
            {
                let blocks = std::mem::take(&mut preview.blocks);
                return Page {
                    blocks,
                    ..preview.clone()
                };
            }
            self.locked_preview = None;
            return source.clone();
        }
        self.locked_preview = None;
        if !record
            && !source.blocks.iter().any(|b| {
                matches!(
                    b.kind,
                    BlockKind::DatabaseView { .. }
                        | BlockKind::PageEmbed { .. }
                        | BlockKind::Widget(_)
                )
            })
        {
            // Ordinary text, files and images don't call any workspace-aware
            // embeds. Lend the vector to the editor, leaving its header visible.
            self.page_buffer = None;
            let blocks = std::mem::take(&mut source.blocks);
            return Page {
                blocks,
                ..source.clone()
            };
        }
        if let Some(buffer) = self.page_buffer.take().filter(|p| p == source) {
            return buffer;
        }
        source.clone()
    }

    pub(super) fn finish_page(&mut self, source: &mut Page, page: Page) {
        if source.locked {
            if let Some((_, preview)) = &mut self.locked_preview {
                *preview = page;
            } else {
                self.locked_preview = Some((source.clone(), page));
            }
        } else if source.blocks.is_empty() {
            *source = page;
        } else {
            // Preserve the canonical page for other panes. Ordinary text
            // changes in a record need only copy the modified blocks.
            if source.blocks.len() == page.blocks.len() {
                for (old, new) in source.blocks.iter_mut().zip(&page.blocks) {
                    if *old != *new {
                        old.clone_from(new);
                    }
                }
                source.icon.clone_from(&page.icon);
                source.cover.clone_from(&page.cover);
            } else {
                source.clone_from(&page);
            }
            self.page_buffer = Some(page);
        }
    }

    pub fn reveal_block(&mut self, source: &mut Page, block: Id) {
        self.reveal_node(source, block);
        if source.locked {
            let mut preview = self.page_for_display(source);
            self.editor.reveal_block(&mut preview, block);
            self.locked_preview = Some((source.clone(), preview));
        } else {
            self.editor.reveal_block(source, block);
        }
    }

    pub fn visit(&mut self, route: Route) {
        self.placeholder = false;
        if self.route != route {
            self.map = mind_map::State::default();
        }
        self.route = route;
        self.focus_title = None;
        self.keyboard_focus = None;
        self.locked_preview = None;
        self.page_buffer = None;
        self.editor.invalidate_page();
        self.databases.invalidate_queries();
        self.databases.clear_property_reveal();
        self.editor.close_find();
        self.editor.restore_selection(None);
        self.focus_query = route == Route::Empty;
        self.query.clear();
    }

    fn saved(&self) -> SavedTab {
        SavedTab {
            id: self.id,
            route: self.route,
            placeholder: self.placeholder && self.query.is_empty(),
            view: self
                .route
                .collection()
                .and_then(|id| self.databases.selected_view(id)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedTab {
    id: Id,
    route: Route,
    view: Option<Id>,
    #[serde(default)]
    placeholder: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Session {
    tabs: Vec<SavedTab>,
    layout: Arrangement,
    panes: Vec<Id>,
    active: Id,
    split: [f32; 2],
}

pub(super) struct Tabs {
    pub items: Vec<Tab>,
    pub layout: Arrangement,
    pub panes: Vec<Id>,
    pub active: Id,
    pub split: [f32; 2],
    // Preserve the action advertised by a pane's toggles through mouse release.
    pub active_on_press: Option<Id>,
    // The pane being rendered need not be the active one.
    pub displaying: Option<Id>,
    pub reveal: bool,
}

impl Tabs {
    pub fn new(route: Route) -> Self {
        let first = Tab::new(route);
        let id = first.id;
        Self {
            items: vec![first],
            layout: Arrangement::Single,
            panes: vec![id],
            active: id,
            split: [0.5; 2],
            active_on_press: None,
            displaying: None,
            reveal: true,
        }
    }

    pub fn session(&self) -> Session {
        Session {
            tabs: self.items.iter().map(Tab::saved).collect(),
            layout: self.layout,
            panes: self.panes.clone(),
            active: self.active,
            split: self.split,
        }
    }

    pub fn restore(workspace: &Workspace, data: &str) -> Option<Self> {
        let session = serde_json::from_str::<Session>(data).ok()?;
        let ids: BTreeSet<_> = session.tabs.iter().map(|tab| tab.id).collect();
        if session.tabs.len() != ids.len()
            || session.layout.count() != session.panes.len()
            || !session.panes.contains(&session.active)
            || session.panes.iter().any(|id| !ids.contains(id))
            || session.panes.iter().copied().collect::<BTreeSet<_>>().len() != session.panes.len()
            || session.split.iter().any(|x| !(0.0..=1.0).contains(x))
        {
            return None;
        }
        let items = session
            .tabs
            .into_iter()
            .map(|item| {
                let mut tab = Tab::new(item.route.valid_or_empty(workspace));
                tab.id = item.id;
                tab.placeholder = item.placeholder && item.route == Route::Empty;
                if let Some(id) = tab.route.collection()
                    && let Some(view) = item.view
                    && workspace.collections[&id]
                        .views
                        .iter()
                        .any(|v| v.id == view)
                {
                    tab.databases.select_view(id, view);
                }
                tab
            })
            .collect();
        Some(Self {
            items,
            layout: session.layout,
            panes: session.panes,
            active: session.active,
            split: session.split,
            active_on_press: None,
            displaying: None,
            reveal: true,
        })
    }

    pub fn current(&self) -> &Tab {
        let id = self.displaying.unwrap_or(self.active);
        self.items
            .iter()
            .find(|t| t.id == id)
            .expect("displayed tab")
    }

    pub fn current_mut(&mut self) -> &mut Tab {
        let id = self.displaying.unwrap_or(self.active);
        self.items
            .iter_mut()
            .find(|t| t.id == id)
            .expect("displayed tab")
    }

    pub fn active_slot(&self) -> usize {
        self.panes
            .iter()
            .position(|&id| id == self.active)
            .expect("active pane")
    }

    pub fn activate(&mut self, id: Id) {
        if !self.items.iter().any(|tab| tab.id == id) {
            return;
        }
        if !self.panes.contains(&id) {
            let slot = self.active_slot();
            self.panes[slot] = id;
        }
        self.active = id;
        self.reveal = true;
    }

    pub fn assign(&mut self, id: Id, slot: usize) {
        if slot >= self.panes.len() || !self.items.iter().any(|t| t.id == id) {
            return;
        }
        if let Some(from) = self.panes.iter().position(|&pane| pane == id) {
            self.panes.swap(from, slot);
        } else {
            self.panes[slot] = id;
        }
        self.activate(id);
    }

    pub fn open(&mut self, route: Route) -> Id {
        let tab = Tab::new(route);
        let id = tab.id;
        self.items.push(tab);
        self.activate(id);
        id
    }

    pub fn cycle(&mut self, reverse: bool) {
        let index = self
            .items
            .iter()
            .position(|tab| tab.id == self.active)
            .unwrap();
        let n = self.items.len();
        let next = (index + if reverse { n - 1 } else { 1 }) % n;
        self.activate(self.items[next].id);
    }

    pub fn arrange(&mut self, layout: Arrangement) {
        let count = layout.count();
        let active = self.active_slot();
        if active >= count {
            self.panes.swap(count - 1, active);
        }
        self.panes.truncate(count);
        self.items.retain(|tab| {
            !tab.placeholder || !tab.query.is_empty() || self.panes.contains(&tab.id)
        });
        // Prefer existing notes over blank tabs when opening splits.
        for empty in [false, true] {
            for tab in &self.items {
                if self.panes.len() == count {
                    break;
                }
                if (tab.route == Route::Empty) == empty && !self.panes.contains(&tab.id) {
                    self.panes.push(tab.id);
                }
            }
        }
        while self.panes.len() < count {
            let mut tab = Tab::new(Route::Empty);
            tab.placeholder = true;
            self.panes.push(tab.id);
            self.items.push(tab);
        }
        self.layout = layout;
        self.split = [0.5; 2];
        self.reveal = true;
    }

    pub fn close(&mut self, id: Id) {
        let Some(index) = self.items.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.items.remove(index);
        if self.items.is_empty() {
            *self = Self::new(Route::Empty);
            return;
        }
        let Some(slot) = self.panes.iter().position(|&other| other == id) else {
            return;
        };
        let next = self.items[index..]
            .iter()
            .chain(self.items[..index].iter().rev())
            .find(|t| !self.panes.contains(&t.id));
        if let Some(next) = next {
            self.panes[slot] = next.id;
        } else {
            self.panes.remove(slot);
            self.layout = match self.panes.len() {
                1 => Arrangement::Single,
                2 => Arrangement::Columns,
                _ => Arrangement::Left,
            };
            self.split = [0.5; 2];
        }
        if id == self.active {
            self.active = self.panes[slot.min(self.panes.len() - 1)];
        }
        self.reveal = true;
    }

    pub fn reorder(&mut self, id: Id, destination: usize) {
        let Some(old) = self.items.iter().position(|tab| tab.id == id) else {
            return;
        };
        let new = destination.min(self.items.len());
        let tab = self.items.remove(old);
        self.items.insert(new - usize::from(old < new), tab);
        self.reveal = true;
    }

    pub fn reconcile(&mut self, workspace: &Workspace) {
        for tab in &mut self.items {
            let route = tab.route.valid_or_empty(workspace);
            if route != tab.route {
                tab.visit(route);
            }
        }
    }
}

impl Route {
    pub(super) fn valid_or_empty(self, workspace: &Workspace) -> Self {
        match self {
            Self::Page(page) if workspace.is_hidden(page) => Self::Empty,
            Self::Collection(id) | Self::Record { collection: id, .. }
                if !workspace.collections.contains_key(&id) || workspace.is_hidden(id) =>
            {
                Self::Empty
            }
            Self::Record { page, collection }
                if workspace.is_hidden(page)
                    || !workspace.collections[&collection]
                        .records
                        .contains_key(&page) =>
            {
                Self::Collection(collection)
            }
            _ => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Layout as ViewLayout;

    #[test]
    fn document_render_reuses_blocks_and_other_panes_see_changes() {
        let mut page = Page::new("First");
        let mut tab = Tab::new(Route::Page(page.id));
        let address = page.blocks.as_ptr();
        let mut document = tab.begin_page(&mut page, false);
        assert_eq!(address, document.blocks.as_ptr());
        document.blocks[0].text = crate::model::RichText::from_plain("a");
        tab.finish_page(&mut page, document);
        assert_eq!(address, page.blocks.as_ptr());
        let mut record = tab.begin_page(&mut page, true);
        let buffer = record.blocks.as_ptr();
        record.blocks[0].text = crate::model::RichText::from_plain("b");
        assert_eq!(page.blocks[0].text.plain(), "a");
        tab.finish_page(&mut page, record);
        assert_eq!(page.blocks[0].text.plain(), "b");
        let record = tab.begin_page(&mut page, true);
        assert_eq!(buffer, record.blocks.as_ptr());
        tab.finish_page(&mut page, record);
        page.blocks[0].text = crate::model::RichText::from_plain("other pane");
        let record = tab.begin_page(&mut page, true);
        assert_eq!(record.blocks[0].text.plain(), "other pane");
    }

    #[test]
    fn locked_reveals_are_local_to_the_tab_and_reset_on_unlock() {
        let mut page = Page::new("Read");
        page.locked = true;
        page.blocks[0].kind = BlockKind::Toggle { collapsed: true };
        let mut child = crate::model::Block::of(BlockKind::Paragraph);
        child.depth = 1;
        let target = child.id;
        page.blocks.push(child);
        let mut tab = Tab::new(Route::Page(page.id));
        tab.reveal_block(&mut page, target);
        assert!(page.blocks[0].kind.is_collapsed());
        assert!(
            !tab.locked_preview.as_ref().unwrap().1.blocks[0]
                .kind
                .is_collapsed()
        );
        page.locked = false;
        assert!(tab.page_for_display(&page).blocks[0].kind.is_collapsed());
        assert!(tab.locked_preview.is_none());
    }

    #[test]
    fn split_slots_swap_and_closing_a_pane_prefers_another_open_tab() {
        let mut tabs = Tabs::new(Route::Page(new_id()));
        let first = tabs.active;
        let second = tabs.open(Route::Page(new_id()));
        let third = tabs.open(Route::Page(new_id()));
        tabs.arrange(Arrangement::Columns);
        assert_eq!(tabs.panes, [third, first]);
        tabs.assign(first, 0);
        assert_eq!(tabs.panes, [first, third]);
        tabs.assign(second, 1);
        assert_eq!(tabs.panes, [first, second]);
        tabs.reorder(first, 3);
        assert_eq!(tabs.items[2].id, first);
        assert_eq!(tabs.panes, [first, second]);
        tabs.close(second);
        assert_eq!(tabs.panes, [first, third]);
        assert_eq!(tabs.active, third);
        tabs.close(first);
        assert_eq!(tabs.layout, Arrangement::Single);
        assert_eq!(tabs.current().id, third);
        tabs.close(third);
        assert_eq!(tabs.current().route, Route::Empty);
        assert_eq!(tabs.items.len(), 1);
    }

    #[test]
    fn shrinking_layout_preserves_real_tabs_and_discards_unused_placeholders() {
        let mut tabs = Tabs::new(Route::Page(new_id()));
        let original = tabs.active;
        let manual = tabs.open(Route::Empty);
        tabs.arrange(Arrangement::Grid);
        let edited = tabs.panes[3];
        tabs.activate(edited);
        tabs.current_mut().visit(Route::Page(new_id()));
        tabs.arrange(Arrangement::Single);
        assert_eq!(tabs.panes, [edited]);
        assert_eq!(tabs.items.len(), 3);
        tabs.cycle(false);
        assert_eq!(tabs.active, original);
        tabs.cycle(false);
        assert_eq!(tabs.active, manual);
        tabs.cycle(true);
        assert_eq!(tabs.active, original);
    }

    #[test]
    fn saved_session_restores_multiple_views_of_one_database_and_split_sizes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("split.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let mut db = Collection::new("Notes");
        let id = db.id;
        let views = [ViewLayout::Gallery, ViewLayout::Timeline, ViewLayout::Chart]
            .map(|layout| db.add_view(layout.label(), layout));
        app.workspace.collections.insert(id, db);
        for view in views {
            app.tabs.open(Route::Collection(id));
            app.tabs.current_mut().databases.select_view(id, view);
        }
        app.tabs.arrange(Arrangement::Grid);
        app.tabs.split = [0.42, 0.64];
        let session = app.tabs.session();
        assert!(app.flush());
        drop(app);
        let reopened = Notebook::open(&path, None, false)?;
        assert_eq!(reopened.tabs.session(), session);
        assert_eq!(reopened.workspace.collections[&id].views.len(), 5);
        Ok(())
    }

    #[test]
    fn history_is_per_tab_and_undo_follows_the_edit_across_panes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("tabs.sqlite3"), None, false)?;
        let original = app.route();
        let other = app.workspace.add_page("Other", None);
        app.open_beside(original);
        let right = app.tabs.active;
        app.navigate(Route::Page(other));
        app.back_or_forward(false);
        assert_eq!(app.route(), original);
        app.back_or_forward(true);
        assert_eq!(app.route(), Route::Page(other));
        let before = app.snapshot();
        app.workspace.pages.get_mut(&other).unwrap().title = "Changed".into();
        app.record_edit(before, false);
        app.tabs.cycle(false);
        assert!(app.tabs.current().back.is_empty());
        assert_eq!(app.route(), original);
        app.history(false);
        assert_eq!(app.tabs.active, right);
        assert_eq!(app.workspace.pages[&other].title, "Other");
        app.history(true);
        assert_eq!(app.workspace.pages[&other].title, "Changed");
        assert_eq!(app.tabs.layout, Arrangement::Columns);
        Ok(())
    }

    #[test]
    fn bad_sessions_are_ignored_and_trashed_records_fall_back_to_their_collection() {
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Notes");
        let collection = db.id;
        let page = db.add_record(&mut workspace.pages, "Gone");
        workspace.collections.insert(collection, db);
        let mut tabs = Tabs::new(Route::Record { collection, page });
        tabs.open(Route::Page(page));
        tabs.arrange(Arrangement::Rows);
        let mut broken = tabs.session();
        broken.panes[1] = broken.panes[0];
        assert!(Tabs::restore(&workspace, &serde_json::to_string(&broken).unwrap()).is_none());
        let saved = serde_json::to_string(&tabs.session()).unwrap();
        workspace.pages.get_mut(&page).unwrap().trashed = true;
        tabs.reconcile(&workspace);
        assert_eq!(tabs.items[0].route, Route::Collection(collection));
        assert_eq!(tabs.items[1].route, Route::Empty);
        assert_eq!(
            Tabs::restore(&workspace, &saved).unwrap().session(),
            tabs.session()
        );
    }
}
