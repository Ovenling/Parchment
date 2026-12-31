//! A mention is one editor character. The draft and egui's undo buffer use
//! the same character offsets for navigation, selection, IME and deletion.
//! Markdown only crosses the clipboard and chat boundaries.
use super::*;
use egui::{
    Event, OutputCommand,
    text::{CCursor, CCursorRange},
    text_edit::TextEditState,
};
use std::ops::Range;

mod database;
mod layout;
mod picker;
use picker::Picker;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::app::ai) struct Mentions {
    // Entries live as long as the draft, including deleted chips reachable
    // by undo. Keys are private-use scalars, never labels or workspace IDs.
    tokens: HashMap<char, Chip>,
    next: u32,
    picker: Option<Picker>,
    database: Option<database::Editor>,
    bound: bool,
}

#[derive(Clone)]
struct Chip {
    title: String,
    icon: Icon,
    markdown: String,
}

impl Chip {
    fn link(id: Id, kind: &str, title: &str, icon: Icon) -> Self {
        let title = title.replace(['\r', '\n'], " ");
        let mut escaped = String::new();
        for c in title.chars() {
            if c.is_ascii_punctuation() {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        Self {
            markdown: format!("[{escaped}](parchment://{kind}/{id})"),
            title,
            icon,
        }
    }

    fn embed(title: String, icon: Icon, data: Value) -> Self {
        Self {
            title,
            icon,
            markdown: format!("\n\n\x60\x60\x60parchment\n{data}\n\x60\x60\x60\n\n"),
        }
    }
}

pub(super) fn field_id() -> egui::Id {
    egui::Id::unique("parchment-ai-draft")
}

fn byte_offset(s: &str, cursor: CCursor) -> usize {
    s.char_indices()
        .nth(cursor.index.0)
        .map_or(s.len(), |(i, _)| i)
}

fn selected(ctx: &egui::Context, text: &str) -> Range<usize> {
    if let Some(range) = TextEditState::load(ctx, field_id()).and_then(|s| s.cursor.char_range()) {
        let [a, b] = range.sorted_cursors();
        byte_offset(text, a)..byte_offset(text, b)
    } else {
        text.len()..text.len()
    }
}

fn replace(ctx: &egui::Context, text: &mut String, range: Range<usize>, value: &str) {
    let mut state = TextEditState::load(ctx, field_id()).unwrap_or_default();
    let mut undo = state.undoer();
    if let Some(before) = state.cursor.char_range() {
        undo.add_undo(&(before, text.clone()));
    }
    let end = text[..range.start].chars().count() + value.chars().count();
    text.replace_range(range, value);
    let after = CCursorRange::one(CCursor::new(end));
    undo.add_undo(&(after, text.clone()));
    state.set_undoer(undo);
    state.cursor.set_char_range(Some(after));
    state.store(ctx, field_id());
    ctx.memory_mut(|m| m.request_focus(field_id()));
    ctx.request_repaint();
}

#[derive(Default)]
struct Keys {
    step: isize,
    expand: bool,
    back: bool,
    accept: bool,
    cancel: bool,
}

impl Mentions {
    pub(in crate::app::ai) fn detach(&mut self) {
        self.picker = None;
        self.database = None;
        self.bound = false;
    }

    pub(in crate::app::ai) fn clear(&mut self, ctx: &egui::Context, text: &mut String) {
        *self = Self::default();
        text.clear();
        TextEditState::default().store(ctx, field_id());
    }

    fn token(&mut self, chip: Chip, raw: &str) -> String {
        // Avoid collisions with a private-use character already in the draft.
        while self.next < 0xfffe {
            let key = char::from_u32(0xf0000 + self.next).unwrap();
            self.next += 1;
            if !raw.contains(key) {
                self.tokens.insert(key, chip);
                return key.to_string();
            }
        }
        chip.markdown
    }

    pub(super) fn expand(&self, raw: &str) -> String {
        let mut result = String::with_capacity(raw.len());
        for c in raw.chars() {
            if let Some(chip) = self.tokens.get(&c) {
                result.push_str(&chip.markdown);
            } else {
                result.push(c);
            }
        }
        result
    }

    fn insert(&mut self, ctx: &egui::Context, text: &mut String, range: Range<usize>, chip: Chip) {
        let token = self.token(chip, text);
        replace(ctx, text, range, &token);
        self.picker = None;
        self.database = None;
    }

    pub(super) fn drop_target(
        &mut self,
        ui: &Ui,
        frame: &egui::Response,
        w: &Workspace,
        text: &mut String,
    ) {
        use crate::app::sidebar_drag::Drag;
        if frame.dnd_hover_payload::<Drag>().is_none() {
            return;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
        #[cfg(any(target_os = "linux", windows))]
        ovenling_ui::drop_target(
            ui,
            frame.rect,
            1,
            frame
                .dnd_hover_payload::<Drag>()
                .is_some_and(|drag| picker::link(w, drag.source).is_some()),
        );
        #[cfg(not(any(target_os = "linux", windows)))]
        ui.painter().rect_stroke(
            frame.rect,
            9,
            egui::Stroke::new(1.5, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
        if let Some(drag) = frame.dnd_release_payload::<Drag>()
            && let Some(chip) = picker::link(w, drag.source)
        {
            self.insert(ui.ctx(), text, selected(ui.ctx(), text), chip);
        }
    }

    fn key_events(&mut self, ui: &Ui, w: &Workspace, raw: &str) -> Keys {
        let mut keys = Keys::default();
        let open = self.picker.is_some();
        ui.input_mut(|i| {
            i.events.retain_mut(|event| {
                match event {
                    Event::Text(s) | Event::Paste(s) => {
                        // A pasted private-use character must not resurrect
                        // an unrelated entry in this draft's undo history.
                        if !self.tokens.is_empty()
                            && s.chars().any(|c| self.tokens.contains_key(&c))
                        {
                            *s = s.replace(|c| self.tokens.contains_key(&c), "\u{fffd}");
                        }
                        if let Event::Paste(s) = event
                            && s.contains("parchment://")
                        {
                            *s = self.paste(w, raw, s);
                        }
                    }
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.is_none() => {
                        match key {
                            Key::Enter => keys.accept = true,
                            Key::Tab if open => keys.accept = true,
                            Key::ArrowDown if open => keys.step += 1,
                            Key::ArrowUp if open => keys.step -= 1,
                            Key::ArrowRight if open => keys.expand = true,
                            Key::ArrowLeft if self.picker.as_ref().is_some_and(Picker::nested) => {
                                keys.back = true
                            }
                            Key::Escape if open => keys.cancel = true,
                            _ => return true,
                        }
                        return false;
                    }
                    _ => {}
                }
                true
            });
        });
        keys
    }

    fn paste(&mut self, w: &Workspace, raw: &str, pasted: &str) -> String {
        // Restore internal links copied from this or another Parchment input.
        // No remote URLs are dereferenced.
        if let Some(chip) = picker::resolve(w, pasted.trim()) {
            return self.token(chip, raw);
        }
        static LINKS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\[(?:\\.|[^\[\]\\\n])*\]\((parchment://(?:page|block|database)/[0-9a-fA-F-]{36})\)").unwrap()
        });
        LINKS
            .replace_all(pasted, |m: &regex::Captures<'_>| {
                match picker::resolve(w, &m[1]) {
                    Some(chip) => self.token(chip, raw),
                    None => m[0].to_owned(),
                }
            })
            .into_owned()
    }

    pub(super) fn field(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        raw: &mut String,
        busy: bool,
        focus: bool,
    ) -> bool {
        if !self.bound {
            TextEditState::default().store(ui.ctx(), field_id());
            self.bound = true;
        }
        if focus {
            ui.memory_mut(|m| m.request_focus(field_id()));
        }
        let focused = !busy && ui.memory(|m| m.has_focus(field_id()));
        let keys = if focused {
            self.key_events(ui, w, raw)
        } else {
            Keys::default()
        };
        let before = ui.ctx().output(|o| o.commands.len());
        let (field, edit) = layout::field(ui, raw, &self.tokens, busy);
        if !self.tokens.is_empty() {
            ui.ctx().output_mut(|o| {
                for cmd in o.commands.iter_mut().skip(before) {
                    if let OutputCommand::CopyText(s) | OutputCommand::TextSelectionSettled(s) = cmd
                    {
                        *s = self.expand(s);
                    }
                }
            });
        }
        if focus {
            field.response.request_focus();
        }
        if busy || keys.cancel {
            self.picker = None;
            self.database = None;
            return false;
        }
        if let Some(editor) = edit {
            self.database = Some(editor);
            self.picker = None;
        } else if field.response.changed() {
            self.database = None;
        }
        if let Some(mut editor) = self.database.take() {
            let mut open = true;
            if let Some(chip) = editor.show(ui, &field, w, &mut open) {
                if let Some(index) = raw.find(editor.key) {
                    self.insert(ui.ctx(), raw, index..index + editor.key.len_utf8(), chip);
                }
            } else if open {
                self.database = Some(editor);
            }
            return false;
        }
        let caret = field
            .state
            .cursor
            .char_range()
            .and_then(|r| r.single())
            .map(|c| byte_offset(raw, c));
        if field.response.changed() || field.response.clicked() {
            self.picker = caret.and_then(|end| Picker::detect(w, raw, end, &self.tokens));
        } else if self
            .picker
            .as_ref()
            .is_some_and(|p| Some(p.range.end) != caret)
        {
            self.picker = None;
        }
        if let Some(picker) = &mut self.picker {
            let mut open = true;
            let range = picker.range.clone();
            if let Some(chip) = picker.show(ui, &field, w, keys, &mut open) {
                self.insert(ui.ctx(), raw, range, chip);
            } else if !open {
                self.picker = None;
            } else {
                // Set this after TextEdit so the next Tab or Escape reaches
                // the picker instead of moving focus or closing a phone sheet.
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        field_id(),
                        egui::EventFilter {
                            tab: true,
                            vertical_arrows: true,
                            horizontal_arrows: true,
                            escape: true,
                        },
                    )
                });
            }
            false
        } else {
            keys.accept
        }
    }
}
