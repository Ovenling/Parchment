//! The chat page, sidebar, detached window and phone sheet share the same conversation,
//! draft, jobs and change history. Only their geometry differs.
pub(in crate::app::ai) mod composer;
mod images;
mod page;
pub(super) mod photos;
mod viewport;
pub(super) use viewport::TranscriptRows;

use super::*;
use crate::theme::phone;
use egui::{Frame, Label, Rect, ScrollArea, UiBuilder, vec2};

fn tool(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> bool {
    dialog::touch_icon_button(ui, icon, label, enabled).clicked()
}

enum MessageAction {
    Revert(Id),
    OpenChat(Id),
}

fn sent_attachment(
    ui: &mut Ui,
    item: &ChatAttachment,
    w: &Workspace,
    actions: &mut Vec<embeds::Action>,
) {
    let kind = if item.database { "database" } else { "page" };
    let title = &item.title;
    let button = Button::new((
        theme::icon(ui, Icon::Glyph("paperclip"), 14.).tint(theme::palette().accent),
        RichText::new(title)
            .size(13.)
            .color(theme::palette().accent),
    ))
    .gap(5.)
    .frame_when_inactive(false)
    .truncate();
    let available = !w.is_hidden(item.id);
    let row = ui
        .add_enabled(available, button)
        .accessible_name(format!("Attached {kind} {title}"))
        .on_disabled_hover_text(format!("Attached {kind} “{title}” is unavailable."))
        .on_hover_text(format!("Open attached {kind} “{title}”"));
    if available {
        if let Some(destination) = menu::page_shortcut(&row) {
            actions.push(embeds::Action::Shortcut(item.id, destination));
        } else if row.clicked() {
            actions.push(embeds::Action::Open(item.id));
        }
    }
}

fn including(ui: &mut Ui, width: f32, workspace: &Workspace, id: Id, excluded: &mut Option<Id>) {
    if *excluded == Some(id) {
        let button = Button::new((
            theme::icon(ui, Icon::Glyph("paperclip"), 14.),
            RichText::new("Include page").size(12.5),
        ))
        .frame_when_inactive(false)
        .truncate();
        if ui
            .add_sized([width.min(122.), 22.], button)
            .on_hover_text(format!("Include {}", workspace.item_name(id)))
            .clicked()
        {
            *excluded = None;
        }
        return;
    }
    let title = workspace.item_name(id);
    let label = format!("Including {title}");
    let remove = if theme::touch(ui.ctx()) { 30. } else { 21. };
    ui.allocate_ui_with_layout(
        vec2(width, remove),
        Layout::left_to_right(Align::Center),
        |ui| {
            // Keep the icon button from inheriting the taller Send button's
            // minimum height and pushing its centre below the attachment label.
            ui.spacing_mut().interact_size = vec2(remove, remove);
            ui.spacing_mut().button_padding = egui::Vec2::ZERO;
            ui.add(theme::icon(ui, Icon::Glyph("paperclip"), 14.).tint(theme::palette().muted));
            let item = Label::new(
                RichText::new(&label)
                    .size(12.5)
                    .color(theme::palette().muted),
            )
            .truncate()
            .selectable(false)
            .sense(egui::Sense::hover());
            let available = (ui.available_width() - remove - ui.spacing().item_spacing.x).max(1.);
            ui.allocate_ui_with_layout(
                vec2(available, remove),
                Layout::left_to_right(Align::Center),
                |ui| ui.add(item),
            )
            .inner
            .accessible_name(&label)
            .on_hover_ui(|ui| {
                let mut info = format!("Your next message includes the title and ID of “{title}”");
                if let Some(db) = parchment_core::widgets::actions::database_of(workspace, id) {
                    info.push_str(&format!(
                        " and its database “{}”",
                        workspace.item_name(db.id)
                    ));
                }
                ui.label(format!(
                    "{info}. The assistant can read the contents if needed."
                ));
            });
            let x =
                Button::image(theme::icon(ui, Icon::Glyph("x"), 13.)).frame_when_inactive(false);
            if ui
                .add_sized([remove, remove], x)
                .accessible_name("Remove page from context")
                .on_hover_text("Remove page from context")
                .clicked()
            {
                *excluded = Some(id);
            }
        },
    );
}

fn chat_sources(
    ui: &mut Ui,
    ids: &[Id],
    chats: &threads::Threads,
    busy: bool,
) -> Option<MessageAction> {
    let mut rows = ids
        .iter()
        .copied()
        .filter(|&id| Some(id) != chats.current())
        .filter_map(|id| Some((id, chats.title_of(id)?)))
        .peekable();
    rows.peek()?;
    ui.add_enabled_ui(!busy, |ui| {
        ui.spacing_mut().item_spacing.y = 1.;
        ui.label(
            RichText::new("Earlier chats")
                .font(bold(12.))
                .color(theme::palette().muted),
        );
        let height = if theme::touch(ui.ctx()) {
            dialog::TOUCH_SIZE
        } else {
            25.
        };
        let mut clicked = None;
        for (id, title) in rows {
            let row = Button::new((
                theme::icon(ui, Icon::MessageSquare, 15.).tint(theme::palette().muted),
                RichText::new(title).size(14.),
                egui::Atom::grow(),
            ))
            .frame_when_inactive(false)
            .gap(6.)
            .truncate();
            if ui
                .add_sized([ui.available_width(), height], row)
                .accessible_name(format!("Open chat {title}"))
                .on_hover_text(title)
                .clicked()
            {
                clicked = Some(MessageAction::OpenChat(id));
            }
        }
        clicked
    })
    .inner
}

fn message(
    ui: &mut Ui,
    line: &mut Line,
    change: Option<&edits::Change>,
    busy: bool,
    w: &Workspace,
    actions: &mut Vec<embeds::Action>,
    chats: &mut threads::Threads,
) -> Option<MessageAction> {
    let mut action = None;
    let interrupted = line.label == "Interrupted reply";
    if interrupted && line.content.is_none() {
        line.content = Some(embeds::Content::interrupted(&line.body));
    }
    let answer = line.label == "Parchment" || interrupted;
    let color = if line.error {
        theme::palette().danger
    } else if answer && !interrupted {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    let frame = if answer {
        Frame::NONE
    } else {
        Frame::new()
            .fill(theme::palette().control)
            .corner_radius(9)
            .inner_margin(10)
    };
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.;
        ui.horizontal(|ui| {
            ui.label(RichText::new(&line.label).font(bold(13.)).color(color));
            if let Some(item) = &line.attachment {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    sent_attachment(ui, item, w, actions);
                });
            } else if answer {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if tool(ui, Icon::Copy, "Copy Markdown", true) {
                        ui.ctx().copy_text(line.body.clone());
                    }
                });
            }
        });
        line.thumbnails.show(ui, &line.images, false);
        if let Some(content) = &mut line.content {
            content.show(ui, w, &line.body, actions, &mut chats.cards);
        } else {
            ui.add(Label::new(&line.body).wrap().selectable(true));
        }
        if answer && !line.chat_sources.is_empty() {
            action = chat_sources(ui, &line.chat_sources, chats, busy);
        }
        if let Some(change) = change {
            change.show_diff(ui);
            if change.reversal.is_none() {
                ui.weak("Reverted");
            } else if ui.add_enabled(!busy, Button::new("Revert")).clicked() {
                action = Some(MessageAction::Revert(change.id));
                ui.ctx().request_repaint();
            }
        }
    });
    action
}

impl Notebook {
    fn chat_visible(&self) -> bool {
        self.ai.open && self.ai_available()
    }

    pub(in crate::app) fn ai_dock(&mut self, ui: &mut Ui) {
        self.ai.docked = self.chat_visible()
            && !self.ai.floating
            && ui.ctx().content_rect().width() >= 800.
            && ui.available_width() >= 570.
            && !phone(ui.ctx());
        if !self.ai.docked {
            return;
        }
        let frame = Frame::new().inner_margin(12);
        egui::Panel::right("ai-chat-dock")
            .default_size((ui.available_width() - 278.).clamp(292., 392.))
            .size_range(292.0..=(ui.available_width() - 278.).clamp(292., 760.))
            .resizable(true)
            .frame(frame)
            .show(ui, |ui| self.chat_body(ui, frame.inner_margin));
    }

    pub(in crate::app) fn ai_float(&mut self, ctx: &egui::Context) {
        if !self.chat_visible()
            || self.ai.docked
            || self.ai.approval.is_some()
            || self.workspace_dialog.is_some()
            || self.search.is_some()
        {
            return;
        }
        let id = egui::Id::unique("parchment-ai-chat");
        let base = self.preferences.appearance.theme.ai_palette().paper;
        if phone(ctx) {
            let frame = dialog::adaptive_frame(ctx).fill(base);
            let modal = egui::Modal::new(id)
                .frame(frame)
                .backdrop_color(egui::Color32::from_black_alpha(152))
                .show(ctx, |ui| {
                    let available = dialog::adaptive_available(ctx);
                    ui.set_width(available.x.min(540.));
                    ui.set_height(available.y);
                    self.chat_body(ui, frame.inner_margin);
                });
            if modal.should_close() {
                self.ai.open = false;
            }
            return;
        }
        let screen = ctx.content_rect().shrink(10.);
        let chrome = dialog::frame().inner_margin(12).fill(base);
        let max = screen.size() - chrome.total_margin().sum();
        let size = max.min(vec2(420., 576.));
        egui::Window::new("Ask AI")
            .id(id)
            .frame(chrome)
            .title_bar(false)
            .collapsible(false)
            .movable(true)
            .resizable(true)
            .default_pos(screen.right_top() + vec2(-size.x - 30., 44.))
            .default_size(size)
            .min_size(max.min(vec2(290., 282.)))
            .max_size(max)
            .constrain_to(screen)
            .show(ctx, |ui| self.chat_body(ui, chrome.inner_margin));
    }

    fn chat_body(&mut self, ui: &mut Ui, inset: egui::Margin) {
        theme::ai_surface(ui, |ui| {
            theme::background(ui, ui.max_rect() + inset, theme::Region::Ai, |ui| {
                self.chat_panel(ui)
            });
        });
    }

    fn chat_panel(&mut self, ui: &mut Ui) {
        self.ai.threads.page_owner = None;
        let touch = theme::touch(ui.ctx());
        let busy = self.ai.job.is_some();
        let size = if touch { dialog::TOUCH_SIZE } else { 30. };
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        ui.spacing_mut().interact_size.y = size;
        if self.ai.show_changes || !self.ai_enabled() {
            self.ai_changes(ui, busy, size);
            return;
        }
        self.load_chats(ui.ctx());
        let listing = self.ai.threads.list.is_some();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), size),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                if tool(ui, Icon::X, "Close AI panel", true) {
                    self.ai.open = false;
                }
                if !phone(ui.ctx()) && ui.ctx().content_rect().width() >= 800. {
                    let (icon, label) = if self.ai.docked {
                        (Icon::Glyph("picture-in-picture-2"), "Detach chat")
                    } else {
                        (Icon::PanelRight, "Dock chat")
                    };
                    if tool(ui, icon, label, true) {
                        self.ai.floating = self.ai.docked;
                        if !self.ai.docked
                            && ui.ctx().content_rect().width() >= 800.
                            && self.sidebar_shown(ui.ctx())
                            && ui.ctx().content_rect().width() < 920.
                        {
                            self.sidebar_visible = Some(false);
                        }
                        self.ai.focus = true;
                    }
                }
                if tool(ui, Icon::Settings, "AI settings", true) {
                    self.show_settings(SettingsTab::Ai);
                }
                if tool(ui, Icon::Glyph("clipboard-clock"), "AI changes", true) {
                    self.ai.show_changes = true;
                    self.ai.threads.list = None;
                    self.ai.focus = false;
                }
                if tool(ui, Icon::Glyph("square-pen"), "New chat", !busy) {
                    self.new_chat(ui.ctx());
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    let (icon, name) = if listing {
                        (Icon::ArrowLeft, "Return to chat")
                    } else {
                        (Icon::Glyph("rotate-ccw-clock"), "Chat history")
                    };
                    if tool(ui, icon, name, true) {
                        self.ai.threads.toggle();
                        self.ai.focus = listing;
                    }
                    let title = if listing {
                        "Chats"
                    } else {
                        self.ai.threads.title()
                    };
                    ui.add(
                        Label::new(RichText::new(title).font(bold(15.)))
                            .truncate()
                            .selectable(false),
                    )
                    .on_hover_text(title);
                });
            },
        );
        ui.separator();
        if self.ai.threads.list.is_some() {
            self.chat_history(ui, busy);
            return;
        }
        self.conversation(ui, busy, size);
    }

    fn conversation(&mut self, ui: &mut Ui, busy: bool, size: f32) {
        if let Some((id, title)) = self.ai.threads.source_origin()
            && ui
                .add_enabled_ui(!busy, |ui| {
                    dialog::row(ui, Icon::ArrowLeft, &format!("Back to {title}"), false).clicked()
                })
                .inner
        {
            self.follow_chat_source(ui.ctx(), id);
        }
        let small = ui.available_height() < 320.;
        if let Some(error) = &self.ai.threads.save_error {
            ui.colored_label(
                theme::palette().danger,
                format!("Couldn’t save chat. {error}"),
            );
            if ui.button("Retry save").clicked() {
                self.persist_chat(busy);
            }
        }
        if self.ai.threads.other_provider {
            ui.add(Label::new(RichText::new("Sending a message will share this conversation with your current provider.").color(theme::palette().muted)).wrap());
        }
        theme::shade_rows(ui, ui.max_rect().top());
        let bounds = ui.available_rect_before_wrap();
        let attached = self.chat_context_id();
        if attached != self.ai.excluded_page {
            self.ai.excluded_page = None;
        }
        if !busy {
            self.receive_chat_images(ui);
        }
        let compose_height = if small {
            if attached.is_some() { 99. } else { 66. }
        } else if self.preferences.ai.chatgpt {
            size + 72.
        } else {
            size + 98.
        };
        let compose_height = compose_height + self.ai.photos.height();
        let mut body = bounds;
        body.max.y = (bounds.bottom() - compose_height - 6.).max(body.top() + 10.);
        let mut messages = ui.new_child(UiBuilder::new().id_salt("transcript").max_rect(body));
        messages.shrink_clip_rect(body);
        self.messages(&mut messages, busy);
        let bottom = Rect::from_min_max(
            egui::pos2(bounds.left(), body.bottom() + 6.),
            bounds.right_bottom(),
        );
        let mut composer = ui.new_child(UiBuilder::new().id_salt("composer").max_rect(bottom));
        self.composer(&mut composer, busy, small, attached);
        ui.advance_cursor_after_rect(bounds);
    }

    fn messages(&mut self, ui: &mut Ui, busy: bool) {
        let page = match self.route() {
            Route::Page(id) | Route::Record { page: id, .. } if !self.workspace.is_hidden(id) => {
                Some(id)
            }
            _ => None,
        };
        let mut retry = false;
        let mut source = None;
        ScrollArea::vertical()
            .id_salt(("ai-messages", self.ai.threads.current()))
            .min_scrolled_height(10.)
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                ui.spacing_mut().item_spacing.y = 10.;
                if self.ai.log.is_empty() && !busy {
                    ui.add_space(8.);
                    ui.label(RichText::new("What can I help with?").font(bold(17.)));
                    let hint = "Ask about your notes or earlier chats, organize records or edit a page. Review and revert edits in AI changes.";
                    ui.add(Label::new(RichText::new(hint).color(theme::palette().muted)).wrap());
                    if let Some(id) = page
                        && dialog::row(ui, Icon::Glyph("text-quote"), "Summarize this page", false).clicked() {
                        self.summarize(ui.ctx(), id);
                    }
                }
                let ai = &mut self.ai;
                let tail = ai.transcript.show(ui, viewport, ai.log.len(), |ui, i| {
                    let line = &mut ai.log[i];
                    let change = line.change.and_then(|id| ai.changes.iter().find(|c| c.id == id));
                    match message(ui, line, change, busy, &self.workspace, &mut ai.actions, &mut ai.threads) {
                        Some(MessageAction::Revert(id)) => ai.pending_revert = Some(id),
                        Some(MessageAction::OpenChat(id)) => source = Some(id),
                        None => {}
                    }
                });
                if tail {
                    let y = ui.cursor().top();
                    if busy {
                        self.streaming_reply(ui);
                    } else if self.ai.failed.is_some() && ui.button("Try again").clicked() {
                        retry = true;
                    }
                    self.ai.transcript.trailing = ui.cursor().top() - y;
                }
                // The transcript needs contrast across its full width. The
                // opaque composer below it already has its own background.
                theme::shade_rows(ui, ui.max_rect().top());
            });
        if !self.ai.actions.is_empty() {
            ui.ctx().request_repaint();
        }
        if let Some(id) = source {
            self.follow_chat_source(ui.ctx(), id);
        }
        if retry && let Some(target) = self.ai.failed.take() {
            enqueue(ui.ctx(), target);
        }
    }

    fn streaming_reply(&mut self, ui: &mut Ui) {
        let partial = &self.ai.partial;
        if partial.is_empty() {
            let status = if self.ai.usage.is_some_and(|s| s.compacting) {
                "Compacting context…"
            } else {
                &self.ai.status
            };
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(15.));
                ui.add(Label::new(RichText::new(status).color(theme::palette().muted)).truncate());
            });
            return;
        }
        // Keep the text in place when the spinner becomes the copy action.
        Frame::NONE.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Parchment")
                        .font(bold(13.))
                        .color(theme::palette().accent),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space((ui.spacing().interact_size.y - 15.) / 2.);
                    ui.add(
                        egui::Spinner::new()
                            .size(15.)
                            .color(theme::palette().accent),
                    );
                });
            });
            if partial.len() > 64 * 1024 {
                ui.add(Label::new(partial).wrap().selectable(true));
            } else {
                let preview = self
                    .ai
                    .preview
                    .get_or_insert_with(|| markdown::streaming::parse(partial));
                markdown::show(
                    ui,
                    preview,
                    &self.workspace,
                    &mut self.ai.actions,
                    &mut |ui, _, _| {
                        ui.weak("Preparing preview…");
                    },
                );
            }
        });
    }

    fn ai_changes(&mut self, ui: &mut Ui, busy: bool, size: f32) {
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), size),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                // With only MCP enabled, there is no chat to return to.
                let chat = self.ai_enabled();
                let label = if chat {
                    "Back to chat"
                } else {
                    "Close AI panel"
                };
                if tool(ui, Icon::ArrowLeft, label, true) {
                    self.ai.show_changes = false;
                    if !chat {
                        self.ai.open = false;
                    }
                    self.ai.focus = chat;
                }
                ui.add(theme::icon(ui, Icon::Glyph("sparkles"), 19.).tint(theme::palette().muted));
                ui.label(RichText::new("AI changes").font(bold(15.)));
            },
        );
        ui.separator();
        theme::shade_rows(ui, ui.max_rect().top());
        ScrollArea::vertical()
            .id_salt("ai-changes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.ai.changes.is_empty() {
                    ui.weak("Changes made by chat and MCP will appear here.");
                }
                for change in &self.ai.changes {
                    ui.push_id(change.id, |ui| {
                        Frame::new()
                            .fill(theme::palette().control)
                            .corner_radius(9)
                            .inner_margin(10)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    Label::new(RichText::new(&change.label).font(bold(14.))).wrap(),
                                );
                                ui.horizontal(|ui| {
                                    if change.reversal.is_some() {
                                        if ui.add_enabled(!busy, Button::new("Revert")).clicked() {
                                            self.ai.pending_revert = Some(change.id);
                                            ui.ctx().request_repaint();
                                        }
                                    } else {
                                        ui.weak("Reverted");
                                    }
                                });
                                change.show_diff(ui);
                                ui.collapsing("Details", |ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(&change.details).monospace().size(12.5),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                    });
                }
                theme::shade_rows(ui, ui.max_rect().top());
            });
    }

    fn provider_label(&self, ui: &mut Ui) {
        let model = self.preferences.ai.model.trim();
        let name = if model.is_empty() {
            "OpenAI compatible"
        } else {
            model
        };
        let label = ui.add_sized(
            [ui.available_width(), 20.],
            Label::new(RichText::new(name).size(12.5).color(theme::palette().muted)).truncate(),
        );
        theme::shade_rect(ui, label.rect);
    }

    fn message_field(&mut self, ui: &mut Ui, busy: bool, width: f32, focus: bool) -> bool {
        ScrollArea::vertical()
            .id_salt("draft-scroll")
            .max_width(width)
            .max_height(43.)
            .min_scrolled_height(36.)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.ai
                    .mentions
                    .field(ui, &self.workspace, &mut self.ai.draft, busy, focus)
            })
            .inner
    }

    fn composer(&mut self, ui: &mut Ui, busy: bool, small: bool, attached: Option<Id>) {
        let focus = self.ai.focus && !busy;
        if focus {
            self.ai.focus = false;
        }
        let mut send = false;
        if !small && !self.preferences.ai.chatgpt {
            self.provider_label(ui);
        }
        let editor = Frame::new()
            .fill(theme::palette().paper)
            .stroke(egui::Stroke::new(1., theme::palette().line))
            .corner_radius(10)
            .inner_margin(egui::Margin {
                left: 12,
                top: 12,
                right: 10,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(4., photos::ROW_GAP);
                self.ai.photos.show(ui);
                if !small {
                    send = self.message_field(ui, busy, ui.available_width(), focus);
                }
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 82.).max(40.);
                    if small {
                        send = self.message_field(ui, busy, width, focus);
                    } else if let Some(id) = attached {
                        including(ui, width, &self.workspace, id, &mut self.ai.excluded_page);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if busy {
                            if ui.button("Stop").clicked() {
                                self.stop_ai_job(ui.ctx());
                            }
                        } else {
                            send |= ui
                                .add_enabled(
                                    self.ai.photos.can_send(&self.ai.draft),
                                    Button::new((
                                        theme::icon(ui, Icon::ArrowUp, 16.)
                                            .tint(theme::palette().on_primary),
                                        RichText::new("Send").color(theme::palette().on_primary),
                                    ))
                                    .fill(theme::palette().primary)
                                    .gap(5.),
                                )
                                .accessible_name("Send")
                                .clicked();
                        }
                    });
                });
                if small && let Some(id) = attached {
                    including(
                        ui,
                        ui.available_width(),
                        &self.workspace,
                        id,
                        &mut self.ai.excluded_page,
                    );
                }
            });
        if !busy {
            self.chat_image_drop(ui, &editor.response);
            self.ai
                .mentions
                .drop_target(ui, &editor.response, &self.workspace, &mut self.ai.draft);
        }
        if send && !busy && self.ai.photos.can_send(&self.ai.draft) {
            let question = self.ai.mentions.expand(&self.ai.draft);
            self.ai.mentions.clear(ui.ctx(), &mut self.ai.draft);
            let page = attached.filter(|id| self.ai.excluded_page != Some(*id));
            let images = self.ai.photos.take();
            enqueue(
                ui.ctx(),
                Target::Chat(question.trim().to_owned(), page, images),
            );
            self.ai.focus = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, RawInput, pos2};

    #[test]
    fn inspector_in_an_inactive_pane_switches_chat_to_its_record() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut app = Notebook::open(&directory.path().join("split.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        enable_for_test(&ctx);
        app.preferences.ai.device.enabled.insert(app.ai.key.clone());
        let mut db = Collection::new("Orders");
        let page = db.add_record(&mut app.workspace.pages, "Order A");
        let collection = db.id;
        app.workspace.collections.insert(collection, db);
        let first = app.tabs.active;
        app.open_beside(Route::Record { collection, page });
        app.tabs.activate(first);
        app.open_ai(&ctx);
        let frame = |app: &mut Notebook, events| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2100., 820.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.ai_dock(ui);
                    app.panes(ui);
                },
            );
            let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
            let buttons: Vec<_> = nodes
                .iter()
                .filter(|(_, n)| n.label() == Some("Open AI chat panel"))
                .filter_map(|(_, n)| n.bounds())
                .map(|b| pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))
                .collect();
            out.drop_without_applying_deltas();
            buttons
        };
        frame(&mut app, vec![]);
        let buttons = frame(&mut app, vec![]);
        assert_eq!(buttons.len(), 2, "database toolbar and record inspector");
        let pos = buttons
            .into_iter()
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap();
        for open in [true, false] {
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            button: egui::PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(app.ai.open, open);
            assert_eq!(app.chat_context_id(), Some(page));
        }
        Ok(())
    }

    #[test]
    fn ai_chat_preserves_draft_across_layouts_and_only_sends_on_submit() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut app = Notebook::open(&directory.path().join("chat.sqlite3"), None, false)?;
        app.preferences.ai.device.enabled.insert(app.ai.key.clone());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        enable_for_test(&ctx);
        let desktop = vec2(1280., 800.);
        let frame = |app: &mut Notebook, size, events| {
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if !app.ai.open && !phone(ui.ctx()) {
                        egui::Panel::left("chat-test-sidebar")
                            .exact_size(220.)
                            .show(ui, |ui| app.ai_navigation(ui));
                    }
                    app.ai_dock(ui);
                    if app.route() == Route::Chats {
                        app.ai_chat_page(ui);
                    }
                    app.ai_float(ui.ctx());
                },
            );
            let labels = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let b = node.bounds()?;
                    Some((
                        node.label().or_else(|| node.value())?.to_owned(),
                        Rect::from_min_max(
                            pos2(b.x0 as f32, b.y0 as f32),
                            pos2(b.x1 as f32, b.y1 as f32),
                        ),
                    ))
                })
                .collect::<HashMap<_, _>>();
            out.drop_without_applying_deltas();
            labels
        };
        let settle = |app: &mut Notebook, size| {
            frame(app, size, vec![]);
            frame(app, size, vec![]);
            frame(app, size, vec![])
        };
        let click = |app: &mut Notebook, size, label: &str| {
            let rects = settle(app, size);
            let pos = rects[label].center();
            for pressed in [true, false] {
                frame(
                    app,
                    size,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            button: egui::PointerButton::Primary,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let check_changes = |app: &mut Notebook, size| {
            let draft = app.ai.draft.clone();
            click(app, size, "AI changes");
            assert!(app.ai.show_changes);
            let controls = settle(app, size);
            assert!(controls["Back to chat"].right() < controls["AI changes"].left());
            for name in [
                "Chat history",
                "New chat",
                "Back to chats",
                "Open in side panel",
                "AI settings",
                "Dock chat",
                "Detach chat",
                "Close AI panel",
                "Message",
            ] {
                assert!(!controls.contains_key(name), "{name} visible in AI changes");
            }
            click(app, size, "Back to chat");
            assert!(!app.ai.show_changes);
            assert!(settle(app, size).contains_key("Message"));
            assert_eq!(app.ai.draft, draft);
        };
        let first = app.workspace.add_page("Shopping", None);
        app.navigate(Route::Page(first));
        let previous = app.route();
        click(&mut app, desktop, "AI chat");
        assert_eq!(app.route(), Route::Chats);
        assert!(!app.ai.open);
        for size in [vec2(320., 568.), vec2(736., 300.), desktop] {
            let controls = settle(&mut app, size);
            assert!(!controls.contains_key("Message"));
            for name in ["New chat", "Search chats"] {
                assert!(Rect::from_min_size(Pos2::ZERO, size).contains_rect(controls[name]));
            }
        }
        click(&mut app, desktop, "New chat");
        assert!(app.chat_in_page());
        frame(&mut app, desktop, vec![Event::Text("Find markets".into())]);
        assert_eq!(app.ai.draft, "Find markets");
        assert!(app.ai_composing(&ctx));
        check_changes(&mut app, desktop);
        for size in [vec2(320., 568.), vec2(736., 300.), desktop] {
            let controls = settle(&mut app, size);
            assert!(!controls.keys().any(|name| name.starts_with("Including ")));
            for name in ["Back to chats", "Open in side panel", "Message", "Send"] {
                let bounds = controls[name];
                assert!(
                    Rect::from_min_size(Pos2::ZERO, size).contains_rect(bounds),
                    "{name} {bounds:?} in {size:?}"
                );
            }
        }
        click(&mut app, desktop, "Back to chats");
        assert!(!app.chat_in_page() && !app.ai.open);
        settle(&mut app, desktop);
        assert!(app.ai_composing(&ctx));
        click(&mut app, desktop, "New chat");
        assert_eq!(app.ai.draft, "Find markets");
        click(&mut app, desktop, "Open in side panel");
        assert_eq!(app.route(), previous);
        assert!(app.ai.open);
        assert!(settle(&mut app, desktop).contains_key("Including Shopping"));
        click(&mut app, desktop, "Detach chat");
        assert!(app.ai.floating);
        check_changes(&mut app, desktop);
        let second = app.workspace.add_page("Local markets", None);
        app.navigate(Route::Page(second));
        let controls = settle(&mut app, desktop);
        assert!(controls.contains_key("Including Local markets"));
        assert!(!controls.contains_key("Including Shopping"));
        app.workspace.pages.get_mut(&second).unwrap().title = "Weekend markets 🌽".repeat(12);
        let reference = format!("Including {}", app.workspace.item_name(second));
        app.ai.usage = Some(context::Stats {
            used: 250,
            limit: 1000,
            ..Default::default()
        });
        click(&mut app, desktop, "Dock chat");
        assert!(!app.ai.floating);
        for size in [vec2(320., 568.), vec2(736., 300.), desktop] {
            let controls = settle(&mut app, size);
            let included = controls[&reference];
            let remove = controls["Remove page from context"];
            assert!(
                (included.center().y - remove.center().y).abs() <= 1.,
                "label {included:?}, remove button {remove:?} at {size:?}"
            );
            assert!(Rect::from_min_size(Pos2::ZERO, size).contains_rect(included));
            assert!(!included.intersects(controls["Send"]));
            assert!(!controls.keys().any(|name| name.starts_with("Context ")));
            assert!(!controls.contains_key("Clear chat"));
            assert!(!controls.contains_key("Mention a page, database or block"));
            for name in [
                "Close AI panel",
                "AI changes",
                "Message",
                "Send",
                "Chat history",
                "New chat",
            ] {
                let bounds = controls[name];
                assert!(
                    Rect::from_min_size(Pos2::ZERO, size).contains_rect(bounds),
                    "{name} {bounds:?} in {size:?}"
                );
            }
            click(&mut app, size, "Chat history");
            assert!(app.ai.threads.list.is_some());
            if size == desktop {
                frame(&mut app, size, vec![Event::Text("w".into())]);
                assert!(app.ai_composing(&ctx));
                assert_eq!(app.ai.threads.search_text(), "w");
            }
            click(&mut app, size, "Return to chat");
            assert!(app.ai.threads.list.is_none());
            check_changes(&mut app, size);
        }
        assert!(with_bus(&ctx, |b| b.pending.is_empty()));
        assert_eq!(app.ai.draft, "Find markets");
        click(&mut app, desktop, "Send");
        assert!(app.ai.draft.is_empty());
        assert!(
            matches!(with_bus(&ctx,|b|b.pending.pop_front()),Some(Target::Chat(q, Some(id), _)) if q=="Find markets" && id == second)
        );
        let enter = |modifiers| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        frame(
            &mut app,
            desktop,
            vec![
                Event::Text("First".into()),
                enter(Modifiers::SHIFT),
                Event::Text("Second".into()),
            ],
        );
        assert_eq!(app.ai.draft, "First\nSecond");
        assert!(with_bus(&ctx, |b| b.pending.is_empty()));
        frame(&mut app, desktop, vec![enter(Modifiers::NONE)]);
        assert!(
            matches!(with_bus(&ctx,|b|b.pending.pop_front()),Some(Target::Chat(q, ..)) if q=="First\nSecond")
        );

        click(&mut app, desktop, "Remove page from context");
        let without_context = settle(&mut app, desktop);
        assert!(without_context.contains_key("Include page"));
        assert!(!without_context.contains_key(&reference));
        click(&mut app, desktop, "Message");
        let before = settle(&mut app, desktop);
        let paste = egui::ColorImage::filled([300, 400], egui::Color32::RED);
        let pending = frame(&mut app, desktop, vec![Event::PasteImage(Arc::new(paste))]);
        for control in ["Message", "Send", "Include page"] {
            assert_eq!(before[control], pending[control], "pending {control}");
        }
        let ready = |app: &mut Notebook| -> Result<()> {
            let until = Instant::now() + Duration::from_secs(5);
            while !app.ai.photos.can_send("") {
                ensure!(Instant::now() < until, "Timed out preparing image");
                frame(app, desktop, vec![]);
                thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        };
        ready(&mut app)?;
        let controls = settle(&mut app, desktop);
        assert!(!controls["Remove image 1"].intersects(controls["Message"]));
        for control in ["Message", "Send", "Include page"] {
            assert_eq!(before[control], controls[control], "attached {control}");
        }
        let wait_for_preview = |app: &mut Notebook, size| -> Result<()> {
            let until = Instant::now() + Duration::from_secs(5);
            while !frame(app, size, vec![]).contains_key("Preview image 1") {
                ensure!(Instant::now() < until, "Timed out preparing thumbnail");
                thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        };
        for size in [vec2(320., 568.), desktop] {
            wait_for_preview(&mut app, size)?;
            click(&mut app, size, "Preview image 1");
            assert!(settle(&mut app, size).contains_key("Close preview"));
            frame(
                &mut app,
                size,
                vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
            let closed = settle(&mut app, size);
            assert!(app.ai.open && !closed.contains_key("Close preview"));
            assert!(closed.contains_key("Remove image 1"));
            assert!(with_bus(&ctx, |b| b.pending.is_empty()));
        }
        let file = directory.path().join("drop.png");
        std::fs::write(&file, theme::WINDOW_ICON)?;
        app.file_drag = Some((Some(controls["Message"].center()), vec![file]));
        frame(&mut app, desktop, vec![]);
        assert!(app.file_drag.is_none());
        ready(&mut app)?;
        assert!(settle(&mut app, desktop).contains_key("Remove image 2"));
        click(&mut app, desktop, "Remove image 1");
        assert!(app.ai.photos.can_send(""));
        assert!(!settle(&mut app, desktop).contains_key("Remove image 2"));
        click(&mut app, desktop, "Send");
        let Some(Target::Chat(text, page, images)) = with_bus(&ctx, |b| b.pending.pop_front())
        else {
            bail!("No image request was queued");
        };
        assert!(text.is_empty() && page.is_none());
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with("data:image/png;base64,"));
        assert!(app.ai.photos.is_empty());
        app.rich_line("You", "Picture", None, &images, vec![], vec![]);
        wait_for_preview(&mut app, desktop)?;
        click(&mut app, desktop, "Preview image 1");
        let opened = settle(&mut app, desktop);
        assert!(opened.contains_key("Close preview"));
        assert!(!opened.contains_key("Remove image 1"));
        click(&mut app, desktop, "Close preview");
        assert!(!settle(&mut app, desktop).contains_key("Close preview"));
        app.ai.log.clear();
        click(&mut app, desktop, "Include page");
        assert!(settle(&mut app, desktop).contains_key(&reference));

        // A citation opens a saved thread on the same surface. Its return
        // action restores the original draft, including after reloading.
        app.ai.line("You", "Market list", false);
        app.persist_chat(false);
        let source = app.ai.threads.current().unwrap();
        app.new_chat(&ctx);
        app.ai.line("You", "Weekend plans", false);
        app.ai.line("Parchment", "Visit the market.", false);
        app.ai.log.last_mut().unwrap().chat_sources = vec![Id::new_v4(), source];
        app.persist_chat(false);
        let origin = app.ai.threads.current().unwrap();
        app.ai.draft = "What time?".into();
        for full in [false, true] {
            if full {
                app.show_chats_page(&ctx);
                app.show_conversation();
            }
            click(&mut app, desktop, "Open chat Market list");
            assert_eq!(app.ai.threads.current(), Some(source));
            assert_eq!(app.chat_in_page(), full);
            assert!(app.ai.draft.is_empty());
            click(&mut app, desktop, "Back to Weekend plans");
            assert_eq!(app.ai.threads.current(), Some(origin));
            assert_eq!(app.ai.draft, "What time?");
            assert!(app.ai.threads.source_origin().is_none());
        }
        assert!(with_bus(&ctx, |b| b.pending.is_empty()));
        click(&mut app, desktop, "Open in side panel");
        app.preferences.ai.device.enabled.clear();
        app.preferences.ai.device.local.insert(app.ai.key.clone());
        let controls = settle(&mut app, desktop);
        assert!(controls.contains_key("Close AI panel"));
        assert!(!controls.contains_key("Send"));
        click(&mut app, desktop, "Close AI panel");
        assert!(!app.ai.open);
        Ok(())
    }
}
