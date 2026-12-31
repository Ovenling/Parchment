//! The paste menu is a suggestion attached to text already in the document.
//! URL edits, on the other hand, stay private to the pane until accepted.
use super::*;
use crate::bookmarks::{self, Action, Mode, bookmark_url};

pub(super) struct Draft {
    pub id: Id,
    original: String,
    pub url: String,
    initial_cursor: Option<CCursorRange>,
    invalid: bool,
}

impl Draft {
    pub fn new(block: &Block, selection: Selection) -> Self {
        let url = block.text.plain();
        Self {
            id: block.id,
            original: url.clone(),
            url,
            initial_cursor: Some(CCursorRange::two(
                CCursor::new(selection.anchor.offset),
                CCursor::new(selection.focus.offset),
            )),
            invalid: false,
        }
    }

    pub fn current(&self, page: &Page) -> bool {
        index(page, self.id).is_some_and(|i| {
            let block = &page.blocks[i];
            block.kind == BlockKind::Bookmark && block.text.plain() == self.original
        })
    }

    fn field(
        &mut self,
        ui: &mut Ui,
        block: &mut Block,
        mut action: Option<Action>,
    ) -> Option<BlockAction> {
        let id = ui.make_persistent_id("bookmark-url");
        let first = self.initial_cursor.is_some();
        if let Some(cursor) = self.initial_cursor.take() {
            let mut state = egui::text_edit::TextEditState::default();
            state.cursor.set_char_range(Some(cursor));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
        let select_page = input::select_page_from_field(ui, id);
        if !select_page && ui.memory(|m| m.has_focus(id)) && action.is_none() {
            action = ui.input_mut(|input| {
                if input.consume_key(Modifiers::NONE, Key::Escape) {
                    Some(Action::Cancel)
                } else if input.consume_key(Modifiers::NONE, Key::Enter) {
                    Some(Action::Done)
                } else {
                    None
                }
            });
        }

        let field = ui
            .add(
                theme::search_field(&mut self.url, "Paste a URL")
                    .id(id)
                    .margin(egui::Margin::symmetric(9, 7)),
            )
            .accessible_name("Bookmark URL");
        if select_page {
            // Leaving the draft is not an acceptance of a new URL. Keep the
            // previous bookmark (and its preview) in the page selection.
            field.surrender_focus();
            return Some(BlockAction::SelectPage);
        }
        if first {
            field.scroll_to_me(None);
        }
        if field.changed() {
            self.invalid = false;
        }
        if field.has_focus() {
            picker::remember_local_undo(ui, &field);
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        escape: true,
                        ..Default::default()
                    },
                )
            });
        }
        if matches!(action, Some(Action::Done)) {
            if bookmark_url(&self.url).is_some() {
                let url = self.url.trim();
                if url != self.original || block.bookmark.is_none() {
                    block.text = RichText::from_plain(url);
                    bookmarks::accept(ui, block);
                }
            } else {
                self.invalid = true;
                action = None;
                field.request_focus();
            }
        }
        if self.invalid {
            ui.colored_label(theme::palette().danger, "Enter a valid HTTP or HTTPS URL.");
        }
        if matches!(action, Some(Action::Done | Action::Cancel)) {
            field.surrender_focus();
        }
        action.map(block_action)
    }
}

fn block_action(action: Action) -> BlockAction {
    match action {
        Action::Open => BlockAction::OpenBookmark,
        Action::Edit => BlockAction::EditBookmark,
        Action::Done | Action::Cancel => BlockAction::FinishBookmark,
    }
}

#[test]
fn second_select_all_leaves_url_draft_and_copies_only_the_saved_bookmark() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Links");
    let mut editor = Editor::default();
    let mut bookmark = Block::of(BlockKind::Bookmark);
    let url = "https://example.org/old";
    bookmark.text = RichText::from_plain(url);
    bookmark.bookmark = Some(Arc::new(crate::model::BookmarkMetadata {
        url: url.into(),
        title: Some("Saved title".into()),
        ..Default::default()
    }));
    editor.focus_block(bookmark.id);
    page.blocks.push(bookmark);
    let saved = page.blocks.clone();
    let frame = |editor: &mut Editor, page: &mut Page, events| {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(360.0);
                editor.show(ui, page, &[], true, |_, _| {});
            },
        )
        .drop_without_applying_deltas();
    };
    let select = |pressed| Event::Key {
        key: Key::A,
        physical_key: None,
        modifiers: Modifiers::COMMAND,
        pressed,
        repeat: false,
    };
    frame(&mut editor, &mut page, vec![]);
    frame(
        &mut editor,
        &mut page,
        vec![select(true), select(false), Event::Text("draft".into())],
    );
    assert_eq!(editor.bookmark_draft.as_ref().unwrap().url, "draft");
    frame(
        &mut editor,
        &mut page,
        vec![select(true), select(true), select(false)],
    );
    assert!(editor.bookmark_draft.is_some());
    frame(&mut editor, &mut page, vec![select(true), select(false)]);
    assert!(editor.bookmark_draft.is_none());
    assert_eq!(editor.selection().unwrap().scope, SelectionScope::Page);
    frame(&mut editor, &mut page, vec![Event::Copy]);
    assert_eq!(editor.clip.as_ref().unwrap().1, saved);
    assert_eq!(page.blocks, saved);
}

pub(super) fn card(
    ui: &mut Ui,
    block: &mut Block,
    draft: Option<&mut Draft>,
    locked: bool,
) -> Option<BlockAction> {
    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        if locked {
            bookmarks::card(ui, block, Mode::Locked).map(block_action)
        } else if let Some(draft) = draft {
            let action = bookmarks::card(ui, block, Mode::Editing);
            draft.field(ui, block, action)
        } else {
            bookmarks::card(ui, block, Mode::Preview).map(block_action)
        }
    })
    .inner
}

pub(super) struct Offer {
    id: Id,
    text: String,
    selected: usize,
}

impl Offer {
    pub fn candidate(page: &Page, selection: Selection, text: &str) -> Option<Self> {
        if selection.focus != selection.anchor || text.contains(['\r', '\n']) {
            return None;
        }
        let i = index(page, selection.focus.block)?;
        let block = &page.blocks[i];
        if !editable(block.kind) || plain_text(block.kind) || !block.text.is_empty() {
            return None;
        }
        bookmark_url(text)?;
        Some(Self {
            id: block.id,
            text: text.into(),
            selected: 0,
        })
    }

    fn target(&self, page: &Page) -> Option<usize> {
        let i = index(page, self.id)?;
        let block = &page.blocks[i];
        (editable(block.kind) && !plain_text(block.kind) && block.text.plain() == self.text)
            .then_some(i)
    }
}

impl Editor {
    pub(super) fn paste_with_offer(&mut self, page: &mut Page, text: &str) {
        let offer = self.selection.and_then(|s| Offer::candidate(page, s, text));
        self.paste(page, text);
        self.paste_offer = offer.filter(|offer| offer.target(page).is_some());
        self.desired_x = None;
    }

    fn choose_paste(&mut self, ui: &Ui, page: &mut Page, selected: usize) {
        let Some(offer) = self.paste_offer.take() else {
            return;
        };
        if selected > 0
            && let Some(i) = offer.target(page)
        {
            let block = &mut page.blocks[i];
            block.kind = BlockKind::Bookmark;
            block.progress = None;
            block.callout_icon = None;
            block.reminder = None;
            block.text = RichText::from_plain(offer.text.trim());
            bookmarks::accept(ui, block);
            self.exit_block(page, i);
        } else {
            self.request_focus = true;
        }
    }

    pub(super) fn offer_key(&mut self, ui: &Ui, page: &mut Page, key: Key) -> bool {
        let Some(offer) = &mut self.paste_offer else {
            return false;
        };
        let selected = offer.selected;
        match key {
            Key::ArrowUp | Key::ArrowDown | Key::Tab => {
                offer.selected = 1 - selected;
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            Key::Enter => self.choose_paste(ui, page, selected),
            Key::Escape => self.choose_paste(ui, page, 0),
            _ => {
                self.paste_offer = None;
                return false;
            }
        }
        true
    }

    pub(super) fn paste_menu(
        &mut self,
        ui: &Ui,
        page: &mut Page,
        rows: &[Row],
        editor_id: egui::Id,
    ) {
        let Some(offer) = self.paste_offer.as_ref() else {
            return;
        };
        let id = editor_id.with("paste-url");
        let Some(row) = rows.iter().find(|r| r.block == offer.id) else {
            self.paste_offer = None;
            return;
        };
        let over_menu = ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|pointer| {
                ui.ctx()
                    .layer_id_at(pointer)
                    .is_some_and(|layer| layer.id == id)
            });
        if offer.target(page).is_none()
            || !ui.is_rect_visible(row.rect)
            || (!ui.memory(|m| m.has_focus(editor_id)) && !over_menu)
            || (ui.input(|i| i.pointer.primary_pressed()) && !over_menu)
        {
            self.paste_offer = None;
            return;
        }
        let mut open = true;
        let mut pick = None;
        let anchor = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default()
            * row.rect;
        egui::Popup::new(id, ui.ctx().clone(), anchor, ui.layer_id())
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .style(menu::style)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .gap(4.0)
            .show(|ui| {
                ui.set_width(228.0);
                let choices = [
                    (Icon::Type, "Keep text"),
                    (Icon::Bookmark, "Create bookmark"),
                ];
                for (index, (icon, name)) in choices.into_iter().enumerate() {
                    if menu::command(ui, icon, name, offer.selected == index).clicked() {
                        pick = Some(index);
                    }
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("Creating a bookmark loads a preview.")
                        .size(12.5)
                        .color(theme::palette().muted),
                );
            });
        if let Some(create) = pick {
            self.choose_paste(ui, page, create);
        } else if !open {
            self.paste_offer = None;
        }
    }
}
