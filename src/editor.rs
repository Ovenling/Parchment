use std::{collections::HashMap, sync::Arc};

use crate::attachments::{Placement, Request};
use crate::menu;
use crate::model::{Block, BlockKind, CalloutTone, HeadingLevel, Id, Link, Marks, Page, RichText};
use crate::syntax::{Language, LanguageExt};
use crate::theme::{self, Icon};
use crate::widgets::{Kind, SectionUi as _, Widget, WidgetIcon as _};
use eframe::egui::{
    self, Color32, Event, FontFamily, FontId, Galley, Key, Modifiers, Rect, Sense, Stroke, Ui, vec2,
};
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};

pub(crate) mod block_drag;
mod blocks;
mod bookmark;
mod code;
mod edit;
mod embed;
mod find;
mod footnotes;
mod formatting;
pub(crate) use formatting::TextColorUi;
mod highlighting;
pub(crate) mod html;
pub(crate) mod inline_math;
mod input;
mod insert;
pub(crate) mod map_node;
mod markdown;
mod media;
mod mentions;
mod picker;
pub(crate) mod progress;
mod selection;
#[cfg(test)]
mod spacing_tests;
#[cfg(test)]
mod tests;
mod touch;
mod transfer;
use edit::{bounds, editable, index, list, plain_text, selected_range, snap};
pub(crate) use embed::{BlockChoice, BlockPicker};
pub(crate) use find::{FindPattern, replace_text};
pub(crate) use input::block_field;
#[cfg(test)]
pub(crate) use media::cache as cache_preview;
pub(crate) use media::{dimensions as widget_dimensions, gallery_texture, widget_texture};
pub(crate) use picker::{embed_targets, searchable, uses_local_undo};
pub(crate) use transfer::{duplicate as duplicate_block, move_to as move_block};

pub(crate) type LinkSource = Arc<std::sync::RwLock<std::sync::Weak<crate::model::Workspace>>>;
type LinkSlots = Arc<std::collections::HashMap<Id, usize>>;

pub struct PageLink {
    pub id: Id,
    pub database: bool,
    pub mind_map: bool,
    pub title: String,
    pub icon: Option<Arc<str>>,
    pub blocks: std::sync::OnceLock<Vec<(Id, String)>>,
    pub source: Option<LinkSource>,
}

// Panels have their own page IDs. Keep the outer document's ID when
// searching for embed targets so a nested picker can't offer its owner.
#[derive(Clone, Copy)]
struct PageCatalog<'a> {
    owner: Id,
    names: &'a [PageLink],
}

#[derive(Debug, Clone)]
pub enum EditorAction {
    OpenPage(Id, Option<menu::PageOpen>),
    OpenDatabase(Id, Option<menu::PageOpen>),
    OpenBlock(Id, Option<menu::PageOpen>),
    OpenUrl(String),
    AddEmbed,
    AddChild,
    Duplicate(Id),
    MoveTo(Id),
    Attachment(Request),
    Widget(Id, crate::widgets::Event),
}

pub(crate) enum Embedded<'a> {
    Page(Id, &'a [Id]),
    Database(Id),
    ProgressView(&'a mut parchment_core::widgets::progress::Source),
    Progress(&'a mut parchment_core::widgets::progress::Source),
    Widget(&'a mut Block, &'a [(Id, Id)], bool),
}
type Host<'a> = dyn FnMut(&mut Ui, Embedded<'_>) -> Option<EditorAction> + 'a;

// Nested galleries can claim the pointer before their containing layout
// supplies the usual page insertion point. The root owns the files throughout.
struct FileTarget {
    pointer: Option<egui::Pos2>,
    placement: Option<(Placement, f32)>,
}

impl FileTarget {
    fn row(&mut self, ui: &Ui, block: &Block, rect: Rect, root: bool) {
        let Some(pos) = self.pointer else { return };
        if self.placement.is_some() || pos.y > rect.bottom() {
            return;
        }
        if block.kind == BlockKind::Widget(Kind::Gallery)
            && ui.clip_rect().contains(pos)
            && rect.shrink2(vec2(0., 8.)).contains(pos)
        {
            ui.painter().rect_stroke(
                rect.shrink(1.),
                10,
                Stroke::new(2., theme::palette().accent),
                egui::StrokeKind::Inside,
            );
            self.placement = Some((
                Placement::Widget(block.id, crate::widgets::FileSlot::Gallery),
                rect.top(),
            ));
        } else if root {
            self.placement = Some(
                if pos.y <= rect.center().y
                    || (block.kind == BlockKind::Paragraph && block.text.is_empty())
                {
                    (Placement::Before(block.id), rect.top())
                } else {
                    (Placement::After(block.id), rect.bottom())
                },
            );
        }
    }
}

fn page_button(response: &egui::Response, page: Id) -> Option<EditorAction> {
    let destination = menu::page_shortcut(response);
    (destination.is_some() || response.clicked())
        .then_some(EditorAction::OpenPage(page, destination))
}

// A caret sits between glyphs. Use the actual glyph hit so the right half of
// the last linked character works without activating whitespace after a link.
fn inline_link_at(galley: &Galley, text: &RichText, pos: egui::Vec2) -> Option<Link> {
    let mut start = 0;
    for row in &galley.rows {
        if row.rect().contains(pos.to_pos2()) {
            let x = pos.x - row.pos.x;
            let column = row.glyphs.iter().position(|glyph| glyph.max_x() > x)?;
            return text.marks_at(start + column + 1).link;
        }
        start += row.char_count_including_newline().0;
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub block: Id,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection {
    pub anchor: Point,
    pub focus: Point,
    scope: SelectionScope,
}

// An empty block has identical endpoints before and after Ctrl+A. Keep the
// scope explicitly so a second press is unambiguous, even after undo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SelectionScope {
    Text,
    Block,
    Blocks,
    Page,
}

#[derive(Default)]
pub struct Editor {
    pub(crate) markdown_on_double_click: bool,
    source: Option<markdown::Source>,
    cache_page: Option<Id>,
    link_slots: Option<LinkSlots>,
    page_facts: Option<PageFacts>,
    body_id: Option<egui::Id>,
    native_field: Option<egui::Id>,
    find: Option<find::Find>,
    find_marks: find::Highlights,
    palette: Option<egui::Id>,
    touch_popup: Option<egui::Id>,
    touch_viewport: Option<Rect>,
    layout_depth: usize,
    panels: HashMap<Id, Editor>,
    insertion_panel: Option<Id>,
    selection: Option<Selection>,
    // The caret placed after a new footnote list is for continued typing.
    // Until the user moves it, the list still refers to the preceding text.
    auto_after_footnotes: bool,
    typing: Option<Marks>,
    request_focus: bool,
    reveal: bool,
    reveal_media: Option<Id>,
    dragging: bool,
    clip: Option<(String, Vec<Block>)>,
    preedit: String,
    preedit_cursor: usize,
    slash: Option<(String, usize)>,
    slash_scroll: bool,
    mention: Option<mentions::Mention>,
    link_query: Option<String>,
    link_blocks: bool,
    inline_menu: Option<(egui::Id, Link)>,
    // Input queued after a slash command belongs to the newly inserted
    // field, which won't be mounted until the next layout pass.
    focus_widget: Option<(Id, Vec<Event>)>,
    pick_blocks: Option<Id>,
    embed_prompt: Option<embed::Prompt>,
    bookmark_draft: Option<bookmark::Draft>,
    paste_offer: Option<bookmark::Offer>,
    last_reported: Option<Selection>,
    desired_x: Option<f32>,
    cached_page: Option<Id>,
    layouts: HashMap<Id, CachedRow>,
    measurements: HashMap<Id, Measurement>,
    highlighter: highlighting::Worker,
    pub file_drag: Option<(Option<egui::Pos2>, Vec<std::path::PathBuf>)>,
}

struct PageFacts {
    notes: footnotes::Notes,
    outline: Vec<(Id, usize, String)>,
}

#[derive(Clone, Copy)]
enum Mark {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
}

impl Mark {
    fn enabled(self, m: &Marks) -> bool {
        match self {
            Self::Bold => m.bold,
            Self::Italic => m.italic,
            Self::Underline => m.underline,
            Self::Strike => m.strike,
            Self::Code => m.code,
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
struct LayoutKey {
    touch: bool,
    inset: f32,
    equation_caret: Option<usize>,
    inspector: bool,
    appearance: theme::Appearance,
    available: f32,
    density: f32,
    ordinal: usize,
    kind: BlockKind,
    depth: u8,
    color: Color32,
}

struct CachedRow {
    key: LayoutKey,
    text: RichText,
    galley: Arc<Galley>,
    equations: Arc<[egui::Shape]>,
    row_height: f32,
    pending: Option<highlighting::Pending>,
}

// Offscreen rows need their measured height, not all the shaped glyphs.
struct Measurement {
    key: LayoutKey,
    text: RichText,
    height: f32,
}

impl LayoutKey {
    fn estimated_height(self, text: &RichText) -> f32 {
        let size = self
            .appearance
            .scaled(if self.inspector { 15.5 } else { 16. });
        let line = self.appearance.line_height(size, false).max(22.);
        let chars_per_line = ((self.available - self.inset - 48.) / (0.52 * size)).max(1.);
        let mut bytes = 0;
        let mut breaks = 0;
        for run in &text.runs {
            bytes += run.text.len();
            breaks += run.text.matches('\n').count();
        }
        line * (bytes as f32 / chars_per_line)
            .ceil()
            .max((breaks + 1) as f32)
    }
}

struct Row {
    block: Id,
    rect: Rect,
    galley: Arc<Galley>,
}

impl Row {
    fn first_line(&self) -> Rect {
        self.galley.rows.first().map_or(self.rect, |line| {
            line.rect().translate(self.rect.min.to_vec2())
        })
    }
}

const EMBED_BLOCKS: &str = "Embed blocks";

type Command = (&'static str, Option<BlockKind>, Icon);
static COMMANDS: std::sync::LazyLock<Vec<Command>> = std::sync::LazyLock::new(|| {
    let mut commands = vec![
        ("Paragraph", Some(BlockKind::Paragraph), Icon::Pilcrow),
        ("Heading 1", Some(BlockKind::Heading1), Icon::Heading1),
        ("Heading 2", Some(BlockKind::Heading2), Icon::Heading2),
        ("Heading 3", Some(BlockKind::Heading3), Icon::Heading3),
        ("Bulleted list", Some(BlockKind::Bullet), Icon::List),
        (
            "Numbered list",
            Some(BlockKind::Numbered),
            Icon::ListOrdered,
        ),
        (
            "Checklist",
            Some(BlockKind::Checklist { checked: false }),
            Icon::CheckSquare,
        ),
        ("Quote", Some(BlockKind::Quote), Icon::Quote),
        (
            "Callout",
            Some(BlockKind::Callout {
                tone: CalloutTone::Note,
            }),
            Icon::MessageSquare,
        ),
        (
            "Toggle list",
            Some(BlockKind::Toggle { collapsed: false }),
            Icon::ListCollapse,
        ),
        (
            "Toggle heading 1",
            Some(BlockKind::ToggleHeading {
                level: HeadingLevel::One,
                collapsed: false,
            }),
            Icon::Heading1,
        ),
        (
            "Toggle heading 2",
            Some(BlockKind::ToggleHeading {
                level: HeadingLevel::Two,
                collapsed: false,
            }),
            Icon::Heading2,
        ),
        (
            "Toggle heading 3",
            Some(BlockKind::ToggleHeading {
                level: HeadingLevel::Three,
                collapsed: false,
            }),
            Icon::Heading3,
        ),
        (
            "Progress",
            Some(BlockKind::Progress),
            Icon::ChartNoAxesColumn,
        ),
        (
            "Code block",
            Some(BlockKind::Code {
                language: Language::Auto,
            }),
            Icon::SquareCode,
        ),
        ("Bookmark", Some(BlockKind::Bookmark), Icon::Bookmark),
        ("Image", None, Icon::Image),
        (
            "Table of contents",
            Some(BlockKind::TableOfContents),
            Icon::List,
        ),
        ("Divider", Some(BlockKind::Divider), Icon::Minus),
        ("Child page", None, Icon::FilePlus),
        (
            "Link to page",
            Some(BlockKind::PageLink { page: None }),
            Icon::FileSymlink,
        ),
        (
            "Embed page",
            Some(BlockKind::PageEmbed { page: None }),
            Icon::Glyph("panels-top-left"),
        ),
        (
            EMBED_BLOCKS,
            Some(BlockKind::PageEmbed { page: None }),
            Icon::Glyph("blocks"),
        ),
        ("Database view", None, Icon::Table),
    ];
    commands.extend(
        Kind::ALL
            .iter()
            .map(|&kind| (kind.label(), Some(BlockKind::Widget(kind)), kind.icon())),
    );
    commands.push(("File attachment", None, Icon::FileText));
    commands
});

#[derive(Clone, Copy)]
enum BlockAction {
    Convert(usize),
    Duplicate,
    MoveTo,
    Move(bool),
    Indent(bool),
    Toggle,
    AddTask,
    AddInside,
    Exit,
    GoTo(Id),
    Copy,
    OpenBookmark,
    EditBookmark,
    FinishBookmark,
    SelectPage,
    Focus,
    Remove,
}

impl Editor {
    pub(crate) fn selecting_text(&self) -> bool {
        self.dragging
    }

    pub(crate) fn navigating_text(&self, ctx: &egui::Context) -> bool {
        self.body_id
            .is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
            && !self.dragging
            && !self.finding()
            && self.mention.is_none()
            && self.slash.is_none()
            && self.link_query.is_none()
            && self.focus_widget.is_none()
    }

    pub(crate) fn typing_in_body(&self, ctx: &egui::Context) -> bool {
        self.navigating_text(ctx)
            && self
                .selection
                .is_some_and(|s| !s.structural() && s.anchor.block == s.focus.block)
    }

    /// Only the notebook can promise invalidation after external edits. Other
    /// callers and nested layout editors always derive their own current data.
    pub(crate) fn use_page_cache(&mut self, id: Id, slots: LinkSlots) -> bool {
        self.link_slots = Some(slots);
        if self.cache_page != Some(id) {
            self.page_facts = None;
            self.cache_page = Some(id);
        }
        self.page_facts.is_some()
    }

    pub(crate) fn invalidate_page(&mut self) {
        self.page_facts = None;
        self.cache_page = None;
        self.link_slots = None;
    }

    pub fn selection(&self) -> Option<Selection> {
        self.selection
    }

    pub fn restore_selection(&mut self, selection: Option<Selection>) {
        self.panels.clear();
        self.palette = None;
        self.touch_popup = None;
        self.touch_viewport = None;
        self.insertion_panel = None;
        self.selection = selection;
        self.auto_after_footnotes = false;
        self.request_focus = selection.is_some();
        self.reveal = selection.is_some();
        self.reveal_media = None;
        self.typing = None;
        self.preedit.clear();
        self.slash = None;
        self.mention = None;
        self.link_query = None;
        self.inline_menu = None;
        self.focus_widget = None;
        self.embed_prompt = None;
        self.pick_blocks = None;
        self.bookmark_draft = None;
        self.paste_offer = None;
        self.dragging = false;
        self.desired_x = None;
    }

    fn body_focus_id(ui: &Ui, page: Id) -> egui::Id {
        ui.make_persistent_id(("editor-body", page))
    }

    pub(crate) fn enter_from_title(&mut self, ui: &Ui, page: &Page) {
        let Some(block) = page.blocks.first() else {
            return;
        };
        // The single-line TextEdit reads a copy of the input queue and stops
        // at Enter. Consume just its part so a fast typist can finish the
        // title and start the body (including another Enter) in one frame.
        let submitted = ui.input_mut(|input| {
            let Some(end) = input.events.iter().position(|event| {
                matches!(event, Event::Key { key: Key::Enter, pressed: true, modifiers, .. }
                    if modifiers.matches_logically(Modifiers::NONE))
            }) else {
                return false;
            };
            let mut title_events = 0..=end;
            input.events.retain(|event| {
                title_events.next().is_none()
                    || !matches!(
                        event,
                        Event::Key { .. }
                            | Event::Text(_)
                            | Event::Ime(_)
                            | Event::Copy
                            | Event::Cut
                            | Event::Paste(_)
                            | Event::PasteImage(_)
                    )
            });
            true
        });
        if submitted {
            self.focus_block(block.id);
            // The focus-changing Enter has already been handled. Let the
            // editor process every subsequent keystroke normally.
            let body = Self::body_focus_id(ui, page.id);
            ui.memory_mut(|memory| memory.request_focus(body));
        }
    }

    pub fn focus_block(&mut self, block: Id) {
        self.set_point(block, 0, false);
        self.request_focus = true;
    }

    pub(crate) fn pending_block(&self) -> Option<Id> {
        self.reveal_media
            .or_else(|| {
                self.selection
                    .filter(|_| self.reveal)
                    .map(|s| s.focus.block)
            })
            .or_else(|| self.panels.values().find_map(Editor::pending_block))
    }

    /// Expand ancestors in the same undoable edit as the search or outline
    /// jump. Only widget focus and scrolling wait for the next frame.
    pub fn reveal_block(&mut self, page: &mut Page, block: Id) {
        if let Some(node) = map_node::owner(page, block) {
            let mut doc = map_node::draft(page, node);
            self.reveal_block(&mut doc, block);
            map_node::replace_node(page, node, doc);
            return;
        }
        if let Some(i) = index(page, block) {
            edit::expand_ancestors(page, i);
            if !editable(page.blocks[i].kind) {
                self.restore_selection(None);
                self.reveal_media = Some(block);
            } else {
                self.focus_block(block);
            }
        } else {
            for (at, container) in page.blocks.iter_mut().enumerate() {
                if let Some(Widget::Columns(layout) | Widget::Tabs(layout)) = container
                    .widget
                    .as_mut()
                    .filter(|w| !w.panels().is_empty())
                    .map(Arc::make_mut)
                    && let Some(panel) = layout.reveal(block)
                {
                    self.panels
                        .entry(panel.id)
                        .or_default()
                        .reveal_block(panel, block);
                    edit::expand_ancestors(page, at);
                    break;
                }
            }
        }
    }

    fn format(&mut self, page: &mut Page, mark: Mark) {
        if page.locked || !self.can_format(page) {
            return;
        }
        let selected = self.copy_blocks(page);
        let toggle_to = if selected.is_empty() {
            !mark.enabled(&self.selected_marks(page))
        } else {
            !selected
                .iter()
                .filter(|block| !plain_text(block.kind))
                .flat_map(|block| &block.text.runs)
                .all(|run| mark.enabled(&run.marks))
        };
        self.apply_marks(page, |style| match mark {
            Mark::Bold => style.bold = toggle_to,
            Mark::Italic => style.italic = toggle_to,
            Mark::Underline => style.underline = toggle_to,
            Mark::Strike => style.strike = toggle_to,
            Mark::Code => style.code = toggle_to,
        });
    }

    fn command(&mut self, page: &mut Page, command: usize) -> Option<EditorAction> {
        self.slash = None;
        self.insertion_panel = None;
        self.request_focus = true;
        if let Some(mut kind) = COMMANDS[command].1 {
            if !editable(kind) {
                self.insert_block(page, kind);
                if COMMANDS[command].0 == EMBED_BLOCKS {
                    self.pick_blocks = self.focus_widget.as_ref().map(|(id, _)| *id);
                }
            } else if let Some(i) = self.selection.and_then(|s| index(page, s.focus.block)) {
                if editable(page.blocks[i].kind) {
                    page.blocks[i].bookmark = None;
                    page.blocks[i].folded = false;
                    if !matches!(kind, BlockKind::Checklist { .. }) {
                        page.blocks[i].reminder = None;
                    }
                    if !matches!(kind, BlockKind::Callout { .. }) {
                        page.blocks[i].callout_icon = None;
                    }
                    if kind != BlockKind::Progress {
                        page.blocks[i].progress = None;
                    }
                    if let Some(collapsed) = kind.collapsed_mut() {
                        *collapsed = page.blocks[i].kind.is_collapsed();
                    }
                    if plain_text(kind) {
                        page.blocks[i].text = RichText::from_plain(page.blocks[i].text.plain());
                        self.typing = None;
                    }
                    page.blocks[i].kind = kind;
                } else {
                    self.insert_block(page, kind);
                }
            }
            None
        } else {
            Some(match COMMANDS[command].0 {
                "Child page" => EditorAction::AddChild,
                "Image" | "File attachment" => {
                    let at = self.selection.map_or_else(
                        || Placement::End(page.blocks.last().map(|b| b.id)),
                        |s| Placement::Cursor(s.focus.block, s.focus.offset),
                    );
                    EditorAction::Attachment(Request::Choose(at, COMMANDS[command].0 == "Image"))
                }
                _ => EditorAction::AddEmbed,
            })
        }
    }

    #[cfg(test)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        page: &mut Page,
        names: &[PageLink],
        inspector: bool,
        mut embed: impl FnMut(&mut Ui, Id),
    ) -> Option<EditorAction> {
        let workspace = crate::model::Workspace::default();
        let owner = page.id;
        self.document(ui, page, names, inspector, &mut |ui, slot| {
            match slot {
                Embedded::Page(..) => {}
                Embedded::ProgressView(source) => progress::view_picker(ui, source, &workspace),
                Embedded::Progress(source) => progress::database(
                    ui,
                    source,
                    &workspace,
                    &mut crate::database_ui::DatabaseUi::default(),
                    false,
                ),
                Embedded::Database(view) => embed(ui, view),
                Embedded::Widget(block, anchors, focus) => {
                    return crate::widgets::show(
                        ui,
                        block,
                        &workspace,
                        owner,
                        anchors,
                        crate::widgets::Render {
                            active: true,
                            focus,
                            search: None,
                        },
                    )
                    .map(|event| EditorAction::Widget(block.id, event));
                }
            }
            None
        })
    }

    pub(crate) fn document(
        &mut self,
        ui: &mut Ui,
        page: &mut Page,
        names: &[PageLink],
        inspector: bool,
        host: &mut Host<'_>,
    ) -> Option<EditorAction> {
        let mut file_target = FileTarget {
            pointer: self.file_drag.as_ref().and_then(|(pos, _)| *pos),
            placement: None,
        };
        let catalog = PageCatalog {
            owner: page.id,
            names,
        };
        self.document_body(ui, page, catalog, inspector, host, &mut file_target)
    }

    fn document_body(
        &mut self,
        ui: &mut Ui,
        page: &mut Page,
        catalog: PageCatalog<'_>,
        inspector: bool,
        host: &mut Host<'_>,
        file_target: &mut FileTarget,
    ) -> Option<EditorAction> {
        let names = catalog.names;
        let editor_id = Self::body_focus_id(ui, page.id);
        self.body_id = Some(editor_id);
        let appearance = theme::appearance(ui);
        let locked = page.locked;
        let touch = theme::touch(ui.ctx());
        // egui's parent ScrollArea needs the drag gesture. Defer caret
        // placement until release so a swipe never edits or selects text.
        let finger = ui.input(|i| i.has_touch_screen());
        let text_sense = if finger {
            Sense::CLICK
        } else {
            Sense::CLICK | Sense::DRAG
        };
        if finger {
            self.dragging = false;
        }
        if locked {
            self.slash = None;
            self.mention = None;
            self.paste_offer = None;
            self.link_query = None;
            self.embed_prompt = None;
            self.pick_blocks = None;
            self.bookmark_draft = None;
            self.file_drag = None;
            self.preedit.clear();
            self.typing = None;
        }
        let PageFacts { notes, outline } = self.page_facts.take().unwrap_or_else(|| PageFacts {
            notes: footnotes::prepare(page),
            outline: blocks::outline(page),
        });
        // The chooser is a foreground Area, so ordinary Popup dismissal
        // doesn't apply. Let an outside press reach the new target as usual.
        if self.slash.is_some() {
            let commands = egui::LayerId::new(egui::Order::Foreground, editor_id.with("commands"));
            let (pressed, pointer) =
                ui.input(|i| (i.pointer.any_pressed(), i.pointer.interact_pos()));
            let over_menu = pointer.is_some_and(|p| ui.ctx().layer_id_at(p) == Some(commands));
            if !over_menu && (pressed || !ui.memory(|m| m.has_focus(editor_id))) {
                self.slash = None;
                self.slash_scroll = false;
                ui.ctx().request_repaint();
            }
        }
        if self
            .bookmark_draft
            .as_ref()
            .is_some_and(|draft| !draft.current(page))
        {
            self.bookmark_draft = None;
        }
        if self
            .selection
            .is_some_and(|s| index(page, s.focus.block).is_none())
        {
            self.restore_selection(None);
        }
        // This focus target remains mounted when a block splits or moves.
        let body = ui.interact(
            Rect::from_min_size(ui.next_widget_position(), egui::Vec2::ZERO),
            editor_id,
            Sense::focusable_noninteractive(),
        );
        body.widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, "Page content")
        });
        if self.layout_depth == 0 {
            input::begin_fields(ui);
            if let Some(field) = self.native_field.take()
                && input::select_page_from_field(ui, field)
            {
                egui::Popup::close_all(ui.ctx());
                self.select_page(page);
                self.request_focus = false;
                body.request_focus();
            }
        }
        let entering = std::mem::take(&mut self.request_focus);
        let switching_focus = entering && !body.has_focus();
        if entering {
            if let Some(i) = self.selection.and_then(|s| index(page, s.focus.block))
                && !editable(page.blocks[i].kind)
            {
                let first = edit::visible(&page.blocks).find(|&n| editable(page.blocks[n].kind));
                if let Some(n) = first {
                    self.set_point(page.blocks[n].id, 0, false);
                } else {
                    self.restore_selection(None);
                }
            }
            body.request_focus();
        }
        if body.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    editor_id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        tab: true,
                        escape: true,
                    },
                )
            });
        }
        let focused_at_start = body.has_focus();
        let block_range = self.selection.and_then(|s| s.block_range(page));
        let whole_page = block_range.is_some();
        let mut row_rects = Vec::new();
        let selection = self.selection.and_then(|s| bounds(page, s));
        let mut rows = Vec::new();
        if locked || !self.markdown_on_double_click {
            self.source = None;
        }
        let mut pointed = None;
        let middle_pos = ui
            .input(|i| {
                i.events.iter().find_map(|event| match event {
                    Event::MiddleClickPaste { pos, .. } => Some(*pos),
                    _ => None,
                })
            })
            .filter(|&pos| {
                ui.ctx()
                    .layer_id_at(pos)
                    .is_none_or(|layer| layer == ui.layer_id())
            })
            .map(|pos| {
                ui.ctx()
                    .layer_transform_from_global(ui.layer_id())
                    .unwrap_or_default()
                    * pos
            })
            .filter(|&pos| ui.clip_rect().contains(pos));
        let mut middle = None;
        let mut action = None;
        let mut block_action = None;
        let mut landing = block_drag::Landing::new(ui, self.layout_depth);
        let file_drag = self.file_drag.take();
        let reveal_media = self.reveal_media.take();
        let mut last_bottom = ui.next_widget_position().y;
        let mut ordinal_at_depth = [0usize; 256];
        if self.cached_page != Some(page.id) {
            self.layouts.clear();
            self.measurements.clear();
            self.cached_page = Some(page.id);
        } else if self.layouts.len() + self.measurements.len()
            > page.blocks.len().saturating_mul(2).max(16)
        {
            self.layouts.clear();
            self.measurements.clear();
        }
        let focus_index = self.selection.and_then(|s| index(page, s.focus.block));
        let mut previous_kind: Option<BlockKind> = None;
        // A child in Trash has no active link. Keep the placement in storage
        // so restoring the child restores its original position too.
        let slots = self.link_slots.clone();
        let lookup = |id: Id| match &slots {
            Some(slots) => slots.get(&id).and_then(|&i| names.get(i)),
            None => names.iter().find(|p| p.id == id),
        };
        let visible = edit::visible(&page.blocks)
            .filter(|&i| {
                !matches!(page.blocks[i].kind, BlockKind::ChildPage { page: id }
                if lookup(id).is_none())
            })
            .collect::<Vec<_>>();
        let mut focus_widget = self.focus_widget.take();
        // Only estimate below the viewport. The position of visible rows and
        // focus/find targets must always include exact preceding heights.
        let windowed = visible.len() >= 128 && self.layout_depth == 0;
        let reveal_through = windowed
            .then(|| {
                visible.iter().rev().copied().find(|&i| {
                    let id = page.blocks[i].id;
                    self.find_marks.revealing(id)
                        || reveal_media == Some(id)
                        || (self.reveal && focus_index == Some(i))
                })
            })
            .flatten();
        let viewport = ui.clip_rect().expand(180.);
        let mut callouts = blocks::Callouts::default();
        for &i in &visible {
            let progress = blocks::Progress::read(&page.blocks, i);
            let block = &mut page.blocks[i];
            callouts.close(ui, block.depth, &mut last_bottom);
            // Put section spacing before the heading, outside the measured
            // row. A folded or hidden block never contributes its own gap.
            if let Some(previous) = previous_kind {
                ui.add_space(4.);
                if block.kind.heading_level().is_some() {
                    ui.add_space(10.);
                } else if inspector
                    && previous == BlockKind::Paragraph
                    && matches!(block.kind, BlockKind::Checklist { .. })
                {
                    ui.add_space(6.);
                }
            }
            previous_kind = Some(block.kind);
            let depth = usize::from(block.depth);
            let ordinal = if block.kind == BlockKind::Numbered {
                ordinal_at_depth[depth] += 1;
                ordinal_at_depth[depth]
            } else {
                ordinal_at_depth[depth] = 0;
                0
            };
            ordinal_at_depth[depth + 1..].fill(0);
            let width = ui.available_width();
            let margin = if self.layout_depth == 0 {
                (ui.next_widget_position().x - ui.clip_rect().left()).max(0.)
            } else {
                0.
            };
            let gutter = if touch && !locked {
                (36. - margin).max(0.)
            } else {
                0.
            };
            // In very narrow nested panels, give cards the full width and
            // put their block menu on its own line.
            let above = gutter > 0. && width - gutter < 220. && !editable(block.kind);
            let indent = (depth.min(16) * 16) as f32;
            let inset = if above {
                0.
            } else if touch {
                gutter + indent.min((width - gutter - 220.).max(0.))
            } else {
                indent
            };
            let padding = callouts.begin(ui, block, inset);
            // Keep the current equation layout under a pointer drag. Its source
            // can be wider than the typeset expression and wrap differently.
            let equation_caret = if self.dragging && !locked {
                self.layouts
                    .get(&block.id)
                    .and_then(|row| row.key.equation_caret)
            } else {
                self.selection
                    .filter(|s| {
                        focused_at_start
                            && !locked
                            && s.scope == SelectionScope::Text
                            && s.anchor.block == block.id
                            && s.focus.block == block.id
                            && !plain_text(block.kind)
                            && block.text.runs.iter().any(|r| r.text.contains('$'))
                    })
                    .map(|s| s.focus.offset)
            };
            let key = LayoutKey {
                touch,
                inset,
                equation_caret,
                inspector,
                appearance,
                available: ui.available_width() - padding,
                density: ui.ctx().pixels_per_point(),
                ordinal,
                kind: block.kind,
                depth: block.depth,
                color: ui.visuals().text_color(),
            };
            let keep_focus = self.source.as_ref().is_some_and(|s| s.id == block.id)
                || self.find_marks.revealing(block.id)
                || focus_index.is_some_and(|n| i.abs_diff(n) <= 1);
            if windowed
                && !keep_focus
                && matches!(
                    block.kind,
                    BlockKind::Paragraph
                        | BlockKind::Numbered
                        | BlockKind::Bullet
                        | BlockKind::Checklist { .. }
                        | BlockKind::Code { .. }
                )
            {
                let start = ui.next_widget_position();
                let measured = self
                    .measurements
                    .get(&block.id)
                    .filter(|r| r.key == key && r.text == block.text)
                    .map(|r| r.height)
                    .or_else(|| {
                        self.layouts
                            .get(&block.id)
                            .filter(|r| r.key == key && r.text == block.text)
                            .map(|r| r.row_height)
                    });
                let below = start.y > viewport.bottom();
                let above = measured.is_some_and(|h| start.y + h < viewport.top());
                if above
                    || (below
                        && (measured.is_some() || reveal_through.is_none_or(|target| target < i)))
                {
                    let height = measured.unwrap_or_else(|| key.estimated_height(&block.text));
                    if let Some(old) = self.layouts.remove(&block.id)
                        && measured.is_some()
                    {
                        self.measurements.insert(
                            block.id,
                            Measurement {
                                key,
                                text: old.text,
                                height,
                            },
                        );
                    }
                    let rect = Rect::from_min_size(start, vec2(key.available, height));
                    ui.allocate_space(rect.size());
                    row_rects.push((block.id, rect));
                    last_bottom = rect.bottom();
                    continue;
                }
                self.measurements.remove(&block.id);
            }
            // A preview's dimensions may change while it loads or is edited.
            let prior = self
                .layouts
                .get_mut(&block.id)
                .filter(|row| row.key == key && block.kind != BlockKind::Bookmark);
            let previous_job = prior
                .as_ref()
                .filter(|row| matches!(key.kind, BlockKind::Code { .. }) && row.text != block.text)
                .map(|row| row.galley.job.clone());
            let mut hit = prior.filter(|row| row.text == block.text);
            if let Some(row) = &mut hit
                && let Some(mut job) = row.pending.as_ref().and_then(highlighting::Pending::ready)
            {
                job.wrap = row.galley.job.wrap.clone();
                code_spacing(&mut job, appearance);
                row.galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                row.pending = None;
            }
            if !keep_focus && let Some(row) = &hit {
                let size = vec2(key.available, row.row_height);
                let estimated = Rect::from_min_size(ui.next_widget_position(), size);
                if !ui.clip_rect().expand(70.0).intersects(estimated) {
                    ui.allocate_space(size);
                    row_rects.push((block.id, estimated));
                    last_bottom = estimated.bottom();
                    continue;
                }
            }
            let cached = hit.map(|row| (row.galley.clone(), row.equations.clone()));
            let mut new_layout = None;
            let mut pending = None;
            let row_ui = ui.push_id(block.id, |ui| {
                if padding > 0. {
                    ui.set_width(key.available);
                }
                let fill = ui.painter().add(egui::Shape::Noop);
                let row_width = ui.available_width();
                let mut handle_x = ui.next_widget_position().x;
                let header =
                    above.then(|| ui.allocate_exact_size(vec2(34., 34.), Sense::hover()).0);
                let result = ui
                    .horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = if inspector { 10.0 } else { 8.0 };
                        if touch {
                            ui.set_min_height(32.);
                        }
                        if inset > 0. {
                            ui.add_space(inset);
                        }
                        handle_x = ui.next_widget_position().x;
                        // A slash command can be followed by text in the same
                        // frame. Deliver it to the new widget or picker only.
                        let focus = if let Some((_, mut events)) =
                            focus_widget.take_if(|(id, _)| *id == block.id)
                            && !locked
                        {
                            if !events.is_empty() {
                                ui.input_mut(|i| {
                                    events.append(&mut i.events);
                                    i.events = events;
                                });
                            }
                            true
                        } else {
                            false
                        };
                        match block.kind {
                            BlockKind::Widget(kind) => {
                                if let Some(Widget::Columns(sections) | Widget::Tabs(sections)) =
                                    block
                                        .widget
                                        .as_mut()
                                        .filter(|w| !w.panels().is_empty())
                                        .map(Arc::make_mut)
                                {
                                    if self.layout_depth >= MAX_LAYOUT_DEPTH {
                                        ui.weak("Move this layout up a level to edit it.");
                                        return;
                                    }
                                    crate::widgets::card(ui, kind, block.background, |ui| {
                                        sections.show(
                                            ui,
                                            kind == Kind::Tabs,
                                            locked,
                                            |ui, panel| {
                                                panel.locked = locked;
                                                let editor =
                                                    self.panels.entry(panel.id).or_default();
                                                editor.layout_depth = self.layout_depth + 1;
                                                editor.find_marks.clone_from(&self.find_marks);
                                                if let Some(op) = editor.document_body(
                                                    ui,
                                                    panel,
                                                    catalog,
                                                    true,
                                                    host,
                                                    file_target,
                                                ) {
                                                    if matches!(
                                                        op,
                                                        EditorAction::AddChild
                                                            | EditorAction::AddEmbed
                                                    ) {
                                                        self.insertion_panel = Some(panel.id);
                                                    }
                                                    action = Some(op);
                                                }
                                                if editor.selection.is_some_and(|s| {
                                                    s.scope == SelectionScope::Page
                                                }) && editor.body_id.is_some_and(|id| {
                                                    ui.memory(|m| m.has_focus(id))
                                                }) {
                                                    editor.restore_selection(None);
                                                    block_action =
                                                        Some((i, BlockAction::SelectPage));
                                                }
                                            },
                                        );
                                    });
                                } else if let Some(op) =
                                    host(ui, Embedded::Widget(block, &notes.anchors, focus))
                                {
                                    action = Some(op);
                                }
                                return;
                            }
                            BlockKind::Image { .. } | BlockKind::File => {
                                use media::MediaAction;
                                if let Some(op) = media::show(ui, block, locked, &self.find_marks) {
                                    let request = match op {
                                        MediaAction::Save => {
                                            block.attachment.clone().map(Request::Save)
                                        }
                                        MediaAction::Open => {
                                            block.attachment.clone().map(Request::Open)
                                        }
                                        MediaAction::Replace => Some(Request::Choose(
                                            Placement::Replace(block.id),
                                            matches!(block.kind, BlockKind::Image { .. }),
                                        )),
                                        MediaAction::Exit
                                        | MediaAction::Remove
                                        | MediaAction::SelectPage => {
                                            block_action = Some((
                                                i,
                                                match op {
                                                    MediaAction::Remove => BlockAction::Remove,
                                                    MediaAction::SelectPage => {
                                                        BlockAction::SelectPage
                                                    }
                                                    _ => BlockAction::Exit,
                                                },
                                            ));
                                            None
                                        }
                                    };
                                    if let Some(req) = request {
                                        action = Some(EditorAction::Attachment(req));
                                    }
                                }
                                return;
                            }
                            BlockKind::Bookmark => {
                                if !locked
                                    && focused_at_start
                                    && !whole_page
                                    && self.bookmark_draft.is_none()
                                    && let Some(selection) = self.selection
                                    && selection.anchor.block == block.id
                                    && selection.focus.block == block.id
                                {
                                    self.bookmark_draft =
                                        Some(bookmark::Draft::new(block, selection));
                                    self.reveal = false;
                                }
                                let draft = self
                                    .bookmark_draft
                                    .as_mut()
                                    .filter(|draft| draft.id == block.id);
                                if let Some(op) = bookmark::card(ui, block, draft, locked) {
                                    block_action = Some((i, op));
                                }
                                return;
                            }
                            BlockKind::TableOfContents => {
                                if let Some(op) = blocks::contents(ui, &outline, block.background) {
                                    block_action = Some((i, op));
                                }
                                return;
                            }
                            BlockKind::PageLink { page: mut target }
                            | BlockKind::PageEmbed { page: mut target } => {
                                let initial = target;
                                let embed = matches!(block.kind, BlockKind::PageEmbed { .. });
                                let linked = initial
                                    .and_then(lookup)
                                    .filter(|p| !p.database && (!embed || p.id != catalog.owner));
                                let mut controls = |ui: &mut Ui| {
                                    picker::page_link(
                                        ui,
                                        catalog,
                                        &mut target,
                                        linked,
                                        focus,
                                        locked,
                                        embed.then_some(block.embedded_blocks.as_slice()),
                                    )
                                };
                                let (open, choose) = if embed {
                                    crate::widgets::surface(ui, None, block.background, |ui| {
                                        let (open, choose) = ui.horizontal(controls).inner;
                                        let preview = linked.and_then(|p| {
                                            host(ui, Embedded::Page(p.id, &block.embedded_blocks))
                                        });
                                        (open.or(preview), choose)
                                    })
                                } else {
                                    controls(ui)
                                };
                                if let Some(open) = open {
                                    action = Some(open);
                                }
                                if choose && let Some(source) = initial {
                                    self.embed_prompt = Some(embed::Prompt::new(
                                        block.id,
                                        source,
                                        &block.embedded_blocks,
                                    ));
                                } else if target != initial
                                    && embed
                                    && (self.pick_blocks == Some(block.id)
                                        || !block.embedded_blocks.is_empty())
                                    && let Some(source) = target
                                {
                                    // The page choice is provisional until the user applies
                                    // their selection. Never show the whole page in between.
                                    self.embed_prompt =
                                        Some(embed::Prompt::new(block.id, source, &[]));
                                } else if target != initial {
                                    self.request_focus = true;
                                    block.embedded_blocks.clear();
                                    block.kind = if embed {
                                        BlockKind::PageEmbed { page: target }
                                    } else {
                                        BlockKind::PageLink { page: target }
                                    };
                                }
                                return;
                            }
                            BlockKind::Divider => {
                                let (r, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 17.0),
                                    Sense::hover(),
                                );
                                ui.painter().hline(
                                    r.x_range(),
                                    r.center().y,
                                    ui.visuals().widgets.noninteractive.bg_stroke,
                                );
                                return;
                            }
                            BlockKind::ChildPage { page: id } => {
                                let Some(child) = lookup(id) else {
                                    return;
                                };
                                let title = child.title.as_str();
                                let icon = crate::page_icons::image(
                                    ui,
                                    child.icon.as_deref(),
                                    child.fallback_icon(),
                                    16.0,
                                    theme::palette().muted,
                                );
                                let button = ui
                                    .add(
                                        egui::Button::new((
                                            icon,
                                            egui::RichText::new(title)
                                                .color(theme::palette().nav_text),
                                        ))
                                        .min_size(vec2(0., 30.))
                                        .right_text(
                                            theme::icon(ui, Icon::ChevronRight, 14.)
                                                .tint(theme::palette().muted),
                                        )
                                        .frame_when_inactive(false)
                                        .truncate(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .accessible_name(format!("Open {title}"));
                                child.preview(&button, None);
                                if let Some(open) = page_button(&button, id) {
                                    action = Some(open);
                                }
                                return;
                            }
                            BlockKind::DatabaseView { view } => {
                                crate::widgets::surface(ui, None, block.background, |ui| {
                                    host(ui, Embedded::Database(view))
                                });
                                return;
                            }
                            _ => {}
                        }
                        if self
                            .source
                            .as_ref()
                            .is_some_and(|source| source.id == block.id)
                        {
                            let mut source = self.source.take().unwrap();
                            if source.matches(block) {
                                if source.show(ui, block) {
                                    self.source = Some(source);
                                }
                                return;
                            }
                        }
                        let surface = blocks::text_surface(
                            ui,
                            block,
                            ordinal,
                            &progress,
                            locked,
                            host,
                            |ui, block| {
                                let composing = focused_at_start
                                    && self.selection.is_some_and(|s| s.focus.block == block.id)
                                    && !self.preedit.is_empty();
                                let mut composed;
                                let mut preedit_range = None;
                                let text = if composing {
                                    composed = block.text.clone();
                                    let s = self.selection.unwrap();
                                    let at = s.focus.offset.min(block.text.len());
                                    let range = if s.anchor.block == block.id {
                                        at.min(s.anchor.offset)..at.max(s.anchor.offset)
                                    } else {
                                        at..at
                                    };
                                    let marks = self
                                        .typing
                                        .clone()
                                        .unwrap_or_else(|| block.text.marks_at(at));
                                    preedit_range = Some(
                                        range.start..range.start + self.preedit.chars().count(),
                                    );
                                    composed
                                        .replace(range, RichText::with_marks(&self.preedit, marks));
                                    &composed
                                } else {
                                    &block.text
                                };
                                let trailing = if matches!(block.kind, BlockKind::Checklist { .. })
                                {
                                    crate::database_ui::dates::TASK_SIZE
                                        + ui.spacing().item_spacing.x
                                } else {
                                    0.
                                };
                                let width = (ui.available_width() - trailing).max(22.0);
                                let (mut galley, equations) =
                                    if let Some(cached) = cached.filter(|_| !composing) {
                                        cached
                                    } else {
                                        let fresh =
                                            if let BlockKind::Code { language } = block.kind {
                                                let font =
                                                    FontId::monospace(appearance.scaled(
                                                        if inspector { 14.0 } else { 14.5 },
                                                    ));
                                                let (mut draft, next) = self.highlighter.layout(
                                                    ui,
                                                    language,
                                                    text.plain(),
                                                    font,
                                                    previous_job.as_deref(),
                                                    composing,
                                                );
                                                pending = next;
                                                code_spacing(&mut draft, appearance);
                                                draft.wrap.max_width = width;
                                                draft.wrap.break_anywhere = true;
                                                (
                                                    ui.fonts_mut(|fonts| fonts.layout_job(draft)),
                                                    Arc::default(),
                                                )
                                            } else {
                                                layout(
                                                    ui,
                                                    block.kind,
                                                    text,
                                                    width,
                                                    inspector,
                                                    key.equation_caret,
                                                )
                                            };
                                        if !composing {
                                            new_layout = Some(fresh.clone());
                                        }
                                        fresh
                                    };
                                let (rect, response) = ui.allocate_exact_size(
                                    vec2(
                                        width,
                                        galley
                                            .size()
                                            .y
                                            .max(appearance.scaled(22.0).clamp(18.0, 22.0)),
                                    ),
                                    text_sense,
                                );
                                let response = response.on_hover_cursor(egui::CursorIcon::Text);
                                response.widget_info(|| {
                                    egui::WidgetInfo::text_edit(
                                        true,
                                        block.text.plain(),
                                        block.text.plain(),
                                        "Page content",
                                    )
                                });
                                if response.secondary_clicked() {
                                    // A block can contain multiple links. Keep the target
                                    // stable while the pointer moves into its menu.
                                    self.inline_menu = response
                                        .interact_pointer_pos()
                                        .and_then(|pos| {
                                            inline_link_at(&galley, text, pos - rect.min)
                                                .filter(|link| !matches!(link, Link::Url(_)))
                                        })
                                        .map(|page| (response.id, page));
                                }
                                if !notes.bodies.is_empty()
                                    && let Some(pos) = response.hover_pos()
                                {
                                    footnotes::preview(
                                        &response,
                                        &galley,
                                        pos - rect.min,
                                        text,
                                        &notes.bodies,
                                    );
                                }
                                if let Some((owner, target)) = self.inline_menu.as_ref()
                                    && *owner == response.id
                                {
                                    if let Some(destination) = menu::page_context(&response) {
                                        action = match target {
                                            Link::Page(id) => {
                                                Some(EditorAction::OpenPage(*id, Some(destination)))
                                            }
                                            Link::Database(id) => Some(EditorAction::OpenDatabase(
                                                *id,
                                                Some(destination),
                                            )),
                                            Link::Block(id) => Some(EditorAction::OpenBlock(
                                                *id,
                                                Some(destination),
                                            )),
                                            Link::Url(_) => None,
                                        };
                                    }
                                    if !egui::Popup::is_id_open(
                                        ui.ctx(),
                                        egui::Popup::default_response_id(&response),
                                    ) {
                                        self.inline_menu = None;
                                    }
                                }
                                if response.contains_pointer()
                                    || response.clicked()
                                    || response.long_touched()
                                {
                                    ui.output_mut(|o| o.mutable_text_under_cursor = !locked);
                                    if let Some(pos) = ui.input(|s| s.pointer.interact_pos()) {
                                        let hit = inline_link_at(&galley, text, pos - rect.min);
                                        if let Some(ref link) = hit {
                                            picker::link_preview(&response, names, link, locked);
                                        }
                                        let character =
                                            galley.cursor_from_pos(pos - rect.min).index.0;
                                        let at = snap(
                                            &block.text.plain(),
                                            character.min(block.text.len()),
                                        );
                                        let select_word = response.long_touched() && hit.is_none();
                                        if (!finger && ui.input(|s| s.pointer.primary_pressed()))
                                            || select_word
                                            || response.clicked()
                                            || response.double_clicked()
                                            || response.triple_clicked()
                                        {
                                            pointed = Some((
                                                block.id,
                                                at,
                                                response.double_clicked() || select_word,
                                                response.double_clicked(),
                                                response.triple_clicked(),
                                                hit,
                                            ));
                                        }
                                    }
                                }
                                if let Some(pos) = middle_pos.filter(|&pos| rect.contains(pos)) {
                                    let at = galley.cursor_from_pos(pos - rect.min).index.0;
                                    middle = Some((
                                        block.id,
                                        snap(&block.text.plain(), at.min(block.text.len())),
                                    ));
                                }
                                let selected = selection
                                    .map(|(a, b)| selected_range(a, b, i, block.text.len()));
                                if !whole_page
                                    && !composing
                                    && let Some(range) = selected.filter(|r| !r.is_empty())
                                {
                                    egui::text_selection::visuals::paint_text_selection(
                                        &mut galley,
                                        ui.visuals(),
                                        &CCursorRange::two(
                                            CCursor::new(range.start),
                                            CCursor::new(range.end),
                                        ),
                                        None,
                                    );
                                }
                                ui.painter().galley(
                                    rect.min,
                                    galley.clone(),
                                    ui.visuals().text_color(),
                                );
                                if !equations.is_empty() && ui.is_rect_visible(rect) {
                                    ui.painter().extend(equations.iter().cloned().map(
                                        |mut shape| {
                                            shape.translate(rect.min.to_vec2());
                                            shape
                                        },
                                    ));
                                }
                                if !composing {
                                    self.find_marks.paint(ui, block.id, rect.min, &galley);
                                }
                                if let Some(range) = preedit_range {
                                    let first =
                                        galley.layout_from_cursor(CCursor::new(range.start));
                                    let last = galley.layout_from_cursor(CCursor::new(range.end));
                                    for line in first.row..=last.row {
                                        let row = &galley.rows[line];
                                        let left = if line == first.row {
                                            row.x_offset(first.column)
                                        } else {
                                            0.0
                                        };
                                        let right = if line == last.row {
                                            row.x_offset(last.column)
                                        } else {
                                            row.size.x
                                        };
                                        let origin = rect.min + row.pos.to_vec2();
                                        ui.painter().hline(
                                            origin.x + left..=origin.x + right,
                                            origin.y + row.size.y - 1.0,
                                            ui.visuals().ime_composition.active_underline_stroke,
                                        );
                                    }
                                }
                                if !locked
                                    && block.text.is_empty()
                                    && !composing
                                    && self.slash.is_none()
                                    && let Some(label) = blocks::hint(block.kind, i == 0)
                                {
                                    // Keep the real empty galley for hit testing, selection and IME.
                                    // Only the painted hint differs from the first line of text.
                                    let mut format = galley.job.sections[0].format.clone();
                                    format.color = ui.visuals().weak_text_color();
                                    let mut hint = LayoutJob::single_section(label.into(), format);
                                    hint.first_row_min_height = galley.job.first_row_min_height;
                                    hint.wrap.max_width = width;
                                    hint.wrap.max_rows = 1;
                                    let hint = ui.fonts_mut(|fonts| fonts.layout_job(hint));
                                    ui.painter().galley(
                                        rect.min,
                                        hint,
                                        ui.visuals().weak_text_color(),
                                    );
                                }
                                let row = Row {
                                    block: block.id,
                                    rect,
                                    galley,
                                };
                                let first = row.first_line();
                                rows.push(row);
                                first
                            },
                        );
                        if let Some(op) = surface {
                            block_action = Some((i, op));
                        }
                        if matches!(block.kind, BlockKind::Checklist { .. })
                            && let Some(row) = rows.last()
                        {
                            let hovered = touch || ui.rect_contains_pointer(row.rect);
                            let size = crate::database_ui::dates::TASK_SIZE;
                            ui.allocate_ui_with_layout(
                                vec2(size, row.first_line().height()),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if locked {
                                        ui.disable();
                                    }
                                    crate::database_ui::dates::checklist_picker(
                                        ui,
                                        &mut block.reminder,
                                        hovered,
                                    );
                                },
                            );
                        }
                    })
                    .response;
                if !locked {
                    let row = result.rect;
                    let first = if let Some(r) = rows.last().filter(|r| {
                        r.block == block.id && !matches!(block.kind, BlockKind::Code { .. })
                    }) {
                        r.first_line()
                    } else {
                        let mut header = row;
                        let limit = match block.kind {
                            BlockKind::Widget(_)
                            | BlockKind::DatabaseView { .. }
                            | BlockKind::PageEmbed { .. }
                            | BlockKind::Code { .. } => 46.,
                            _ => 30.,
                        };
                        header.set_height(row.height().min(limit));
                        header
                    };
                    let slot = if touch {
                        header.unwrap_or_else(|| {
                            Rect::from_center_size(
                                egui::pos2(handle_x - 19., first.center().y.max(row.top() + 16.)),
                                vec2(34., 32.),
                            )
                        })
                    } else {
                        Rect::from_center_size(
                            egui::pos2(handle_x - 11., first.center().y),
                            vec2(20., 23.),
                        )
                    };
                    let mut margin = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("block-handle")
                            .layout(egui::Layout::left_to_right(egui::Align::Center))
                            .max_rect(slot),
                    );
                    let gutter = menu::trigger(
                        egui::Button::new(())
                            .frame_when_inactive(false)
                            .min_size(slot.size()),
                    )
                    .ui(&mut margin, |ui| {
                        menu::bounded(ui, |ui| {
                            if touch && menu::action(ui, Icon::Plus, "Continue below").clicked() {
                                block_action = Some((i, BlockAction::Exit));
                                ui.close();
                            }
                            if editable(block.kind) {
                                menu::submenu(ui, Icon::RefreshCw, "Turn into", |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(
                                            (ui.ctx().content_rect().height() - 40.)
                                                .clamp(72., 365.),
                                        )
                                        .show(ui, |ui| {
                                            for (c, &(name, kind, icon)) in
                                                COMMANDS.iter().enumerate()
                                            {
                                                if kind.is_some()
                                                    && available_at(kind, self.layout_depth)
                                                    && menu::action(ui, icon, name).clicked()
                                                {
                                                    block_action =
                                                        Some((i, BlockAction::Convert(c)));
                                                    ui.close();
                                                }
                                            }
                                        });
                                });
                                ui.separator();
                            }
                            formatting::background_menu(ui, block);
                            use crate::shortcuts::{self, Action};
                            let duplicate =
                                shortcuts::hint(ui.ctx(), Action::Duplicate, "Duplicate");
                            let move_to =
                                shortcuts::hint(ui.ctx(), Action::MoveBlock, "Move to page…");
                            for (icon, label, op) in [
                                (Icon::Copy, duplicate.as_str(), BlockAction::Duplicate),
                                (
                                    Icon::Glyph("folder-input"),
                                    move_to.as_str(),
                                    BlockAction::MoveTo,
                                ),
                                (Icon::ArrowUp, "Move up", BlockAction::Move(false)),
                                (Icon::ArrowDown, "Move down", BlockAction::Move(true)),
                                (Icon::IndentIncrease, "Indent", BlockAction::Indent(true)),
                                (Icon::IndentDecrease, "Outdent", BlockAction::Indent(false)),
                            ] {
                                if menu::action(ui, icon, label).clicked() {
                                    block_action = Some((i, op));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if menu::danger(ui, Icon::Trash2, "Remove from page").clicked() {
                                block_action = Some((i, BlockAction::Remove));
                                ui.close();
                            }
                        })
                    })
                    .0;
                    let gutter = if finger {
                        gutter
                    } else {
                        gutter
                            .interact(Sense::drag())
                            .on_hover_text("Block actions · drag to move")
                    };
                    gutter.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, "Block actions")
                    });
                    let row_hover =
                        Rect::from_x_y_ranges(gutter.rect.left()..=row.right(), first.y_range())
                            .union(gutter.rect);
                    if touch
                        || gutter.has_focus()
                        || gutter.dragged()
                        || ui.rect_contains_pointer(row_hover)
                    {
                        let (glyph, size) = if touch {
                            (Icon::Ellipsis, 17.)
                        } else {
                            (Icon::GripVertical, 14.)
                        };
                        let icon = theme::icon(ui, glyph, size).tint(theme::palette().muted);
                        icon.paint_at(
                            ui,
                            Rect::from_center_size(gutter.rect.center(), vec2(size, size)),
                        );
                    }
                    if !finger {
                        block_drag::start(&gutter, block);
                    }
                }
                if let Some(color) = block.background
                    && !matches!(block.kind, BlockKind::Callout { .. })
                {
                    // Reserve no extra space: setting a color keeps the caret
                    // and every neighboring block at the same position.
                    let mut rect = result.rect;
                    rect.set_width(row_width);
                    rect.min.x += inset;
                    let bounds = rect.expand2(vec2(5., 2.));
                    ui.painter().set(
                        fill,
                        egui::Shape::rect_filled(bounds, 5., color.background()),
                    );
                    if !editable(block.kind)
                        || matches!(
                            block.kind,
                            BlockKind::Code { .. }
                                | BlockKind::Callout { .. }
                                | BlockKind::Bookmark
                                | BlockKind::Progress
                        )
                    {
                        let mut rail = bounds;
                        rail.set_width(3.);
                        ui.painter().rect_filled(rail, 2., color.foreground());
                    }
                }
                if let Some(landing) = &mut landing {
                    landing.row(block.id, result.rect);
                }
            });
            // A QR supplies its own opaque controls on hover. Keep the
            // artwork around a standalone code clear.
            if block.kind != BlockKind::Widget(Kind::Qr)
                && (i == 0 || block.kind != BlockKind::Paragraph || !block.text.is_empty())
            {
                let mut row = row_ui.response.rect;
                row.set_width(width);
                theme::shade_rect(ui, row);
            }
            row_rects.push((block.id, row_ui.response.rect));
            if focused_at_start && block_range.as_ref().is_some_and(|r| r.contains(&i)) {
                ui.painter().rect_filled(
                    row_ui.response.rect,
                    3.0,
                    theme::palette().accent.linear_multiply(0.22),
                );
            }
            last_bottom = row_ui.response.rect.bottom();
            if reveal_media == Some(block.id) {
                row_ui.response.scroll_to_me(Some(egui::Align::Center));
            }
            if !locked {
                file_target.row(ui, block, row_ui.response.rect, self.layout_depth == 0);
            }
            if let Some((galley, equations)) = new_layout {
                self.measurements.remove(&block.id);
                self.layouts.insert(
                    block.id,
                    CachedRow {
                        key,
                        text: block.text.clone(),
                        galley,
                        equations,
                        row_height: row_ui.response.rect.height(),
                        pending,
                    },
                );
            }
        }
        callouts.close(ui, 0, &mut last_bottom);
        if !finger {
            self.margin_selection(ui, &body, &row_rects);
        }
        if let Some((_, paths)) = file_drag {
            let (at, y) = file_target.placement.unwrap_or_else(|| {
                (
                    Placement::End(page.blocks.last().map(|b| b.id)),
                    last_bottom,
                )
            });
            if !matches!(at, Placement::Widget(..)) {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(2.0, theme::palette().accent),
                );
            }
            if !paths.is_empty() {
                action = Some(EditorAction::Attachment(Request::Drop(at, paths)));
            }
        }
        if let Some((i, op)) = block_action
            && (!locked
                || matches!(
                    op,
                    BlockAction::GoTo(_)
                        | BlockAction::Copy
                        | BlockAction::Toggle
                        | BlockAction::SelectPage
                        | BlockAction::OpenBookmark
                        | BlockAction::Focus
                ))
        {
            let id = page.blocks[i].id;
            match op {
                BlockAction::Convert(c) => {
                    self.set_point(id, 0, false);
                    action = self.command(page, c);
                }
                BlockAction::Toggle => self.toggle(page, i),
                BlockAction::AddTask => self.add_task(page, i),
                BlockAction::AddInside => self.add_child_block(page, i, BlockKind::Paragraph),
                BlockAction::Exit => self.exit_block(page, i),
                BlockAction::SelectPage => {
                    self.bookmark_draft = None;
                    self.select_page(page);
                    body.request_focus();
                }
                BlockAction::GoTo(target) => self.reveal_block(page, target),
                BlockAction::EditBookmark => {
                    self.set_point(id, 0, false);
                    self.set_point(id, page.blocks[i].text.len(), true);
                    self.request_focus = true;
                }
                BlockAction::FinishBookmark => {
                    self.restore_selection(None);
                    body.surrender_focus();
                }
                BlockAction::OpenBookmark => {
                    if let Some(url) = blocks::bookmark_url(&page.blocks[i].text.plain()) {
                        action = Some(EditorAction::OpenUrl(url.into()));
                    }
                }
                BlockAction::Focus | BlockAction::Copy => {
                    if matches!(op, BlockAction::Copy) {
                        ui.ctx().copy_text(page.blocks[i].text.plain());
                        self.clip = None;
                    }
                    if self.selection.is_none_or(|s| s.focus.block != id) {
                        self.set_point(id, page.blocks[i].text.len(), false);
                    }
                    self.request_focus = true;
                }
                BlockAction::Duplicate => action = Some(EditorAction::Duplicate(id)),
                BlockAction::MoveTo => action = Some(EditorAction::MoveTo(id)),
                BlockAction::Move(down) => self.shift_block(page, i, down),
                BlockAction::Indent(inward) => self.indent(page, i, inward),
                BlockAction::Remove => {
                    page.remove_block(i);
                    if let Some(b) = page
                        .blocks
                        .iter()
                        .skip(i)
                        .chain(page.blocks.iter().take(i).rev())
                        .find(|b| editable(b.kind))
                    {
                        self.focus_block(b.id);
                    }
                }
            }
        }
        // The scroll viewport includes both margins and all unused space below
        // the writing column. A hit region must not add to its scroll extent.
        let mut below = ui.clip_rect();
        below.min.y = below.min.y.max(ui.min_rect().bottom());
        if self.layout_depth != 0 {
            below = ui
                .allocate_exact_size(vec2(ui.available_width(), 19.0), Sense::hover())
                .0;
        }
        if let Some(landing) = landing {
            landing.finish(ui, page, below, last_bottom);
        }
        let clicked_below = if below.is_positive() && self.link_query.is_none() {
            let hit = ui
                .interact(
                    below,
                    editor_id.with("after-blocks"),
                    if finger {
                        Sense::click()
                    } else {
                        Sense::click_and_drag()
                    },
                )
                .on_hover_cursor(if locked {
                    egui::CursorIcon::Crosshair
                } else {
                    egui::CursorIcon::Text
                });
            if !finger
                && hit.drag_started_by(egui::PointerButton::Primary)
                && let Some(&(last, _)) = row_rects.last()
            {
                self.start_block_selection(&body, last);
            }
            hit.clicked()
        } else {
            false
        };
        if let Some((id, at, double, double_click, triple, link)) = pointed
            && let Some(i) = index(page, id)
        {
            let command = ui.input(|s| s.modifiers.command);
            let rich = &page.blocks[i].text;
            if (command || locked || finger)
                && let Some(link) = link
            {
                let destination = command.then_some(menu::PageOpen::NewTab);
                action = Some(match link {
                    Link::Page(id) => EditorAction::OpenPage(id, destination),
                    Link::Database(id) => EditorAction::OpenDatabase(id, destination),
                    Link::Block(id) => EditorAction::OpenBlock(id, destination),
                    Link::Url(url) => EditorAction::OpenUrl(url),
                });
            } else {
                let extend = ui.input(|s| s.modifiers.shift);
                self.set_point(id, at, extend);
                self.desired_x = None;
                if triple {
                    self.set_point(id, 0, false);
                    self.set_point(id, rich.len(), true);
                } else if double_click
                    && self.markdown_on_double_click
                    && !locked
                    && editable(page.blocks[i].kind)
                    && !plain_text(page.blocks[i].kind)
                {
                    self.source = Some(markdown::Source::new(&page.blocks[i]));
                    self.dragging = false;
                    self.selection = None;
                    ui.ctx().request_repaint();
                } else if double {
                    self.select_word(id, at, &rich.plain());
                }
                self.dragging = !finger && !double && !triple;
                self.slash = None;
                body.request_focus();
            }
        } else if self.dragging
            && ui.input(|s| s.pointer.primary_down() || s.pointer.primary_released())
        {
            self.extend_drag(ui, page, &rows, &row_rects);
        }
        if self.dragging && ui.input(|s| s.pointer.primary_released()) {
            body.request_focus();
        }
        if !ui.input(|s| s.pointer.primary_down()) {
            self.dragging = false;
        }
        if !locked && clicked_below {
            let empty = visible
                .last()
                .copied()
                .and_then(|i| page.blocks.get(i))
                .filter(|b| editable(b.kind) && b.kind != BlockKind::Bookmark && b.text.is_empty());
            let id = if let Some(block) = empty {
                block.id
            } else {
                let block = Block::of(BlockKind::Paragraph);
                let id = block.id;
                page.blocks.push(block);
                id
            };
            self.slash = None;
            self.desired_x = None;
            if let Some(target) = index(page, id) {
                edit::expand_ancestors(page, target);
            }
            self.set_point(id, 0, false);
            body.request_focus();
        }
        if middle.is_some() && ui.is_enabled() && self.link_query.is_none() {
            body.request_focus();
        }
        if self.link_query.is_none() && ui.is_enabled() && ui.memory(|m| m.has_focus(editor_id)) {
            if let Some(event_action) = self.input(ui, page, names, &rows, switching_focus, middle)
            {
                action = Some(event_action);
            }
        } else {
            // A focused editor consumes Escape in event order. The last
            // characters of a command can arrive in the same frame as Escape.
            if self.slash.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
                self.slash = None;
                self.slash_scroll = false;
            }
            self.preedit.clear();
        }
        if self.reveal {
            ui.ctx().request_repaint();
        }
        if finger
            && self.link_query.is_none()
            && self.preedit.is_empty()
            && ui.memory(|m| m.has_focus(editor_id) || m.had_focus_last_frame(editor_id))
        {
            self.touch_handles(ui, page, &rows, &body);
        }
        let focused = ui.memory(|m| m.has_focus(editor_id));
        let viewport = (touch && focused && !locked).then(|| ui.ctx().content_rect());
        if viewport != self.touch_viewport {
            // The on-screen keyboard can resize the viewport after the tap.
            self.reveal |= viewport.is_some() && self.selection.is_some_and(|s| !s.structural());
            self.touch_viewport = viewport;
        }
        let caret = self.paint_caret(ui, &rows, focused && !locked);
        self.paste_menu(ui, page, &rows, editor_id);
        self.mention_popup(ui, page, names, &rows, caret, editor_id);
        let toolbar_layer = egui::LayerId::new(egui::Order::Foreground, editor_id.with("format"));
        let over_toolbar = ui
            .input(|s| s.pointer.interact_pos())
            .is_some_and(|p| ui.ctx().layer_id_at(p) == Some(toolbar_layer));
        if focused && !self.dragging && self.last_reported != self.selection {
            if let Some(s) = self.selection
                && (s.anchor != s.focus || s.structural())
            {
                let text = edit::clipboard_text(&self.copy_blocks(page));
                ui.ctx()
                    .send_cmd(egui::OutputCommand::TextSelectionSettled(text));
            }
            self.last_reported = self.selection;
        }
        if (!locked || touch)
            && let Some(pos) = caret
            && (focused
                || self.slash.is_some()
                || over_toolbar
                || self
                    .touch_popup
                    .is_some_and(|id| egui::Popup::is_id_open(ui.ctx(), id))
                || self
                    .palette
                    .is_some_and(|id| egui::Popup::is_id_open(ui.ctx(), id)))
        {
            if self.slash.is_some() {
                if let Some(cmd) = self.slash_popup(ui, pos, editor_id) {
                    action = self.command(page, cmd);
                }
            } else if touch && !self.dragging {
                if self.link_query.is_none()
                    && self.mention.is_none()
                    && self.paste_offer.is_none()
                    && (!locked || self.selection.is_some_and(|s| s.focus != s.anchor))
                    && let Some(op) = self.touch_bar(ui, page, editor_id)
                {
                    action = Some(op);
                }
            } else if !self.dragging
                && self.link_query.is_none()
                && self.selection.is_some_and(|s| s.focus != s.anchor)
                && self.can_format(page)
            {
                // Keep the toolbar outside the selected text, including multi-line selections.
                let mut selection_rect = pos;
                if let Some(selection) = self.selection
                    && let Some(row) = rows.iter().find(|row| row.block == selection.anchor.block)
                {
                    let anchor = row
                        .galley
                        .pos_from_cursor(CCursor::new(selection.anchor.offset))
                        .translate(row.rect.min.to_vec2());
                    selection_rect = selection_rect.union(anchor);
                }
                self.formatting_bar(ui, page, selection_rect, editor_id);
            }
        }
        if self.layout_depth == 0 {
            self.native_field = input::take_field(ui);
        }
        self.link_dialog(ui, page, names);
        self.embed_dialog(ui, page, names);
        if let Some(EditorAction::Widget(source, crate::widgets::Event::InsertExcerpt(ref excerpt))) =
            action
            && !locked
            && let Some(i) = index(page, source)
        {
            let mut block = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
            block.depth = page.blocks[i].depth;
            let mut excerpt = excerpt.clone();
            excerpt.source = Some(source);
            block.widget = Some(Arc::new(Widget::PdfExcerpt(excerpt)));
            let at = edit::subtree_end(&page.blocks, i);
            self.reveal_media = Some(block.id);
            page.blocks.insert(at, block);
            action = None;
            ui.ctx().request_repaint();
        }
        if let Some(EditorAction::Widget(id, ref event)) = action
            && self.footnote_event(page, id, event)
        {
            action = None;
        }
        if self.cache_page == Some(page.id) {
            self.page_facts = Some(PageFacts { notes, outline });
        }
        if self.reveal {
            ui.ctx().request_repaint();
        }
        action
    }

    fn paint_caret(&mut self, ui: &Ui, rows: &[Row], focused: bool) -> Option<Rect> {
        let selection = self.selection?;
        if selection.structural() {
            return None;
        }
        let row = rows.iter().find(|r| r.block == selection.focus.block)?;
        let pos = if self.preedit.is_empty() {
            selection.focus.offset
        } else {
            let start = if selection.anchor.block == selection.focus.block {
                selection.anchor.offset.min(selection.focus.offset)
            } else {
                selection.focus.offset
            };
            start + self.preedit_cursor
        };
        let rect = row
            .galley
            .pos_from_cursor(CCursor::new(pos))
            .translate(row.rect.min.to_vec2());
        if self.reveal {
            let mut target = rect.expand(4.0);
            if self.touch_viewport.is_some() {
                target.max.y += touch::BAR_HEIGHT;
            }
            ui.scroll_to_rect(target, None);
            self.reveal = false;
        }
        if focused {
            ui.painter().vline(
                rect.center().x,
                rect.y_range(),
                ui.visuals().text_cursor.stroke,
            );
            let to_global = ui
                .ctx()
                .layer_transform_to_global(ui.layer_id())
                .unwrap_or_default();
            ui.output_mut(|out| {
                out.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect: to_global * row.rect,
                    cursor_rect: to_global * rect,
                    should_interrupt_composition: false,
                })
            });
        }
        Some(rect)
    }

    fn slash_popup(&mut self, ui: &Ui, caret: Rect, editor_id: egui::Id) -> Option<usize> {
        const MAX_HEIGHT: f32 = 376.0;
        const GAP: f32 = 5.0;

        let (query, highlight) = self.slash.as_ref()?;
        let caret = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default()
            * caret;
        let screen = ui.ctx().content_rect();
        let above = caret.top() - screen.top() - GAP;
        let below = screen.bottom() - caret.bottom() - GAP;
        let (pivot, anchor, room) = if below < MAX_HEIGHT && above > below {
            (
                egui::Align2::LEFT_BOTTOM,
                caret.left_top() - vec2(0.0, GAP),
                above,
            )
        } else {
            (
                egui::Align2::LEFT_TOP,
                caret.left_bottom() + vec2(0.0, GAP),
                below,
            )
        };
        let height = room.clamp(0.0, MAX_HEIGHT);
        let keyboard_input = std::mem::take(&mut self.slash_scroll);
        let mut chosen = None;
        let popup = egui::Area::new(editor_id.with("commands"))
            .order(egui::Order::Foreground)
            .default_height(height)
            .pivot(pivot)
            .fixed_pos(anchor)
            .movable(false)
            .show(ui.ctx(), |ui| {
                menu::style(ui.style_mut());
                // Area reuses the last filtered size, even after closing the menu.
                // Give the scroll area its full budget again on every pass.
                ui.set_max_height(height);
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        let row = menu::row_size(ui);
                        ui.set_width(row.x);
                        if !query.is_empty() {
                            ui.add(
                                egui::Label::new(egui::RichText::new(format!("/{query}")).weak())
                                    .truncate(),
                            );
                            ui.separator();
                        }
                        let matches = commands_at(query, self.layout_depth);
                        if matches.is_empty() {
                            ui.weak("No matching blocks");
                            return;
                        }
                        let spacing = ui.spacing().item_spacing.y;
                        let stride = row.y + spacing;
                        let visible = ((ui.available_height() + spacing) / stride)
                            .floor()
                            .max(1.0);
                        egui::ScrollArea::vertical()
                            .max_height(visible * stride - spacing)
                            .min_scrolled_height(row.y)
                            .auto_shrink([false, true])
                            .animated(false)
                            .show(ui, |ui| {
                                for (row, cmd) in matches.into_iter().enumerate() {
                                    let (name, _, icon) = COMMANDS[cmd];
                                    let active = row == *highlight;
                                    let response = menu::command(ui, icon, name, active);
                                    if active && keyboard_input {
                                        response.scroll_to_me(None);
                                    }
                                    if response.clicked() {
                                        chosen = Some(cmd);
                                    }
                                }
                            });
                    })
                    .response
                    .rect
            });
        // Area positions and constrains the menu using its previous height.
        // If that shifted it away from the caret, re-anchor before painting.
        if chosen.is_none()
            && screen.contains(anchor)
            && room >= popup.inner.height()
            && (pivot.pos_in_rect(&popup.inner).y - anchor.y).abs() > 1.0
        {
            ui.ctx().request_discard("Re-anchor resized block menu");
        }
        chosen
    }

    fn formatting_bar(&mut self, ui: &Ui, page: &mut Page, caret: Rect, editor_id: egui::Id) {
        let location = if caret.top() - ui.ctx().content_rect().top() > 47.0 {
            caret.left_top() - vec2(0.0, 45.0)
        } else {
            caret.left_bottom() + vec2(0.0, 5.0)
        };
        egui::Area::new(editor_id.with("format"))
            .order(egui::Order::Foreground)
            .fixed_pos(location)
            .movable(false)
            .show(ui.ctx(), |ui| {
                menu::style(ui.style_mut());
                ui.spacing_mut().button_padding = vec2(4.0, 3.0);
                ui.spacing_mut().interact_size.y = 27.0;
                ui.spacing_mut().item_spacing.x = 2.0;
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let marks = self.selected_marks(page);
                        let button = |ui: &mut Ui, icon: Icon, name: &str, active: bool| {
                            ui.add(
                                egui::Button::new(theme::icon(ui, icon, 15.0))
                                    .selected(active)
                                    .min_size(vec2(28.0, 27.0))
                                    .frame_when_inactive(false),
                            )
                            .accessible_name(name)
                            .on_hover_text(name)
                        };
                        use crate::shortcuts::{self, Action};
                        for (icon, name, mark, action) in [
                            (Icon::Bold, "Bold", Mark::Bold, Action::Bold),
                            (Icon::Italic, "Italic", Mark::Italic, Action::Italic),
                            (
                                Icon::Glyph("underline"),
                                "Underline",
                                Mark::Underline,
                                Action::Underline,
                            ),
                            (
                                Icon::Strikethrough,
                                "Strikethrough",
                                Mark::Strike,
                                Action::Strike,
                            ),
                            (Icon::Code, "Inline code", Mark::Code, Action::Code),
                        ] {
                            let label = shortcuts::hint(ui.ctx(), action, name);
                            if button(ui, icon, &label, mark.enabled(&marks)).clicked() {
                                self.format(page, mark);
                                ui.memory_mut(|m| m.request_focus(editor_id));
                            }
                        }
                        ui.separator();
                        let color = button(
                            ui,
                            Icon::Glyph("palette"),
                            "Text color and highlight",
                            marks.color.is_some() || marks.highlight.is_some(),
                        );
                        self.color_menu(page, &color, editor_id);
                        let link = shortcuts::hint(ui.ctx(), Action::Link, "Insert link");
                        if button(ui, Icon::Link, &link, marks.link.is_some()).clicked() {
                            self.link_query = Some(String::new());
                        }
                        if let Some(span) = inline_math::selection(page, self.selection)
                            && button(ui, Icon::Glyph("sigma"), "Inline equation", span.wrapped)
                                .clicked()
                        {
                            span.toggle(self, page);
                            ui.memory_mut(|m| m.request_focus(editor_id));
                        }
                        if button(ui, Icon::Glyph("book-open-text"), "Add footnote", false)
                            .clicked()
                            && self.add_footnote(page, None)
                        {
                            ui.memory_mut(|m| m.request_focus(editor_id));
                        }
                    });
                });
            });
    }

    fn link_dialog(&mut self, ui: &Ui, page: &mut Page, names: &[PageLink]) {
        use crate::dialog;

        let Some(query) = self.link_query.as_mut() else {
            return;
        };
        let mut open = true;
        let mut pick = None;
        let mut blocks = self.link_blocks;
        dialog::show(
            ui.ctx(),
            ui.make_persistent_id(("insert-link-dialog", page.id)),
            &mut open,
            "Insert link",
            Icon::Link,
            420.0,
            |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut blocks, false, "Pages & URLs");
                    ui.selectable_value(&mut blocks, true, "Blocks");
                });
                let input = ui
                    .add(
                        theme::search_field(
                            query,
                            if blocks {
                                "Find text in a block"
                            } else {
                                "Search pages or paste a URL"
                            },
                        )
                        .desired_width(f32::INFINITY),
                    )
                    .accessible_name("Page name or URL");
                if ui.ctx().top_layer_id() == Some(ui.layer_id()) && !input.has_focus() {
                    input.request_focus();
                }
                picker::remember_local_undo(ui, &input);
                let enter = ui.ctx().top_layer_id() == Some(ui.layer_id())
                    && ui.input(|i| i.key_pressed(Key::Enter));
                if blocks {
                    pick = picker::block_link(ui, names, query, enter);
                } else if query.starts_with("https://") || query.starts_with("http://") {
                    if dialog::primary(ui, "Use URL").clicked() || enter {
                        pick = Some((query.clone(), Some(Link::Url(query.clone()))));
                    }
                } else {
                    let needle = query.to_lowercase();
                    let mut matches: Vec<_> = names
                        .iter()
                        .filter(|page| {
                            !page.database && page.title.to_lowercase().contains(&needle)
                        })
                        .collect();
                    matches.sort_by_cached_key(|page| page.title.to_lowercase());
                    if matches.is_empty() {
                        ui.label(
                            egui::RichText::new("No matching pages.").color(theme::palette().muted),
                        );
                    }
                    for (index, page) in matches.into_iter().take(12).enumerate() {
                        let PageLink {
                            id, title, icon, ..
                        } = page;
                        let first = index == 0 && !needle.is_empty();
                        if ui
                            .push_id(*id, |ui| {
                                let icon = crate::page_icons::image(
                                    ui,
                                    icon.as_deref(),
                                    page.fallback_icon(),
                                    16.0,
                                    if first {
                                        theme::palette().accent
                                    } else {
                                        theme::palette().muted
                                    },
                                );
                                dialog::image_row(ui, icon, title, first)
                            })
                            .inner
                            .clicked()
                            || (first && enter)
                        {
                            pick = Some((title.clone(), Some(Link::Page(*id))));
                        }
                    }
                }
                ui.separator();
                if dialog::danger(ui, "Remove link").clicked() {
                    pick = Some((String::new(), None));
                }
            },
        );
        self.link_blocks = blocks;
        if let Some((label, link)) = pick {
            if self.selection.is_some_and(|s| s.anchor == s.focus) && link.is_some() {
                let mut marks = self.selected_marks(page);
                marks.link = link;
                self.typing = Some(marks);
                self.insert_text(page, &label);
                self.typing = Some(Marks::default());
            } else {
                self.apply_marks(page, |style| style.link = link.clone());
            }
            open = false;
        }
        if !open {
            self.link_blocks = false;
            self.link_query = None;
            self.request_focus = true;
        }
    }
}

const MAX_LAYOUT_DEPTH: usize = 3;

fn available_at(kind: Option<BlockKind>, depth: usize) -> bool {
    depth < MAX_LAYOUT_DEPTH || !matches!(kind, Some(BlockKind::Widget(Kind::Tabs | Kind::Columns)))
}

fn commands_at(text: &str, depth: usize) -> Vec<usize> {
    use crate::fuzzy::{Rank, rank};

    let query = text.trim().to_lowercase();
    let available = COMMANDS
        .iter()
        .enumerate()
        .filter(|(_, cmd)| available_at(cmd.1, depth));
    if query.is_empty() {
        return available.map(|(i, _)| i).collect();
    }
    let compact: String = query.split_whitespace().collect();
    let len = compact.chars().count();
    let score = |name: &str| rank(name, &query, &compact, len, false);
    let preferred = match query.as_str() {
        "table" | "grid" => Some(Kind::Table),
        "tab" | "tabs" => Some(Kind::Tabs),
        "comparison" => Some(Kind::RecordComparison),
        _ => None,
    };
    let mut matches: Vec<_> = available
        .filter_map(|(i, &(name, kind, _))| {
            let aliases = match kind {
                Some(BlockKind::Widget(widget)) => widget.aliases(),
                Some(BlockKind::TableOfContents) => "toc",
                Some(BlockKind::PageEmbed { .. }) if name == EMBED_BLOCKS => {
                    "excerpt partial transclusion"
                }
                Some(BlockKind::PageEmbed { .. }) => "mindmap mind map preview",
                None if name == "Image" => "photo picture",
                _ => "",
            };
            // Keep exact and prefix matches on the label above aliases.
            // For example, /code should still insert Code block before Diff.
            let alias_scores = aliases
                .split_whitespace()
                .filter_map(score)
                .map(|r| r.max(Rank::Words));
            let best = score(&name.to_lowercase())
                .into_iter()
                .chain(alias_scores)
                .min()?;
            let shortcut = preferred.is_some_and(|w| kind == Some(BlockKind::Widget(w)));
            Some((!shortcut, best, i))
        })
        .collect();
    matches.sort_unstable();
    matches.into_iter().map(|(_, _, i)| i).collect()
}

fn heading_size(level: HeadingLevel) -> f32 {
    match level {
        HeadingLevel::One => 28.0,
        HeadingLevel::Two => 23.0,
        HeadingLevel::Three => 19.0,
    }
}

// Keep the initial draft and the asynchronously highlighted text on exactly
// the same baselines. Color updates must never move the caret.
fn code_spacing(job: &mut LayoutJob, appearance: theme::Appearance) {
    for section in &mut job.sections {
        let format = &mut section.format;
        format.line_height = Some(appearance.line_height(format.font_id.size, false));
    }
}

fn layout(
    ui: &Ui,
    kind: BlockKind,
    rich: &RichText,
    width: f32,
    inspector: bool,
    caret: Option<usize>,
) -> (Arc<Galley>, Arc<[egui::Shape]>) {
    let appearance = theme::appearance(ui);
    let level = kind.heading_level();
    let size = appearance.scaled(match (kind, level) {
        (BlockKind::Bookmark, _) => 14.0,
        (_, Some(level)) => heading_size(level),
        _ if inspector => 15.5,
        _ => 16.0,
    });
    let heading = level.is_some();
    let body_family = appearance.body_family();
    // Reserve control height only on the first line. Wrapped lines keep
    // the configured spacing, even in small type.
    let first_row_min_height = match kind {
        _ if theme::touch(ui.ctx()) => 32.,
        BlockKind::Callout { .. } => 26.,
        BlockKind::Checklist { .. }
        | BlockKind::Toggle { .. }
        | BlockKind::ToggleHeading { .. }
        | BlockKind::Heading1
        | BlockKind::Heading2
        | BlockKind::Heading3 => 23.,
        _ => 0.,
    };
    let mut job = LayoutJob {
        first_row_min_height,
        ..Default::default()
    };
    job.wrap.max_width = width;
    let mut append = |text: &str, m: &Marks| {
        let (family, italics) = if m.code {
            (FontFamily::Monospace, m.italic)
        } else if m.bold || heading {
            let name = if m.italic { "Bold Italic" } else { "Bold" };
            (FontFamily::Name(name.into()), false)
        } else if m.italic && body_family == FontFamily::Proportional {
            (FontFamily::Name("Italic".into()), false)
        } else {
            (body_family.clone(), m.italic)
        };
        let done = matches!(kind, BlockKind::Checklist { checked: true });
        let color = if let Some(color) = m.color {
            color.foreground()
        } else if m.link.is_some() || m.footnote.is_some() {
            ui.visuals().hyperlink_color
        } else if done {
            ui.visuals().weak_text_color()
        } else {
            ui.visuals().text_color()
        };
        job.append(
            text,
            0.0,
            TextFormat {
                font_id: FontId::new(size, family),
                italics,
                color,
                line_height: Some(appearance.line_height(size, heading)),
                valign: egui::Align::Center,
                background: if let Some(highlight) = m.highlight {
                    highlight.background()
                } else if m.code {
                    ui.visuals().code_bg_color
                } else {
                    Color32::TRANSPARENT
                },
                strikethrough: if done || m.strike {
                    Stroke::new(1.0, color)
                } else {
                    Stroke::NONE
                },
                underline: if m.underline || m.link.is_some() {
                    Stroke::new(1.0, color)
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
    };
    if rich.is_empty() {
        append("", &Marks::default());
    } else {
        for run in &rich.runs {
            append(&run.text, &run.marks);
        }
    }
    inline_math::layout(ui, job, rich, caret)
}

#[test]
fn changing_body_type_reflows_cached_paragraphs_and_code_without_editing_them() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Draft");
    let mut text = RichText::from_plain("Read ");
    text.append(RichText::with_marks(
        "this",
        Marks {
            bold: true,
            ..Default::default()
        },
    ));
    text.append(RichText::with_marks(
        " snippet",
        Marks {
            code: true,
            ..Default::default()
        },
    ));
    page.blocks[0].text = text;
    let mut code = Block::of(BlockKind::Code {
        language: Language::Plain,
    });
    code.text = RichText::from_plain("fn main() {}");
    let (paragraph, snippet) = (page.blocks[0].id, code.id);
    page.blocks.push(code);
    let source = page.clone();
    let frame = |editor: &mut Editor, page: &mut Page| {
        ctx.run_ui(Default::default(), |ui| {
            editor.show(ui, page, &[], false, |_, _| {});
        })
        .drop_without_applying_deltas();
    };
    frame(&mut editor, &mut page);
    let original = editor.layouts[&paragraph].galley.clone();
    assert_eq!(
        original.job.sections[0].format.font_id,
        FontId::proportional(16.0)
    );
    let custom: theme::Appearance =
        serde_json::from_str(r#"{"typeface":"Ubuntu","size":20,"leading":"Relaxed"}"#).unwrap();
    custom.apply(&ctx);
    frame(&mut editor, &mut page);
    let updated = &editor.layouts[&paragraph].galley;
    assert!(updated.size().y > original.size().y);
    let sections = &updated.job.sections;
    assert_eq!(
        sections[0].format.font_id,
        FontId::new(20.0, FontFamily::Name("Ubuntu".into()))
    );
    assert_eq!(sections[1].format.font_id, theme::bold(20.0));
    assert_eq!(sections[2].format.font_id, FontId::monospace(20.0));
    let format = &editor.layouts[&snippet].galley.job.sections[0].format;
    let size = custom.scaled(14.5);
    assert_eq!(format.font_id, FontId::monospace(size));
    assert_eq!(format.line_height, Some(custom.line_height(size, false)));
    assert_eq!(page, source);
}
