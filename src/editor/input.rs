use unicode_segmentation::UnicodeSegmentation;

use super::*;
use crate::shortcuts::{Action, Bindings};

/// A block field owns its first Ctrl+A through TextEdit. Only a
/// second distinct press should leave the field and select the page body.
pub(super) fn select_page_from_field(ui: &Ui, id: egui::Id) -> bool {
    if !ui.memory(|m| m.has_focus(id)) {
        return false;
    }
    // Expire the first press when a draft closes or the user switches panes.
    type Armed = egui::cache::FramePublisher<egui::Id, ()>;
    let mut armed = ui.memory_mut(|m| m.caches.cache::<Armed>().get(&id).is_some());
    let mut page = false;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            match event {
                Event::Key {
                    key: Key::A,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } if modifiers.command => {
                    if armed {
                        page |= !*repeat;
                        return false;
                    }
                    armed = true;
                }
                // Native backends report pressing Control itself as a key
                // when it's released and pressed again between shortcuts.
                Event::Key {
                    key: Key::ControlLeft | Key::ControlRight | Key::SuperLeft | Key::SuperRight,
                    ..
                } => {}
                Event::Key { pressed: true, .. }
                | Event::PointerButton { pressed: true, .. }
                | Event::Text(_)
                | Event::Ime(egui::ImeEvent::Commit(_))
                | Event::Paste(_)
                | Event::Cut => armed = false,
                _ => {}
            }
            true
        });
    });
    if armed && !page {
        ui.memory_mut(|m| m.caches.cache::<Armed>().set(id, ()));
    }
    page
}

// Record the field that actually has keyboard focus while an editor body is
// rendering. A root document drains the slot after its nested panels. This
// also covers fields in popups, which don't share their owner's layer or rect.
pub(super) fn begin_fields(ui: &Ui) {
    ui.data_mut(|d| d.insert_temp(egui::Id::unique("focused-block-field"), None::<egui::Id>));
}

pub(crate) fn block_field(response: &egui::Response) {
    if response.has_focus() {
        response.ctx.data_mut(|d| {
            let slot = egui::Id::unique("focused-block-field");
            // The same controls also render in standalone database views.
            if d.get_temp::<Option<egui::Id>>(slot).is_some() {
                d.insert_temp(response.id.with("local-undo"), true);
                d.insert_temp(slot, Some(response.id));
            }
        });
    }
}

pub(super) fn take_field(ui: &Ui) -> Option<egui::Id> {
    ui.data_mut(|d| {
        d.remove_temp::<Option<egui::Id>>(egui::Id::unique("focused-block-field"))
            .flatten()
    })
}

fn adjacent_editable(page: &Page, at: usize, forward: bool) -> Option<usize> {
    let mut indices = edit::visible(&page.blocks).filter(|&i| editable(page.blocks[i].kind));
    if forward {
        indices.find(|&i| i > at)
    } else {
        indices.take_while(|&i| i < at).last()
    }
}

impl Editor {
    pub(super) fn copy_selection(&mut self, ui: &Ui, page: &mut Page, cut: bool) {
        let parts = self.copy_blocks(page);
        if !parts.is_empty() {
            let text = edit::clipboard_text(&parts);
            ui.ctx().copy_text(text.clone());
            self.clip = Some((text, parts));
            if cut && !page.locked {
                self.erase_range(page);
            }
        }
    }

    // A palette opened from a nested tab must keep its original editor.
    pub(crate) fn focused_body(&mut self, focus: egui::Id) -> Option<&mut Self> {
        if self.body_id == Some(focus) {
            return (self.slash.is_none() && self.preedit.is_empty() && self.selection.is_some())
                .then_some(self);
        }
        self.panels
            .values_mut()
            .find_map(|panel| panel.focused_body(focus))
    }

    pub(crate) fn apply_command(
        &mut self,
        page: &mut Page,
        command: Action,
    ) -> Option<EditorAction> {
        if page.locked {
            return None;
        }
        let block = self.selection?.focus.block;
        let page = page.containing(block)?;
        if page.locked {
            return None;
        }
        match command {
            Action::Duplicate => return Some(EditorAction::Duplicate(block)),
            Action::MoveBlock => return Some(EditorAction::MoveTo(block)),
            Action::Bold => self.format(page, Mark::Bold),
            Action::Italic => self.format(page, Mark::Italic),
            Action::Underline => self.format(page, Mark::Underline),
            Action::Strike => self.format(page, Mark::Strike),
            Action::Code => self.format(page, Mark::Code),
            Action::Link if self.can_format(page) => self.link_query = Some(String::new()),
            _ => {}
        }
        None
    }

    pub(super) fn select_word(&mut self, block: Id, at: usize, text: &str) {
        let mut begin = 0;
        for segment in text.split_word_bounds() {
            let end = begin + segment.chars().count();
            if at < end || end == text.chars().count() {
                self.set_point(block, begin, false);
                self.set_point(block, end, true);
                return;
            }
            begin = end;
        }
    }

    pub(super) fn input(
        &mut self,
        ui: &Ui,
        page: &mut Page,
        names: &[PageLink],
        rows: &[Row],
        entering: bool,
        middle: Option<(Id, usize)>,
    ) -> Option<EditorAction> {
        // A pointer press or deferred focus can move between panes during one
        // pass. A text event belongs to exactly one editor, even for two views
        // of the same page. Leave unrelated shortcuts and pointer events alone.
        let bindings = Bindings::from_context(ui.ctx());
        let events = ui.input_mut(|input| {
            let mut events = Vec::new();
            input.events.retain(|event| {
                let handled = match event {
                    Event::Text(_)
                    | Event::Ime(_)
                    | Event::Copy
                    | Event::Cut
                    | Event::Paste(_)
                    | Event::PasteImage(_) => true,
                    Event::MiddleClickPaste { .. } => middle.is_some(),
                    Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } => {
                        bindings
                            .action(*key, *modifiers)
                            .is_some_and(Action::editor)
                            || matches!(
                                key,
                                Key::Enter
                                    | Key::ArrowUp
                                    | Key::ArrowDown
                                    | Key::ArrowLeft
                                    | Key::ArrowRight
                                    | Key::Backspace
                                    | Key::Delete
                                    | Key::Home
                                    | Key::End
                                    | Key::Tab
                                    | Key::Escape
                                    | Key::A
                            )
                    }
                    _ => false,
                };
                if handled {
                    events.push(event.clone());
                }
                !handled
            });
            events
        });
        let mut action = None;
        for event in events {
            if page.locked && !matches!(event, Event::Copy | Event::Key { .. }) {
                continue;
            }
            if let Some((_, pending)) = &mut self.focus_widget {
                pending.push(event);
                ui.ctx().request_repaint();
                continue;
            }
            let event = match event {
                Event::Ime(egui::ImeEvent::Commit(text)) => {
                    self.preedit.clear();
                    Event::Text(text)
                }
                other => other,
            };
            if self.selection.is_none() {
                let i = edit::visible(&page.blocks).find(|&i| editable(page.blocks[i].kind))?;
                let block = &page.blocks[i];
                self.set_point(block.id, 0, false);
            }
            if self.slash.is_some() {
                if let Some(action) = self.slash_input(page, &event) {
                    return Some(action);
                }
                continue;
            }
            if self.mention.is_some() && self.mention_input(ui, page, names, &event) {
                continue;
            }
            match event {
                Event::Ime(egui::ImeEvent::Preedit {
                    text,
                    active_range_chars,
                }) => {
                    self.preedit_cursor =
                        active_range_chars.map_or_else(|| text.chars().count(), |r| r.end);
                    self.preedit = text;
                    ui.ctx().request_repaint();
                }
                Event::Ime(egui::ImeEvent::DeleteSurrounding {
                    before_chars,
                    after_chars,
                }) => {
                    if let Some(s) = self.selection
                        && let Some(i) = index(page, s.focus.block)
                    {
                        let len = page.blocks[i].text.len();
                        self.set_point(
                            s.focus.block,
                            s.focus.offset.saturating_sub(before_chars),
                            false,
                        );
                        self.set_point(
                            s.focus.block,
                            s.focus.offset.saturating_add(after_chars).min(len),
                            true,
                        );
                        self.erase_range(page);
                    }
                }
                Event::Text(text) if self.preedit.is_empty() && !text.is_empty() => {
                    if text == "/"
                        && let Some(s) = self.selection
                        && let Some(i) = index(page, s.focus.block)
                        && page.blocks[i].text.is_empty()
                        && !plain_text(page.blocks[i].kind)
                    {
                        self.slash = Some((String::new(), 0));
                        self.slash_scroll = true;
                    } else if text != "\n" && text != "\r" {
                        if self.typed_text(page, &text) {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::unique("markdown-converted"), true)
                            });
                        }
                        self.update_mention(ui, page, names, &text);
                    }
                    self.desired_x = None;
                }
                Event::Cut | Event::Copy => {
                    self.copy_selection(ui, page, matches!(event, Event::Cut));
                }
                Event::Paste(text) => {
                    if !html::paste(ui, self, page, &text) {
                        self.paste_with_offer(page, &text);
                    }
                }
                Event::PasteImage(image) => {
                    let p = self.selection?.focus;
                    self.paste_offer = None;
                    action = Some(EditorAction::Attachment(Request::Paste(
                        Placement::Cursor(p.block, p.offset),
                        image,
                    )));
                }
                Event::MiddleClickPaste { text, .. } => {
                    if let Some((id, at)) = middle {
                        self.set_point(id, at, false);
                        self.paste_with_offer(page, &text);
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } if self.preedit.is_empty() => {
                    if repeat && key == Key::A && modifiers.command {
                        continue;
                    }
                    if let Some(command) = bindings.action(key, modifiers).filter(|a| a.editor()) {
                        if !repeat && let Some(op) = self.apply_command(page, command) {
                            return Some(op);
                        }
                        if self.link_query.is_some() {
                            break;
                        }
                        continue;
                    }
                    if !page.locked && self.offer_key(ui, page, key) {
                        continue;
                    }
                    if entering && key == Key::Enter {
                        continue;
                    }
                    // egui's focus lock takes effect one frame after focus is
                    // requested. A first arrow press already handled here must
                    // not also move keyboard focus to a link or card control.
                    if matches!(
                        key,
                        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
                    ) {
                        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    }
                    self.key(page, rows, key, modifiers);
                    if key == Key::Backspace && self.mention.is_some() {
                        self.update_mention(ui, page, names, "");
                    }
                    if self.link_query.is_some() {
                        break;
                    }
                }
                _ => {}
            }
        }
        action
    }

    fn slash_input(&mut self, page: &mut Page, event: &Event) -> Option<EditorAction> {
        let (query, active) = self.slash.as_mut()?;
        self.slash_scroll = true;
        match event {
            Event::Text(text) => {
                query.push_str(text);
                *active = 0;
            }
            Event::Key {
                key, pressed: true, ..
            } => match key {
                Key::Backspace => {
                    if query.pop().is_none() {
                        self.slash = None;
                    } else {
                        *active = 0;
                    }
                }
                Key::ArrowDown => {
                    let count = commands_at(query, self.layout_depth).len();
                    if count > 0 {
                        *active = (*active + 1) % count;
                    }
                }
                Key::ArrowUp => {
                    let count = commands_at(query, self.layout_depth).len();
                    if count > 0 {
                        *active = (*active + count - 1) % count;
                    }
                }
                Key::Escape => {
                    self.slash = None;
                    self.slash_scroll = false;
                }
                Key::Enter => {
                    if let Some(&cmd) = commands_at(query, self.layout_depth).get(*active) {
                        return self.command(page, cmd);
                    }
                    let literal = format!("/{query}");
                    self.slash = None;
                    self.insert_text(page, &literal);
                }
                _ => {}
            },
            _ => {}
        }
        None
    }

    pub(super) fn select_page(&mut self, page: &Page) {
        let mut blocks = edit::visible(&page.blocks)
            .map(|i| &page.blocks[i])
            .filter(|b| editable(b.kind));
        let Some(first) = blocks.next().or_else(|| page.blocks.first()) else {
            return;
        };
        let last = blocks.last().unwrap_or(first);
        self.set_point(first.id, 0, false);
        self.set_point(last.id, last.text.len(), true);
        self.selection.as_mut().unwrap().scope = SelectionScope::Page;
        self.reveal = false;
    }

    pub(super) fn key(&mut self, page: &mut Page, rows: &[Row], key: Key, mods: Modifiers) {
        if page.locked
            && (mods.alt
                || !matches!(
                    key,
                    Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Home
                        | Key::End
                        | Key::A
                        | Key::Escape
                ))
        {
            return;
        }
        let Some(s) = self.selection else { return };
        let Some(i) = index(page, s.focus.block) else {
            return;
        };
        if s.structural() {
            match key {
                Key::Backspace | Key::Delete => {
                    self.erase_range(page);
                    return;
                }
                Key::A if mods.command => {
                    self.select_page(page);
                    return;
                }
                Key::Escape => {
                    self.restore_selection(None);
                    return;
                }
                _ => {}
            }
        }
        if !editable(page.blocks[i].kind) {
            return;
        }
        let block = &page.blocks[i];
        let at = s.focus.offset.min(block.text.len());
        let code = matches!(block.kind, BlockKind::Code { .. });
        let plain = plain_text(block.kind);
        let single = s.anchor.block == s.focus.block;
        if !matches!(key, Key::ArrowDown | Key::ArrowUp) {
            self.desired_x = None;
        }
        match key {
            Key::A if mods.command => {
                if single && s.scope == SelectionScope::Text {
                    self.set_point(block.id, 0, false);
                    self.set_point(block.id, block.text.len(), true);
                    self.selection.as_mut().unwrap().scope = SelectionScope::Block;
                } else {
                    self.select_page(page);
                }
            }
            Key::Enter if plain && single && (mods.command || !code) => self.exit_block(page, i),
            Key::Enter if code && single => self.code_newline(page),
            Key::Enter if mods.shift => self.insert_text(page, "\n"),
            Key::Enter
                if mods.command
                    && (matches!(block.kind, BlockKind::Callout { .. })
                        || block.progress.is_some()) =>
            {
                self.exit_block(page, i)
            }
            Key::Enter if mods.command => match &mut page.blocks[i].kind {
                BlockKind::Checklist { checked } => *checked = !*checked,
                BlockKind::Toggle { .. }
                | BlockKind::ToggleHeading { .. }
                | BlockKind::Heading1
                | BlockKind::Heading2
                | BlockKind::Heading3 => self.toggle(page, i),
                BlockKind::Progress => self.add_task(page, i),
                _ => {}
            },
            Key::Enter => {
                if !self.markdown_enter(page) {
                    self.split(page);
                }
            }
            Key::Tab if code => self.indent_code(page, i, mods.shift),
            Key::Tab => self.indent(page, i, !mods.shift),
            Key::ArrowUp | Key::ArrowDown if mods.alt => {
                self.shift_block(page, i, key == Key::ArrowDown)
            }
            Key::ArrowLeft | Key::ArrowRight | Key::Backspace | Key::Delete => {
                let deleting = matches!(key, Key::Backspace | Key::Delete);
                let forward = matches!(key, Key::ArrowRight | Key::Delete);
                if (s.focus != s.anchor || s.scope == SelectionScope::Page)
                    && (deleting || !mods.shift)
                {
                    if deleting {
                        self.erase_range(page);
                    } else if let Some((start, end)) = bounds(page, s) {
                        let (i, at) = if forward { end } else { start };
                        self.set_point(page.blocks[i].id, at, false);
                    }
                    return;
                }
                let end = page.blocks[i].text.len();
                let to = if (forward && at == end) || (!forward && at == 0) {
                    if deleting && !forward && plain && end == 0 {
                        page.blocks[i].kind = BlockKind::Paragraph;
                        page.blocks[i].bookmark = None;
                        return;
                    }
                    adjacent_editable(page, i, forward)
                        .filter(|&j| {
                            !deleting
                                || (j.abs_diff(i) == 1
                                    && !plain
                                    && !plain_text(page.blocks[j].kind)
                                    && !matches!(
                                        page.blocks[i.max(j)].kind,
                                        BlockKind::Toggle { .. }
                                            | BlockKind::ToggleHeading { .. }
                                            | BlockKind::Progress
                                            | BlockKind::Callout { .. }
                                    ))
                        })
                        .map(|j| {
                            (
                                j,
                                if forward {
                                    0
                                } else {
                                    page.blocks[j].text.len()
                                },
                            )
                        })
                } else {
                    Some((
                        i,
                        edit::step(&page.blocks[i].text.plain(), at, forward, mods.command),
                    ))
                };
                if let Some((j, offset)) = to {
                    self.set_point(page.blocks[j].id, offset, deleting || mods.shift);
                    if deleting {
                        self.erase_range(page);
                    }
                } else if deleting && !forward && at == 0 && list(page.blocks[i].kind) {
                    page.blocks[i].kind = BlockKind::Paragraph;
                    page.blocks[i].reminder = None;
                    page.blocks[i].depth = 0;
                }
            }
            Key::Home | Key::End => {
                let forward = key == Key::End;
                if mods.command {
                    let mut targets = edit::visible(&page.blocks)
                        .map(|n| &page.blocks[n])
                        .filter(|b| editable(b.kind));
                    let block = if code {
                        Some(block)
                    } else if forward {
                        targets.last()
                    } else {
                        targets.next()
                    };
                    if let Some(b) = block {
                        self.set_point(b.id, if forward { b.text.len() } else { 0 }, mods.shift);
                    }
                } else {
                    let offset = rows.iter().find(|r| r.block == s.focus.block).map_or(
                        if forward {
                            page.blocks[i].text.len()
                        } else {
                            0
                        },
                        |row| {
                            let cursor = CCursor::new(at);
                            if forward {
                                row.galley.cursor_end_of_row(&cursor).index.0
                            } else {
                                row.galley.cursor_begin_of_row(&cursor).index.0
                            }
                        },
                    );
                    self.set_point(page.blocks[i].id, offset, mods.shift);
                }
            }
            Key::ArrowUp | Key::ArrowDown => {
                let Some(r) = rows.iter().position(|r| r.block == s.focus.block) else {
                    return;
                };
                let row = &rows[r];
                let cursor = CCursor::new(at);
                let down = key == Key::ArrowDown;
                let local_x = self.desired_x.unwrap_or_else(|| {
                    row.galley.pos_from_cursor(cursor).center().x + row.rect.left()
                }) - row.rect.left();
                let (new_cursor, x) = if down {
                    row.galley.cursor_down_one_row(&cursor, Some(local_x))
                } else {
                    row.galley.cursor_up_one_row(&cursor, Some(local_x))
                };
                let desired_x = local_x + row.rect.left();
                let target = if x.is_some() {
                    Some((row.block, new_cursor.index.0))
                } else {
                    // A collapsed bookmark has no text row until the cursor enters it.
                    let Some(next) = adjacent_editable(page, i, down) else {
                        return;
                    };
                    let next = &page.blocks[next];
                    let target = rows.iter().find(|r| r.block == next.id);
                    target
                        .map(|target| {
                            let pos = vec2(
                                desired_x - target.rect.left(),
                                if down { 0.0 } else { target.galley.size().y },
                            );
                            (target.block, target.galley.cursor_from_pos(pos).index.0)
                        })
                        .or_else(|| Some((next.id, if down { 0 } else { next.text.len() })))
                };
                if let Some((id, offset)) = target
                    && let Some(index) = index(page, id)
                {
                    self.set_point(
                        id,
                        snap(&page.blocks[index].text.plain(), offset),
                        mods.shift,
                    );
                    self.desired_x = Some(desired_x);
                }
            }
            Key::Escape => {
                self.set_point(s.focus.block, at, false);
            }
            _ => {}
        }
    }
}
