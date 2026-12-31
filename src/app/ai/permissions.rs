use super::*;
use egui::{Label, Modal, ScrollArea, vec2};

mod details;
#[cfg(test)]
mod tests;

impl Notebook {
    pub(in crate::app) fn ai_available(&self) -> bool {
        self.ai_enabled() || self.mcp_enabled() || !self.ai.changes.is_empty()
    }

    pub(in crate::app) fn open_ai(&mut self, ctx: &egui::Context) {
        self.mobile_sheet = None;
        self.ai.open();
        self.ai.show_changes = !self.ai_enabled();
        ctx.request_repaint();
    }

    pub(in crate::app) fn show_chats_page(&mut self, ctx: &egui::Context) {
        self.ai.open = false;
        self.ai.show_changes = false;
        self.reset_chat_page();
        self.navigate(Route::Chats);
        ctx.request_repaint();
    }

    pub(in crate::app) fn has_chat_panel_button(&self) -> bool {
        self.ai_enabled()
            && matches!(
                self.route(),
                Route::Page(_) | Route::Record { .. } | Route::Collection(_)
            )
    }

    pub(in crate::app) fn chat_panel_button(&mut self, ui: &mut Ui) {
        if !self.has_chat_panel_button() {
            return;
        }
        let active = self.ai.open
            && self.tabs.current().id == self.tabs.active_on_press.unwrap_or(self.tabs.active);
        let label = if active {
            "Close AI chat panel"
        } else {
            "Open AI chat panel"
        };
        let button = chrome_button(ui, Icon::Glyph("sparkles")).selected(active);
        if ui
            .add(button)
            .accessible_name(label)
            .on_hover_text(label)
            .clicked()
        {
            if active {
                self.ai.open = false;
            } else {
                self.open_ai(ui.ctx());
            }
        }
    }

    pub(in crate::app) fn ai_navigation(&mut self, ui: &mut Ui) {
        if !self.ai_available() {
            return;
        }
        let title = if self.ai_enabled() {
            "AI chat"
        } else {
            "AI changes"
        };
        let row = nav_button(
            ui,
            title,
            theme::icon(ui, Icon::Glyph("sparkles"), 17.).tint(theme::palette().glyph),
            if self.ai_enabled() {
                self.route() == Route::Chats
            } else {
                self.ai.open
            },
            None,
        );
        if ui.add(row).accessible_name(title).clicked() {
            if self.ai_enabled() {
                self.show_chats_page(ui.ctx());
            } else {
                self.open_ai(ui.ctx());
            }
        }
    }

    pub(in crate::app) fn ai_page_menu(&mut self, ui: &mut Ui, page: Id) {
        if !self.ai_enabled() {
            return;
        }
        if menu::action(ui, Icon::Glyph("sparkles"), "Summarize page").clicked() {
            self.mobile_sheet = None;
            self.summarize(ui.ctx(), page);
            ui.close();
        }
        if self.workspace.library.ai_prompt.is_none()
            && !self
                .workspace
                .collections
                .values()
                .any(|db| db.records.contains_key(&page))
            && menu::action(ui, Icon::Glyph("brain-circuit"), "Use as AI system prompt")
                .on_hover_text("Include this page in every AI request for this workspace.")
                .clicked()
        {
            self.workspace.library.ai_prompt = Some(page);
            ui.close();
        }
    }

    pub(in crate::app) fn ai_permissions(&mut self, ctx: &egui::Context) {
        if self.ai.welcome {
            let response = Modal::new(egui::Id::unique("chatgpt-welcome"))
                .frame(dialog::adaptive_frame(ctx))
                .show(ctx, |ui| {
                    dialog::adaptive_form_style(ui);
                    ui.set_width(dialog::adaptive_available(ctx).x.clamp(165., 395.));
                    ui.label(RichText::new("ChatGPT connected").font(bold(18.)));
                    ui.label(
                        "Eligible AI requests use your ChatGPT plan or credit balance. \
                              You can review usage and set limits in ChatGPT settings.",
                    );
                    config::usage(ui);
                    dialog::primary(ui, "Got it").clicked()
                });
            if response.inner || response.should_close() {
                self.preferences.ai.welcomed = true;
                self.ai.welcome = false;
            }
            return;
        }
        let Some(request) = &self.ai.approval else {
            return;
        };
        let details = details::Details::from_request(request);
        let (title, warning) = match request.name.as_str() {
            "search_chats" => (
                "Share matches from another provider?",
                "The following conversations used a different AI provider. Allow your current provider to see their titles and matching excerpts for this search?",
            ),
            "read_chat" => (
                "Share messages from another provider?",
                "This conversation used a different AI provider. Allow your current provider to read the requested messages?",
            ),
            "bash" => (
                "Run this Bash command?",
                "This runs as you in your home directory. It can read or change files and access the network. Parchment cannot revert shell commands.",
            ),
            "web_search" => ("Search the web?", "Send this search to DuckDuckGo."),
            "browse" => (
                "Open this web page?",
                "Request the page shown below and read its text.",
            ),
            _ => return,
        };
        let screen = dialog::adaptive_available(ctx);
        let modal = Modal::new(egui::Id::unique(("ai-tool-permission", &request.name)))
            .frame(dialog::adaptive_frame(ctx))
            .show(ctx, |ui| {
                dialog::adaptive_form_style(ui);
                ui.set_width(screen.x.clamp(160., 500.));
                let top = ui.cursor().top();
                ui.label(RichText::new(title).font(bold(18.)));
                let footer =
                    ui.spacing().interact_size.y.max(34.) + 3. * ui.spacing().item_spacing.y + 10.;
                ScrollArea::vertical()
                    .id_salt("requested-action")
                    .min_scrolled_height(0.)
                    .max_height((screen.y - (ui.cursor().top() - top) - footer).max(40.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label(warning);
                        if request.name == "bash"
                            && let Some(home) = env::var_os("HOME")
                        {
                            let path = RichText::new(details::visible(&home.to_string_lossy()))
                                .color(theme::palette().muted);
                            ui.add(Label::new(path).wrap());
                        }
                        egui::Frame::new()
                            .fill(theme::palette().paper)
                            .corner_radius(8)
                            .inner_margin(14)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                match &details {
                                    Ok(details) => details.show(ui),
                                    Err(error) => {
                                        ui.colored_label(
                                            theme::palette().danger,
                                            error.to_string(),
                                        );
                                    }
                                }
                            });
                        let hint = "Output is shared with your AI provider. \
                                    This permission applies once.";
                        ui.label(RichText::new(hint).size(13.).color(theme::palette().muted));
                    });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(Button::new("Deny").min_size(vec2(78., 34.)))
                        .clicked()
                    {
                        return Some(false);
                    }
                    if ui
                        .add_enabled_ui(details.is_ok(), |ui| dialog::primary(ui, "Allow once"))
                        .inner
                        .clicked()
                    {
                        return Some(true);
                    }
                    None
                })
                .inner
            });
        if let Some(allowed) = modal
            .inner
            .or_else(|| modal.should_close().then_some(false))
        {
            let request = self.ai.approval.take().unwrap();
            self.ai.line(
                if allowed { "Allowed once" } else { "Denied" },
                details
                    .map(|data| data.summary())
                    .unwrap_or_else(|e| e.to_string()),
                false,
            );
            let _ = request.decision.send(allowed);
            self.ai.status = "Thinking…".into();
            ctx.request_repaint();
        }
    }
}
