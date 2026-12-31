//! Durable chat belongs to the unlocked notebook. Transcript, working context
//! and in-memory-only UI (drafts, authorizations, undo handles) stay separate.
use super::*;
use crate::storage::ChatThread;
use chrono::Utc;
use serde::{Deserialize, Serialize};

mod list;
pub(super) mod recall;
#[cfg(test)]
mod tests;

struct Draft {
    text: String,
    mentions: chat::composer::Mentions,
    photos: chat::photos::Draft,
    excluded_page: Option<Id>,
}

#[derive(Default)]
pub(super) struct Threads {
    pub(super) cards: embeds::Cache,
    pub(super) list: Option<list::List>,
    // Each tab may browse independently. Only one surface owns the shared
    // conversation, including its draft, mention picker and active request.
    pages: HashMap<Id, list::List>,
    pub(super) page_owner: Option<Id>,
    loaded: bool,
    entries: Vec<ChatThread>,
    current: Option<Id>,
    // Lines are append-only. Tool/UI lines have no persistent counterpart.
    saved_rows: usize,
    stored_messages: usize,
    // Following a citation should be reversible without changing tab history.
    source_trail: Vec<Id>,
    drafts: HashMap<Option<Id>, Draft>,
    pub(super) save_error: Option<String>,
    pub(super) other_provider: bool,
}

// Borrow on save, own on load. Tool arguments, raw results and approval UI
// never get serialized as conversational context.
#[derive(Serialize, Deserialize)]
struct Transcript<M> {
    provider: String,
    calibration: String,
    memory: M,
    #[serde(skip_serializing)]
    messages: Vec<Line>,
    pending: bool,
}
type Saved = Transcript<context::Memory>;

impl Line {
    fn conversational(&self) -> bool {
        matches!(
            self.label.as_str(),
            "You" | "Parchment" | "Summarize page" | "AI search" | "Interrupted reply"
        )
    }
}

impl Preferences {
    fn provider_scope(&self) -> String {
        if self.chatgpt {
            "ChatGPT".into()
        } else {
            self.key_slot()
        }
    }
    pub(super) fn calibration(&self) -> String {
        if self.chatgpt {
            self.plan_model.clone()
        } else {
            format!("{}:{}", self.context_limit, self.model.trim())
        }
    }
}

impl Threads {
    pub(super) fn editing(&self, ctx: &egui::Context) -> bool {
        self.list.as_ref().is_some_and(|list| list.editing(ctx))
            || self.pages.values().any(|list| list.editing(ctx))
    }
    #[cfg(test)]
    pub(super) fn search_text(&self) -> &str {
        self.list.as_ref().unwrap().query()
    }

    pub(super) fn current(&self) -> Option<Id> {
        self.current
    }
    pub(super) fn title(&self) -> &str {
        self.current
            .and_then(|id| self.title_of(id))
            .unwrap_or("Ask AI")
    }
    pub(super) fn title_of(&self, id: Id) -> Option<&str> {
        self.entries
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.title.as_str())
    }
    pub(super) fn source_origin(&self) -> Option<(Id, &str)> {
        let &id = self.source_trail.last()?;
        Some((id, self.title_of(id)?))
    }
    fn update(&mut self, thread: ChatThread) {
        self.current = Some(thread.id);
        self.entries.retain(|t| t.id != thread.id);
        self.entries.insert(0, thread);
        self.loaded = true;
        self.other_provider = false;
        self.save_error = None;
    }
    pub(super) fn toggle(&mut self) {
        self.list = if self.list.is_some() {
            None
        } else {
            Some(list::List::default())
        };
    }
}

fn title(line: &Line) -> String {
    let body = line.body.trim();
    let mut label = String::new();
    // Skip embedded card syntax and the UUID destination of internal links.
    let mut in_code = false;
    for row in body.lines() {
        let row = row.trim();
        if row.starts_with("\x60\x60\x60") {
            in_code = !in_code;
            continue;
        }
        if in_code || row.is_empty() {
            continue;
        }
        let mut rest = row;
        while let Some((start, tail)) = rest.split_once("](parchment://") {
            label.push_str(start);
            rest = tail.split_once(')').map_or("", |(_, end)| end);
        }
        label.push_str(rest);
        break;
    }
    let plain = label
        .trim_matches(['#', '*', '_', '\x60', ' '])
        .replace(['[', ']', '\\'], "");
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = match line.label.as_str() {
        "Summarize page" => format!("Summary · {plain}"),
        "AI search" => format!("Search · {plain}"),
        _ if plain.is_empty() && !line.images.is_empty() => "Image chat".into(),
        _ if plain.is_empty() => "Workspace chat".into(),
        _ => plain,
    };
    let mut short = name.chars().take(70).collect::<String>();
    if short.len() < name.len() {
        short.push('…')
    }
    short
}

impl Notebook {
    pub(super) fn reset_chat_page(&mut self) {
        let id = self.tabs.current().id;
        self.ai.threads.pages.remove(&id);
        if self.ai.threads.page_owner == Some(id) {
            self.ai.threads.page_owner = None;
        }
    }

    pub(super) fn refocus_chat_library(&mut self) {
        if let Some(list) = self.ai.threads.pages.get_mut(&self.tabs.current().id) {
            list.refocus();
        }
    }

    pub(super) fn load_chat_titles(&mut self) -> Result<()> {
        if !self.ai.threads.loaded {
            self.ai.threads.entries = self.store.chat_threads()?;
            self.ai.threads.loaded = true;
        }
        Ok(())
    }

    // Load lazily. Enabling a separate MCP connection alone never loads chats.
    pub(super) fn load_chats(&mut self, ctx: &egui::Context) {
        if self.ai.threads.loaded || !self.ai_enabled() {
            return;
        }
        let result = (|| -> Result<()> {
            self.load_chat_titles()?;
            if let Some(thread) = self.ai.threads.entries.first() {
                let id = thread.id;
                let saved = self.read_chat(id)?;
                // Never send a previous provider's conversation implicitly.
                if saved.provider == self.preferences.ai.provider_scope() {
                    self.activate_chat(ctx, Some((id, saved)));
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.status = Some(Notice::error("Couldn’t load recent chat", e.to_string()));
        }
    }

    fn read_chat(&self, id: Id) -> Result<Saved> {
        let data = self.store.load_chat(id)?;
        let saved: Saved = serde_json::from_str(&data).context("Unreadable chat history")?;
        ensure!(
            saved.messages.iter().all(Line::conversational),
            "Unknown saved message"
        );
        Ok(saved)
    }

    fn write_chat(&mut self, pending: bool) -> Result<()> {
        let current = self.ai.threads.current;
        let existing = current.and_then(|id| self.ai.threads.entries.iter().find(|t| t.id == id));
        let title = match existing {
            Some(thread) => thread.title.clone(),
            None => {
                let Some(first) = self.ai.log.iter().find(|line| line.conversational()) else {
                    return Ok(());
                };
                title(first)
            }
        };
        let now = Utc::now().timestamp_millis();
        let thread = ChatThread {
            id: current.unwrap_or_else(Id::new_v4),
            title,
            pinned: existing.is_some_and(|t| t.pinned),
            updated_ms: now,
        };
        let header = serde_json::to_string(&Transcript {
            provider: self.preferences.ai.provider_scope(),
            calibration: self.preferences.ai.calibration(),
            memory: &self.ai.history,
            messages: Vec::new(),
            pending,
        })?;
        let unsaved = self
            .ai
            .log
            .get(self.ai.threads.saved_rows..)
            .context("Chat changed")?;
        let mut messages = Vec::new();
        for line in unsaved.iter().filter(|m| m.conversational()) {
            let images = (!line.images.is_empty())
                .then(|| serde_json::to_string(&line.images))
                .transpose()?;
            messages.push((serde_json::to_string(line)?, images));
        }
        self.store
            .append_chat(&thread, self.ai.threads.stored_messages, &header, &messages)?;
        self.ai.threads.saved_rows = self.ai.log.len();
        self.ai.threads.stored_messages += messages.len();
        self.ai.threads.update(thread);
        Ok(())
    }

    pub(super) fn persist_chat(&mut self, pending: bool) {
        if let Err(e) = self.write_chat(pending) {
            self.ai.threads.save_error = Some(e.to_string());
        }
    }

    fn activate_chat(&mut self, ctx: &egui::Context, next: Option<(Id, Saved)>) {
        let prior = self.ai.threads.current;
        let id = next.as_ref().map(|(id, _)| *id);
        if !self.ai.draft.is_empty()
            || !self.ai.photos.is_empty()
            || self.ai.excluded_page.is_some()
        {
            self.ai.mentions.detach();
            self.ai.threads.drafts.insert(
                prior,
                Draft {
                    text: std::mem::take(&mut self.ai.draft),
                    mentions: std::mem::take(&mut self.ai.mentions),
                    photos: std::mem::take(&mut self.ai.photos),
                    excluded_page: self.ai.excluded_page.take(),
                },
            );
        }
        self.ai.mentions.clear(ctx, &mut self.ai.draft);
        if let Some(draft) = self.ai.threads.drafts.remove(&id) {
            self.ai.mentions = draft.mentions;
            self.ai.draft = draft.text;
            self.ai.photos = draft.photos;
            self.ai.excluded_page = draft.excluded_page;
        }
        self.ai.log.clear();
        self.ai.invalidate_cards();
        self.ai.transcript = Default::default();
        self.ai.threads.saved_rows = 0;
        self.ai.threads.stored_messages = 0;
        self.ai.proposed.clear();
        self.ai.sources.clear();
        self.ai.failed = None;
        self.ai.actions.clear();
        self.ai.expanded = None;
        self.ai.partial.clear();
        self.ai.preview = None;
        self.ai.history = Default::default();
        self.ai.usage = None;
        self.ai.threads.list = None;
        self.ai.threads.current = id;
        self.ai.threads.source_trail.clear();
        self.ai.threads.save_error = None;
        self.ai.threads.other_provider = false;
        self.ai.show_changes = false;
        self.ai.focus = true;
        if let Some((_, mut saved)) = next {
            let mut snapshot = None;
            for line in &mut saved.messages {
                if matches!(line.label.as_str(), "You" | "Parchment") {
                    line.content = Some(embeds::Content::restored(
                        &line.body,
                        line.sources.clone(),
                        || {
                            snapshot
                                .get_or_insert_with(|| self.snapshot().workspace)
                                .clone()
                        },
                    ));
                }
            }
            self.ai.threads.other_provider = saved.provider != self.preferences.ai.provider_scope();
            saved.memory.restore_images(&saved.messages);
            self.ai.history = saved.memory;
            if self.ai.threads.other_provider
                || saved.calibration != self.preferences.ai.calibration()
            {
                self.ai.history.forget_calibration();
            }
            self.ai.usage = self.ai.history.stats();
            self.ai.threads.stored_messages = saved.messages.len();
            self.ai.threads.saved_rows = saved.messages.len();
            self.ai.log = saved.messages;
            if saved.pending {
                self.ai
                    .line("Interrupted", "This request didn’t finish.", true);
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn change_chat_provider(&mut self, ctx: &egui::Context) {
        if self.ai.threads.loaded {
            self.activate_chat(ctx, None);
        }
    }

    pub(super) fn new_chat(&mut self, ctx: &egui::Context) {
        if self.ai.job.is_some() {
            return;
        }
        if self.ai.threads.save_error.is_some() {
            self.persist_chat(false);
            if self.ai.threads.save_error.is_some() {
                return;
            }
        }
        self.activate_chat(ctx, None);
    }

    fn choose_chat(&mut self, ctx: &egui::Context, command: list::Command) -> Result<()> {
        use list::Command;
        if !matches!(command, Command::Back)
            && !matches!(command, Command::Open(id) if Some(id) == self.ai.threads.current)
        {
            ensure!(
                self.ai.job.is_none(),
                "Wait for the current request to finish."
            );
        }
        match command {
            Command::Back => {
                self.ai.threads.list = None;
                self.ai.focus = true;
            }
            Command::Open(id) => {
                if Some(id) == self.ai.threads.current {
                    self.ai.threads.list = None;
                    self.ai.focus = true;
                } else {
                    if self.ai.threads.save_error.is_some() {
                        self.write_chat(false)?;
                    }
                    let data = self.read_chat(id)?;
                    self.activate_chat(ctx, Some((id, data)));
                }
            }
            Command::Pin(id, pinned) => {
                self.store.set_chat_pinned(id, pinned)?;
                if let Some(row) = self.ai.threads.entries.iter_mut().find(|t| t.id == id) {
                    row.pinned = pinned;
                }
            }
            Command::Rename(id, title) => {
                self.store.rename_chat(id, &title)?;
                if let Some(row) = self.ai.threads.entries.iter_mut().find(|t| t.id == id) {
                    row.title = title.trim().into();
                }
            }
            Command::Delete(id) => {
                self.store.delete_chat(id)?;
                self.ai.threads.entries.retain(|t| t.id != id);
                self.ai.threads.source_trail.retain(|t| *t != id);
                if self.ai.threads.current == Some(id) {
                    let listing = self.ai.threads.list.is_some();
                    self.activate_chat(ctx, None);
                    self.ai.threads.list = listing.then(Default::default);
                    self.ai.threads.page_owner = None;
                }
                self.ai.threads.drafts.remove(&Some(id));
            }
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn follow_chat_source(&mut self, ctx: &egui::Context, id: Id) {
        let mut trail = std::mem::take(&mut self.ai.threads.source_trail);
        let origin = self.ai.threads.current;
        if let Err(error) = self.choose_chat(ctx, list::Command::Open(id)) {
            self.status = Some(Notice::error("Couldn’t open chat", error.to_string()));
        } else if let Some(index) = trail.iter().position(|&t| t == id) {
            // Returning to an earlier chat also breaks cycles in citations.
            trail.truncate(index);
        } else if let Some(origin) = origin {
            trail.push(origin);
        }
        self.ai.threads.source_trail = trail;
    }

    pub(super) fn chat_history(&mut self, ui: &mut Ui, busy: bool) {
        let threads = &mut self.ai.threads;
        if let Some(list) = threads.list.as_mut()
            && let Some(command) = list.show(ui, &threads.entries, threads.current, busy)
            && let Err(e) = self.choose_chat(ui.ctx(), command)
        {
            self.status = Some(Notice::error("Chat history", e.to_string()));
        }
    }

    pub(super) fn chat_library(&mut self, ui: &mut Ui, busy: bool) {
        let tab = self.tabs.current().id;
        let focus = tab == self.tabs.active && !self.ai.open;
        let threads = &mut self.ai.threads;
        threads
            .pages
            .retain(|id, _| self.tabs.items.iter().any(|t| t.id == *id));
        let list = threads
            .pages
            .entry(tab)
            .or_insert_with(|| list::List::page(tab, focus));
        let Some(command) = list.show(ui, &threads.entries, threads.current, busy) else {
            return;
        };
        if command == list::Command::Back {
            self.back_or_forward(false);
            return;
        }
        let opening = matches!(command, list::Command::Open(_));
        if let Err(e) = self.choose_chat(ui.ctx(), command) {
            self.status = Some(Notice::error("Chat history", e.to_string()));
        } else if opening {
            self.show_conversation();
        }
    }
}
