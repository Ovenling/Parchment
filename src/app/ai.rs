//! Only the unlocked notebook owns the live workspace. Neither model workers
//! nor the stdio adapter can access SQLite or apply changes independently.
use super::*;
use anyhow::ensure;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use zeroize::Zeroizing;

mod chat;
mod columns;
pub(crate) use columns::column_button;
mod config;
mod context;
#[cfg(not(target_os = "android"))]
mod device;
mod edits;
mod embeds;
mod external;
mod jobs;
mod markdown;
pub(super) mod mcp;
mod permissions;
mod provider;
#[cfg(target_os = "linux")]
mod secrets;
#[cfg(target_os = "android")]
use crate::android::secrets;
#[cfg(windows)]
use crate::security::secrets;
mod threads;
mod tools;
use config::{Account, AuthJob};
use jobs::Job;
#[cfg(test)]
mod tests;

#[derive(Clone, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Device {
    enabled: BTreeSet<String>,
    local: BTreeSet<String>,
    keys: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    #[cfg_attr(target_os = "android", serde(flatten))]
    #[cfg_attr(not(target_os = "android"), serde(skip))]
    pub(super) device: Device,
    chatgpt: bool,
    model: String,
    endpoint: String,
    plan_model: String,
    context_limit: usize,
    welcomed: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            device: Device::default(),
            chatgpt: true,
            model: String::new(),
            endpoint: "http://localhost:11434/v1".into(),
            plan_model: String::new(),
            context_limit: 32_768,
            welcomed: false,
        }
    }
}

// Scope grants to the file on this device. An independent copy or a
// replacement at the same path starts disconnected.
fn identity(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let Ok((device, file)) = crate::storage::file_identity(path) else {
        return String::new();
    };
    format!(
        "{:x}",
        Sha256::digest(format!(
            "{}:{}:{}",
            desktop::workspace_key(path),
            device,
            file
        ))
    )
}

#[derive(Clone)]
enum Target {
    Chat(String, Option<Id>, Arc<[String]>),
    Summary(Id),
    Search(String),
    Cell(Id, Id, Id),
    Block(Id, String),
}
impl Target {
    fn key(&self) -> Option<egui::Id> {
        match self {
            Self::Cell(_, page, field) => Some(egui::Id::unique((*page, *field))),
            Self::Block(id, _) => Some(egui::Id::unique(*id)),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
struct Bus {
    enabled: bool,
    batch: Option<columns::Batch>,
    pending: VecDeque<Target>,
    running: Option<egui::Id>,
    busy: HashSet<egui::Id>,
    errors: HashMap<egui::Id, String>,
    cancel: Vec<egui::Id>,
}
fn bus(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique(("notebook-ai", ctx.viewport_id()))
}
fn with_bus<T>(ctx: &egui::Context, f: impl FnOnce(&mut Bus) -> T) -> T {
    let key = bus(ctx);
    ctx.data_mut(|d| f(d.get_temp_mut_or_default(key)))
}
#[cfg(test)]
pub(crate) fn enable_for_test(ctx: &egui::Context) {
    with_bus(ctx, |b| b.enabled = true);
}
pub(crate) fn enabled(ctx: &egui::Context) -> bool {
    with_bus(ctx, |b| b.enabled)
}
fn enqueue(ctx: &egui::Context, target: Target) {
    with_bus(ctx, |bus| {
        if !bus.enabled {
            return;
        }
        if let Some(key) = target.key() {
            if !bus.busy.insert(key) {
                return;
            }
            bus.errors.remove(&key);
        }
        bus.pending.push_back(target);
    });
    ctx.request_repaint();
}
pub(crate) fn request_cell(ctx: &egui::Context, db: Id, page: Id, field: Id) {
    enqueue(ctx, Target::Cell(db, page, field))
}
pub(crate) fn request_block(ctx: &egui::Context, block: Id, instructions: String) {
    enqueue(ctx, Target::Block(block, instructions))
}
pub(crate) fn cancel_block(ctx: &egui::Context, id: Id) {
    with_bus(ctx, |bus| bus.cancel.push(egui::Id::unique(id)));
    ctx.request_repaint();
}
pub(crate) fn busy(ctx: &egui::Context, id: Id) -> bool {
    with_bus(ctx, |b| b.busy.contains(&egui::Id::unique(id)))
}
pub(crate) fn error(ctx: &egui::Context, id: Id) -> Option<String> {
    with_bus(ctx, |b| b.errors.get(&egui::Id::unique(id)).cloned())
}
pub(crate) fn cell_busy(ctx: &egui::Context, page: Id, field: Id) -> bool {
    with_bus(ctx, |b| b.busy.contains(&egui::Id::unique((page, field))))
}
pub(crate) fn cell_queued(ctx: &egui::Context, page: Id, field: Id) -> bool {
    let key = egui::Id::unique((page, field));
    with_bus(ctx, |b| b.running != Some(key) && b.busy.contains(&key))
}
pub(crate) fn cell_error(ctx: &egui::Context, page: Id, field: Id) -> Option<String> {
    with_bus(ctx, |b| {
        b.errors.get(&egui::Id::unique((page, field))).cloned()
    })
}

#[derive(Default)]
pub(super) struct State {
    key: String,
    server: Option<mcp::Server>,
    mcp_error: Option<String>,
    job: Option<Job>,
    auth: Option<AuthJob>,
    account: Option<Account>,
    auth_error: Option<String>,
    welcome: bool,
    api_key: Zeroizing<String>,
    open: bool,
    floating: bool,
    docked: bool,
    draft: String,
    photos: chat::photos::Draft,
    excluded_page: Option<Id>,
    mentions: chat::composer::Mentions,
    expanded: Option<embeds::Card>,
    actions: Vec<embeds::Action>,
    proposed: Vec<embeds::Spec>,
    log: Vec<Line>,
    transcript: chat::TranscriptRows,
    history: context::Memory,
    threads: threads::Threads,
    usage: Option<context::Stats>,
    partial: String,
    preview: Option<markdown::Document>,
    changes: VecDeque<edits::Change>,
    pending_revert: Option<Id>,
    approval: Option<jobs::Permission>,
    status: String,
    sources: Vec<Id>,
    chat_sources: Vec<Id>,
    focus: bool,
    show_changes: bool,
    failed: Option<Target>,
}
// Store the reference actually sent, independently of the current tab or
// any later rename. No page content or current navigation state is saved.
#[derive(serde::Serialize, serde::Deserialize)]
struct ChatAttachment {
    id: Id,
    title: String,
    database: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Line {
    label: String,
    body: String,
    // Images are stored with the individual message, in a distinct column
    // so searching earlier chats doesn't fetch or parse them.
    #[serde(default, skip_serializing)]
    images: Vec<String>,
    #[serde(skip)]
    thumbnails: chat::photos::Thumbnails,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attachment: Option<ChatAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<Id>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    chat_sources: Vec<Id>,
    #[serde(skip)]
    error: bool,
    #[serde(skip)]
    change: Option<Id>,
    #[serde(skip)]
    content: Option<embeds::Content>,
}
impl State {
    pub(super) fn invalidate_cards(&mut self) {
        self.threads.cards.invalidate();
    }

    pub(super) fn new(path: &Path) -> Self {
        Self {
            key: identity(path),
            ..Default::default()
        }
    }
    fn line(&mut self, label: &str, body: impl Into<String>, error: bool) {
        self.log.push(Line {
            label: label.to_owned(),
            body: body.into(),
            images: Vec::new(),
            thumbnails: Default::default(),
            attachment: None,
            sources: Vec::new(),
            chat_sources: Vec::new(),
            error,
            change: None,
            content: None,
        });
    }
    fn open(&mut self) {
        self.open = true;
        self.threads.list = None;
        self.focus = true;
        self.show_changes = false;
    }
}

impl Notebook {
    pub(super) fn ai_composing(&self, ctx: &egui::Context) -> bool {
        (self.ai.open || self.route() == Route::Chats)
            && (ctx.memory(|m| m.has_focus(egui::Id::unique("parchment-ai-draft")))
                || self.ai.threads.editing(ctx))
    }

    pub(super) fn reset_ai(&mut self, ctx: &egui::Context) {
        self.ai = State::new(self.store.path());
        with_bus(ctx, |b| *b = Default::default());
    }

    fn rich_line(
        &mut self,
        label: &str,
        body: &str,
        attachment: Option<ChatAttachment>,
        images: &[String],
        sources: Vec<Id>,
        chat_sources: Vec<Id>,
    ) {
        let content = embeds::Content::new(body, sources.clone(), self);
        self.ai.log.push(Line {
            label: label.into(),
            body: body.into(),
            attachment,
            images: images.to_owned(),
            thumbnails: Default::default(),
            sources,
            chat_sources,
            error: false,
            change: None,
            content: Some(content),
        });
    }

    // A remote edit invalidates the context of pending requests. The file,
    // account and conversation are unchanged. Each reversal checks its own
    // post-image before applying, so unrelated edits can still be reverted.
    pub(super) fn sync_ai(&mut self, ctx: &egui::Context) {
        self.stop_ai_job(ctx);
        self.ai.pending_revert = None;
        with_bus(ctx, |b| {
            *b = Bus {
                enabled: self.ai_enabled(),
                ..Default::default()
            }
        });
    }

    pub(super) fn ai_enabled(&self) -> bool {
        !self.ai.key.is_empty() && self.preferences.ai.device.enabled.contains(&self.ai.key)
    }
    fn mcp_enabled(&self) -> bool {
        !cfg!(target_os = "android")
            && !self.ai.key.is_empty()
            && self.preferences.ai.device.local.contains(&self.ai.key)
    }
    pub(super) fn poll_ai(&mut self, ctx: &egui::Context) {
        let active = self.ai_enabled();
        let local = self.mcp_enabled();
        if (active || local) && identity(self.store.path()) != self.ai.key {
            self.reset_ai(ctx);
            return;
        }
        with_bus(ctx, |b| {
            if b.enabled != active {
                *b = Bus {
                    enabled: active,
                    ..Default::default()
                };
            }
        });
        if local {
            if self.ai.server.is_none() && self.ai.mcp_error.is_none() {
                match mcp::Server::listen(ctx, &self.ai.key) {
                    Ok(server) => self.ai.server = Some(server),
                    Err(e) => self.ai.mcp_error = Some(e.to_string()),
                }
            }
            if let Some(request) = self.ai.server.as_ref().and_then(mcp::Server::next) {
                request.respond(self);
            }
        } else {
            self.ai.server = None;
            self.ai.mcp_error = None;
        }
        if let Some(id) = self.ai.pending_revert.take() {
            if let Err(e) = self.revert_ai(id) {
                self.ai.line("Couldn’t revert", e.to_string(), true);
                self.status = Some(Notice::error("Couldn’t revert", e.to_string()));
            }
            ctx.request_repaint();
        }
        if !active {
            return;
        }
        for action in std::mem::take(&mut self.ai.actions) {
            if let Err(error) = self.chat_action(ctx, action) {
                self.status = Some(Notice::error(
                    "Couldn’t apply chat action",
                    error.to_string(),
                ));
            }
        }
        self.poll_auth(ctx);
        self.poll_jobs(ctx);
    }

    pub(super) fn ask_search(&mut self, ctx: &egui::Context, query: String) {
        if self.ai_enabled() && !query.trim().is_empty() {
            self.ai.open();
            enqueue(ctx, Target::Search(query));
        }
    }
    pub(super) fn summarize(&mut self, ctx: &egui::Context, id: Id) {
        self.ai.open();
        enqueue(ctx, Target::Summary(id));
    }
}
