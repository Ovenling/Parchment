//! A map is one page. Its nodes are independent editing scopes over the same
//! blocks used by search, history, sync and ordinary documents.
use super::*;
use crate::editor::map_node::{apply, draft, owner, replace_node};
use crate::editor::{BlockChoice, BlockPicker};
use crate::model::{Block, Page};
use canvas::Action as MapAction;
use egui::{Rect, UiBuilder, vec2};

mod canvas;
#[cfg(test)]
mod tests;

pub(super) const ICON: Icon = Icon::Glyph("git-fork");

#[derive(Default)]
pub(super) struct State {
    selected: Option<Id>,
    editing: bool,
    prompt: Option<Prompt>,
}

enum Prompt {
    Delete(Id),
    Embed {
        parent: Id,
        query: String,
        focus: bool,
        blocks: bool,
    },
    Blocks {
        parent: Id,
        target: Id,
        picker: BlockPicker,
    },
}

impl tabs::Tab {
    pub(super) fn reveal_node(&mut self, page: &Page, block: Id) {
        if let Some(node) = owner(page, block) {
            self.select_node(node, true);
        }
    }

    pub(super) fn close_node(&mut self) -> bool {
        if self.map.editing
            && let Some(node) = self.map.selected
        {
            self.select_node(node, false);
            return true;
        }
        false
    }

    fn embed_node(&mut self, page: &mut Page, parent: Id, target: Id, blocks: Vec<Id>) {
        let mut block = Block::of(BlockKind::PageEmbed { page: Some(target) });
        block.embedded_blocks = blocks;
        if let Some(new) = page.add_map_node(parent, block) {
            self.select_node(new, false);
        }
    }

    fn select_node(&mut self, node: Id, edit: bool) {
        if self.map.selected != Some(node) || !edit {
            self.editor.invalidate_page();
            self.editor.restore_selection(None);
        }
        self.map.selected = Some(node);
        self.map.editing = edit;
    }

    pub(super) fn insert_block(&mut self, page: &mut Page, kind: BlockKind) {
        if let Some(map) = &page.mind_map {
            let node = self.map.selected.unwrap_or(map.root);
            let mut doc = draft(page, node);
            self.editor.insert_block(&mut doc, kind);
            apply(page, node, doc);
            self.map.editing = true;
        } else {
            self.editor.insert_block(page, kind);
        }
    }
}

impl Notebook {
    pub(super) fn add_mind_map(&mut self, parent: Option<Id>) {
        let mut page = Page::new_mind_map("");
        page.parent = parent.filter(|id| self.workspace.pages.contains_key(id));
        page.icon = Some("git-fork".into());
        if let Some(parent) = page.parent {
            self.collapsed.remove(&parent);
        }
        let id = page.id;
        self.workspace.pages.insert(id, page);
        self.navigate(Route::Page(id));
        self.tabs.current_mut().focus_title = Some(id);
    }

    pub(super) fn mind_map_page(
        &mut self,
        ui: &mut Ui,
        id: Id,
        placement: PagePlacement,
        links: &links::Index,
    ) {
        let route = self.route();
        let tab = self.tabs.current_mut();
        if placement == PagePlacement::Inspector && !theme::touch(ui.ctx()) {
            ui.add_space(40.);
        }
        let page = self.workspace.pages.get_mut(&id).unwrap();
        if tab.editor.finding() {
            if page.locked {
                let mut preview = tab.page_for_display(page);
                tab.editor.find_bar(ui, &mut preview);
                tab.locked_preview = Some((page.clone(), preview));
            } else {
                tab.editor.find_bar(ui, page);
            }
        }
        let map = page.mind_map.as_ref().unwrap();
        let root = map.root;
        if let Some(block) = tab
            .editor
            .revealed_match()
            .or_else(|| tab.editor.pending_block())
        {
            if let Some(node) = owner(page, block) {
                tab.map.selected = Some(node);
                tab.map.editing = true;
            } else if block == id {
                tab.map.editing = false;
            }
        }
        if !map.nodes.iter().any(|n| Some(n.id) == tab.map.selected) {
            tab.select_node(root, false);
        }
        let selected = tab.map.selected.unwrap_or(root);
        let compact = ui.available_width() < 790.;
        let editing = tab.map.editing;
        let takeover = editing && compact;
        let locked = page.locked;
        let inset = if ui.available_width() < 470. { 8 } else { 14 };
        let mut action = None;
        let mut backlink = None;
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(inset, 8))
            .show(ui, |ui| {
                if !takeover {
                    let tab = self.tabs.current_mut();
                    let page = self.workspace.pages.get_mut(&id).unwrap();
                    let title = ui
                        .horizontal(|ui| {
                            page_icons::button(ui, page, 22., theme::palette().accent);
                            let mut read_only;
                            let title: &mut dyn egui::TextBuffer = if locked {
                                read_only = page.title.as_str();
                                &mut read_only
                            } else {
                                &mut page.title
                            };
                            let output = theme::title_edit(
                                ui,
                                title,
                                ("title", id),
                                bold(if compact { 21. } else { 24. }),
                                "Untitled mind map",
                            );
                            tab.editor.paint_found_title(ui, id, &output);
                            output.response.response.accessible_name("Mind map title")
                        })
                        .inner;
                    if tab.focus_title.take() == Some(id) && !locked {
                        title.request_focus();
                    }
                    if title.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !locked {
                        action = Some(MapAction::Edit(root));
                    }
                    backlink = links.backlinks(ui, id);
                    ui.add_space(3.);
                    action = toolbar(ui, selected, root, editing, locked).or(action);
                }
                let mut area = ui.available_rect_before_wrap();
                area.max.y = (area.bottom() - 6.).max(area.top() + 1.);
                ui.advance_cursor_after_rect(area);
                let (left, right) = if editing && !compact {
                    let key = ui.make_persistent_id("node-editor-width");
                    let mut width = ui
                        .data(|d| d.get_temp::<f32>(key))
                        .unwrap_or_else(|| (area.width() * 0.43).clamp(362., 540.));
                    let limit = (area.width() - 300.).max(300.);
                    width = width.clamp(300., limit);
                    let edge = area.right() - width - 5.;
                    let grip = Rect::from_center_size(
                        egui::pos2(edge, area.center().y),
                        vec2(10., area.height()),
                    );
                    let drag = ui
                        .interact(grip, key, egui::Sense::drag())
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                    if drag.dragged() {
                        width = (width - drag.drag_delta().x).clamp(300., limit);
                        ui.data_mut(|d| d.insert_temp(key, width));
                    }
                    if drag.hovered() || drag.dragged() {
                        ui.painter().vline(
                            edge,
                            area.y_range(),
                            egui::Stroke::new(2., theme::palette().accent),
                        );
                    }
                    let cut = area.right() - width;
                    (area.with_max_x(cut - 10.), area.with_min_x(cut))
                } else {
                    (area, area)
                };
                if !takeover {
                    let mut board = pane(ui, left, ("mind-map-board", id));
                    action = canvas::show(
                        &mut board,
                        &self.workspace.pages[&id],
                        &self.workspace,
                        &mut self.tabs.current_mut().databases,
                        Some(selected),
                        false,
                        left.height(),
                    )
                    .or(action);
                }
                if editing {
                    let mut content = pane(ui, right, ("mind-map-editor", id, selected));
                    self.node_editor(&mut content, id, selected, compact, links);
                }
            });
        if self.route() != route {
            return;
        }
        if backlink.is_some() {
            self.dispatch_document(ui, id, backlink, None, None);
            return;
        }
        if let Some(action) = action {
            self.map_action(id, action);
            ui.ctx().request_repaint();
        }
        self.map_prompt(ui, id, links);
    }

    fn node_editor(&mut self, ui: &mut Ui, id: Id, node: Id, compact: bool, links: &links::Index) {
        let page = &self.workspace.pages[&id];
        let preview = page
            .locked
            .then(|| self.tabs.current_mut().page_for_display(page));
        let mut doc = draft(preview.as_ref().unwrap_or(page), node);
        let mut close = false;
        let mut event = None;
        let mut record = None;
        let palette = theme::palette();
        egui::Frame::new()
            .fill(palette.surface)
            .corner_radius(10)
            .stroke(egui::Stroke::new(1., palette.line))
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.horizontal(|ui| {
                    if compact {
                        close = dialog::touch_icon_button(ui, Icon::ArrowLeft, "Back to map", true)
                            .clicked();
                    }
                    let root = self.workspace.pages[&id].mind_map.as_ref().unwrap().root;
                    dialog::section(
                        ui,
                        if root == node {
                            "Central topic"
                        } else {
                            "Branch"
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close |= ui
                            .button(if doc.locked { "Close" } else { "Done" })
                            .clicked();
                    });
                });
                ui.separator();

                egui::ScrollArea::vertical()
                    .id_salt(("node", node))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = (ui.available_width() - 12.).max(1.);
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 5.;
                        self.tabs
                            .current_mut()
                            .editor
                            .use_page_cache(node, links.slots.clone());
                        (event, record) = self.render_document(ui, id, &mut doc, true, links);
                        ui.add_space(40.);
                    });
            });
        if let Some(mut preview) = preview {
            replace_node(&mut preview, node, doc);
            self.tabs.current_mut().locked_preview =
                Some((self.workspace.pages[&id].clone(), preview));
        } else {
            let page = self.workspace.pages.get_mut(&id).unwrap();
            apply(page, node, doc);
            if ui.input(|i| !i.events.is_empty()) || crate::bookmarks::requested(ui.ctx()) {
                self.bookmarks.after_edit(ui.ctx(), page);
            }
        }
        if close {
            self.tabs.current_mut().close_node();
            ui.ctx().request_repaint();
        }
        self.dispatch_document(ui, id, event, record, None);
    }

    fn map_action(&mut self, id: Id, action: MapAction) {
        let tab = self.tabs.current_mut();
        let page = self.workspace.pages.get_mut(&id).unwrap();
        let map = page.mind_map.as_mut().unwrap();
        match action {
            MapAction::Open(page) => {
                if !self.workspace.is_hidden(page) && self.workspace.pages.contains_key(&page) {
                    self.navigate(Route::Page(page));
                }
            }
            MapAction::OpenView(db, view) => {
                tab.databases.select_view(db, view);
                self.navigate(Route::Collection(db));
            }
            MapAction::Select(node) => tab.select_node(node, tab.map.editing),
            MapAction::Edit(node) => {
                tab.select_node(node, true);
                if !page.locked
                    && let Some(block) = draft(page, node).blocks.first()
                    && block.kind == BlockKind::Paragraph
                    && block.text.is_empty()
                {
                    tab.editor.focus_block(block.id);
                }
            }
            _ if page.locked => (),
            MapAction::Child(node) | MapAction::Sibling(node) => {
                let parent = if matches!(action, MapAction::Sibling(_)) {
                    let Some(parent) = map
                        .nodes
                        .iter()
                        .find(|n| n.id == node)
                        .and_then(|n| n.parent)
                    else {
                        return;
                    };
                    parent
                } else {
                    node
                };
                let block = Block::of(BlockKind::Paragraph);
                let focus = block.id;
                if let Some(new) = page.add_map_node(parent, block) {
                    tab.select_node(new, true);
                    tab.editor.focus_block(focus);
                }
            }
            MapAction::Delete(node) if node != map.root => {
                tab.map.prompt = Some(Prompt::Delete(node))
            }
            MapAction::Delete(_) => (),
            MapAction::Embed(parent) | MapAction::EmbedBlocks(parent) => {
                tab.map.prompt = Some(Prompt::Embed {
                    parent,
                    blocks: matches!(action, MapAction::EmbedBlocks(_)),
                    query: String::new(),
                    focus: true,
                })
            }
            MapAction::Move(node, x, y) => {
                if let Some(n) = map.nodes.iter_mut().find(|n| n.id == node) {
                    n.x = x;
                    n.y = y;
                    tab.select_node(node, tab.map.editing);
                }
            }
            MapAction::Resize(node, size) => {
                if let Some(n) = map.nodes.iter_mut().find(|n| n.id == node) {
                    n.size = size;
                    tab.select_node(node, tab.map.editing);
                }
            }
            MapAction::Reparent(node, parent) => {
                if map.reparent(node, parent) {
                    tab.select_node(node, tab.map.editing);
                }
            }
            MapAction::Reset => {
                for n in &mut map.nodes {
                    n.x = 0;
                    n.y = 0;
                    n.size = None;
                }
            }
        }
    }

    fn map_prompt(&mut self, ui: &Ui, id: Id, links: &links::Index) {
        let tab = self.tabs.current_mut();
        let Some(mut prompt) = tab.map.prompt.take() else {
            return;
        };
        let collections = &self.workspace.collections;
        let page = self.workspace.pages.get_mut(&id).unwrap();
        if page.locked {
            return;
        }
        let (title, icon) = match prompt {
            Prompt::Delete(_) => ("Delete node?", Icon::Trash2),
            Prompt::Embed { blocks: true, .. } => ("Choose a source page", Icon::Glyph("blocks")),
            Prompt::Embed { .. } => ("Embed page as a node", Icon::FileSymlink),
            Prompt::Blocks { .. } => ("Embed blocks", Icon::Glyph("blocks")),
        };
        let mut open = true;
        let mut next = None;
        let key = egui::Id::unique(("map-prompt", tab.id, id));
        let modal = egui::Modal::new(key)
            .frame(dialog::adaptive_frame(ui.ctx()))
            .show(ui.ctx(), |ui| {
                // A modal inherits its last measured size, including the short
                // confirmation and filtered states that share this area.
                let available = dialog::adaptive_available(ui.ctx());
                ui.set_width(available.x.min(410.));
                ui.set_max_height(available.y.max(1.));
                dialog::adaptive_form_style(ui);
                if !matches!(prompt, Prompt::Blocks { .. }) || available.y >= 250. {
                    let image = theme::icon(ui, icon, 18.).tint(theme::palette().accent);
                    dialog::heading(ui, title, image, &mut open);
                    ui.separator();
                }
                match &mut prompt {
                    Prompt::Delete(node) => {
                        ui.label(concat!(
                            "This removes the node and its blocks. ",
                            "Child branches move up one level. ",
                            "Embedded pages stay in your workspace."
                        ));
                        ui.add_space(5.);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                open = false;
                            }
                            if dialog::danger(ui, "Delete node").clicked() {
                                let map = page.mind_map.as_ref().unwrap();
                                let parent = map
                                    .nodes
                                    .iter()
                                    .find(|n| n.id == *node)
                                    .and_then(|n| n.parent);
                                if let Some(parent) = parent
                                    && page.remove_map_node(*node)
                                {
                                    tab.select_node(parent, false);
                                }
                                open = false;
                            }
                        });
                    }
                    Prompt::Embed {
                        parent,
                        query,
                        focus,
                        blocks,
                    } => {
                        if let Some(target) =
                            page_picker(ui, links, id, query, std::mem::take(focus), !*blocks)
                        {
                            if *blocks {
                                next = Some(Prompt::Blocks {
                                    parent: *parent,
                                    target,
                                    picker: BlockPicker::new(&[]),
                                });
                            } else if let Some(db) = collections.get(&target) {
                                if let Some(view) = db.views.first()
                                    && let Some(new) = page.add_map_node(
                                        *parent,
                                        Block::of(BlockKind::DatabaseView { view: view.id }),
                                    )
                                {
                                    tab.select_node(new, false);
                                }
                                open = false;
                            } else {
                                tab.embed_node(page, *parent, target, Vec::new());
                                open = false;
                            }
                        }
                    }
                    Prompt::Blocks {
                        parent,
                        target,
                        picker,
                    } => {
                        let Some(source) =
                            links.slots.get(target).map(|&index| &links.names[index])
                        else {
                            ui.weak("Source page unavailable.");
                            return;
                        };
                        if ui
                            .add(
                                Button::new((
                                    theme::icon(ui, Icon::ArrowLeft, 15.),
                                    source.title.as_str(),
                                ))
                                .frame_when_inactive(false)
                                .truncate(),
                            )
                            .on_hover_text("Choose another page")
                            .clicked()
                        {
                            next = Some(Prompt::Embed {
                                parent: *parent,
                                query: String::new(),
                                focus: true,
                                blocks: true,
                            });
                        }
                        match picker.show(ui, source) {
                            Some(BlockChoice::Apply(blocks)) => {
                                tab.embed_node(page, *parent, *target, blocks);
                                open = false;
                            }
                            Some(BlockChoice::Cancel) => open = false,
                            None => {}
                        }
                    }
                }
            });
        if open && !modal.should_close() {
            tab.map.prompt = Some(next.unwrap_or(prompt));
        } else {
            ui.ctx().request_repaint();
        }
    }
}

fn page_picker(
    ui: &mut Ui,
    links: &links::Index,
    id: Id,
    query: &mut String,
    focus: bool,
    databases: bool,
) -> Option<Id> {
    let search = ui.add(theme::search_field(
        query,
        if databases {
            "Find a page, mind map or database…"
        } else {
            "Find a page or mind map…"
        },
    ));
    if focus && !theme::touch(ui.ctx()) {
        search.request_focus();
    }
    let enter = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let matches = crate::editor::embed_targets(&links.names, id, query, databases);
    let total = links
        .names
        .iter()
        .filter(|p| (databases || !p.database) && p.id != id)
        .count();
    let (mut list, height) = dialog::picker_list(ui, total, 0.);
    if focus || search.changed() {
        list = list.vertical_scroll_offset(0.);
    }
    list.show_rows(ui, height, matches.len().max(1), |ui, visible| {
        if matches.is_empty() {
            ui.weak("No matching pages");
            return None;
        }
        for i in visible {
            let target = matches[i];
            let fallback = if target.database {
                Icon::Table
            } else if target.mind_map {
                ICON
            } else {
                Icon::FileText
            };
            let image = page_icons::image(
                ui,
                target.icon.as_deref(),
                fallback,
                17.,
                theme::palette().muted,
            );
            let choice = dialog::image_row(ui, image, &target.title, i == 0 && !query.is_empty());
            if choice.clicked() {
                return Some(target.id);
            }
        }
        None
    })
    .inner
    .or_else(|| matches.first().filter(|_| enter).map(|page| page.id))
}

fn pane(ui: &mut Ui, rect: Rect, salt: impl egui::AsIdSalt) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.shrink_clip_rect(rect);
    child
}

fn toolbar(ui: &mut Ui, selected: Id, root: Id, editing: bool, locked: bool) -> Option<MapAction> {
    let mut action = None;
    let narrow = ui.available_width() < 566.;
    let touch = theme::touch(ui.ctx());
    let small = ui.available_width() < if touch { 406. } else { 337. };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        let mut tool = |icon: Icon, label: &str, event: MapAction, short: bool| {
            let button = if short {
                dialog::touch_icon_button(ui, icon, label, true)
            } else {
                let icon = theme::icon(ui, icon, 15.).tint(theme::palette().ink);
                ui.add(Button::new((icon, label)).min_size(vec2(0., if touch { 42. } else { 29. })))
            };
            if button.clicked() {
                action = Some(event);
            }
        };
        if !editing {
            tool(
                if locked { Icon::FileText } else { Icon::Pencil },
                if locked { "View node" } else { "Edit node" },
                MapAction::Edit(selected),
                small && !locked,
            );
        }
        if !locked {
            tool(Icon::Plus, "Add child", MapAction::Child(selected), false);
            tool(
                Icon::FileSymlink,
                "Embed page",
                MapAction::Embed(selected),
                narrow,
            );
            tool(
                Icon::Glyph("blocks"),
                "Embed blocks",
                MapAction::EmbedBlocks(selected),
                narrow,
            );
            if selected != root {
                tool(
                    Icon::Glyph("corner-down-right"),
                    "Add sibling",
                    MapAction::Sibling(selected),
                    true,
                );
                tool(
                    Icon::Trash2,
                    "Delete node",
                    MapAction::Delete(selected),
                    true,
                );
            }
        }
    });
    action
}

/// Render only a single projection. Nested references in both previews resolve
/// to their titles, so even mutually embedded pages cannot recurse.
pub(super) fn preview(
    ui: &mut Ui,
    workspace: &Workspace,
    databases: &mut DatabaseUi,
    source: Id,
    target: Id,
    blocks: &[Id],
) -> Option<EditorAction> {
    let Some(page) = workspace
        .pages
        .get(&target)
        .filter(|_| source != target && !workspace.is_hidden(target))
    else {
        ui.weak("Page unavailable");
        return None;
    };
    let expanded = if blocks.is_empty() {
        let key = ui.make_persistent_id(("expand-page", target));
        let mut full = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
        if ui
            .selectable_label(
                full,
                if full {
                    "Collapse page"
                } else {
                    "Show full page"
                },
            )
            .clicked()
        {
            full = !full;
            ui.data_mut(|d| d.insert_temp(key, full));
        }
        full
    } else {
        false
    };
    let action = if !blocks.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt(("block-embed", target))
            .max_height(360.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let selected = page.selected_blocks(blocks);
                let mut projection = Projection::default();
                for block in &selected {
                    projection.show(ui, workspace, block, Some(databases));
                }
                if selected.len() < blocks.len() {
                    ui.weak(if selected.is_empty() {
                        "Selected blocks unavailable"
                    } else {
                        "Some selected blocks are unavailable"
                    });
                }
                projection.open
            })
            .inner
    } else if page.mind_map.is_some() {
        if expanded {
            let height = (ui.ctx().content_rect().height() * 0.75).clamp(320., 1000.);
            canvas::show(ui, page, workspace, databases, None, true, height)
        } else {
            show_preview(ui, page, workspace, databases)
        }
    } else if expanded {
        read_only_page(ui, page, workspace, Some(databases))
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("page-embed", target))
            .max_height(280.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                page_history::preview::document(ui, workspace, page);
            });
        None
    };
    match action {
        Some(MapAction::Open(id)) => Some(EditorAction::OpenPage(id, None)),
        Some(MapAction::OpenView(db, view)) => {
            databases.select_view(db, view);
            Some(EditorAction::OpenDatabase(db, None))
        }
        _ => None,
    }
}

struct Projection {
    numbers: [usize; 256],
    any: bool,
    open: Option<MapAction>,
}

impl Default for Projection {
    fn default() -> Self {
        Self {
            numbers: [0; 256],
            any: false,
            open: None,
        }
    }
}

impl Projection {
    fn show(
        &mut self,
        ui: &mut Ui,
        workspace: &Workspace,
        block: &Block,
        databases: Option<&mut DatabaseUi>,
    ) {
        if let BlockKind::DatabaseView { view } = block.kind
            && let Some(databases) = databases
            && let Some(db) = canvas::database::Database::resolve(workspace, view)
        {
            let (rect, _) = ui.allocate_exact_size(
                vec2(ui.available_width(), db.height()),
                egui::Sense::hover(),
            );
            self.open = db
                .paint(ui, ui.make_persistent_id(block.id), rect, 1., databases)
                .or(self.open);
            self.any = true;
            return;
        }
        if matches!(block.kind, BlockKind::Image { .. })
            && let Some(image) = &block.attachment
        {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 148.), egui::Sense::hover());
            crate::database_ui::thumbnail(ui, block.id, &image.bytes, rect);
        }
        self.any |= page_history::preview::render_block(ui, workspace, block, &mut self.numbers);
    }
}

/// Render a single level. Nested page links never expand, even when pages
/// refer to one another. Trash passes no live database controls.
fn read_only_page(
    ui: &mut Ui,
    page: &Page,
    workspace: &Workspace,
    mut databases: Option<&mut DatabaseUi>,
) -> Option<MapAction> {
    let mut projection = Projection::default();
    page.visit_blocks(&mut |block| projection.show(ui, workspace, block, databases.as_deref_mut()));
    if !projection.any {
        ui.weak("No content yet.");
    }
    projection.open
}

fn show_preview(
    ui: &mut Ui,
    page: &Page,
    workspace: &Workspace,
    databases: &mut DatabaseUi,
) -> Option<MapAction> {
    let height = (ui.available_width() * 0.56).clamp(226., 400.);
    canvas::show(ui, page, workspace, databases, None, true, height)
}

pub(super) fn history_preview(ui: &mut Ui, page: &Page, workspace: &Workspace) {
    if page.mind_map.is_some() {
        show_preview(ui, page, workspace, &mut DatabaseUi::default());
    } else {
        read_only_page(ui, page, workspace, None);
    }
}
