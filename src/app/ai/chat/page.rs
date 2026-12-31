//! The library is a normal tab destination. Opening a thread moves the
//! workspace's live conversation into that tab until it is docked again.
use super::*;

impl Notebook {
    pub(in crate::app) fn chat_in_page(&self) -> bool {
        !self.ai.open
            && self.route() == Route::Chats
            && self.ai.threads.page_owner == Some(self.tabs.current().id)
    }

    pub(in crate::app::ai) fn show_conversation(&mut self) {
        self.ai.open = false;
        self.ai.show_changes = false;
        self.ai.threads.list = None;
        self.ai.threads.page_owner = Some(self.tabs.current().id);
        self.ai.focus = true;
    }

    pub(in crate::app) fn ai_chat_page(&mut self, ui: &mut Ui) {
        let bounds = ui.available_rect_before_wrap();
        let compact = bounds.width() < 480. || bounds.height() < 340.;
        let bounds = bounds.shrink(if compact { 10. } else { 22. });
        let width = bounds.width().min(760.);
        let rect = Rect::from_center_size(bounds.center(), vec2(width, bounds.height()));
        let mut page = ui.new_child(UiBuilder::new().id_salt("chat-page").max_rect(rect));
        page.shrink_clip_rect(bounds.expand(3.));
        page.spacing_mut().item_spacing = vec2(6., if compact { 6. } else { 10. });
        let size = if theme::touch(ui.ctx()) {
            dialog::TOUCH_SIZE
        } else {
            32.
        };
        page.spacing_mut().interact_size.y = size;
        if !self.ai_enabled() {
            page.heading("AI chat");
            page.weak("Enable AI for this workspace to access your chats.");
            if page.button("AI settings").clicked() {
                self.show_settings(SettingsTab::Ai);
            }
            theme::shade_rows(&page, page.max_rect().top());
            return;
        }
        let busy = self.ai.job.is_some();
        if self.chat_in_page() {
            self.conversation_page(&mut page, busy, size);
        } else {
            self.library_page(&mut page, busy);
        }
    }

    fn library_page(&mut self, ui: &mut Ui, busy: bool) {
        // Browsing the index must not open any transcript implicitly.
        if let Err(e) = self.load_chat_titles() {
            ui.colored_label(theme::palette().danger, format!("Couldn’t load chats. {e}"));
            theme::shade_rows(ui, ui.max_rect().top());
            return;
        }
        let narrow = ui.available_width() < 320.;
        let mut new = false;
        ui.horizontal(|ui| {
            ui.heading("AI chat");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                new = ui
                    .add_enabled(
                        !busy,
                        Button::new((
                            theme::icon(ui, Icon::Glyph("square-pen"), 16.)
                                .tint(theme::palette().on_primary),
                            RichText::new("New chat").color(theme::palette().on_primary),
                        ))
                        .gap(6.)
                        .fill(theme::palette().primary),
                    )
                    .accessible_name("New chat")
                    .clicked();
                if !narrow && tool(ui, Icon::Settings, "AI settings", true) {
                    self.show_settings(SettingsTab::Ai);
                }
            });
        });
        if new {
            self.new_chat(ui.ctx());
            self.show_conversation();
            return;
        }
        self.chat_library(ui, busy);
    }

    fn conversation_page(&mut self, ui: &mut Ui, busy: bool, size: f32) {
        if self.ai.show_changes {
            self.ai_changes(ui, busy, size);
            return;
        }
        let narrow = ui.available_width() < 350.;
        let mut back = false;
        let mut dock = false;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), size),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                dock = tool(ui, Icon::PanelRight, "Open in side panel", true);
                if !narrow && tool(ui, Icon::Glyph("square-pen"), "New chat", !busy) {
                    self.new_chat(ui.ctx());
                }
                if tool(ui, Icon::Glyph("clipboard-clock"), "AI changes", true) {
                    self.ai.show_changes = true;
                    self.ai.focus = false;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    back = tool(ui, Icon::ArrowLeft, "Back to chats", true);
                    let title = if self.ai.threads.current().is_none() {
                        "New chat"
                    } else {
                        self.ai.threads.title()
                    };
                    ui.add(
                        Label::new(RichText::new(title).font(bold(17.)))
                            .truncate()
                            .selectable(false),
                    )
                    .on_hover_text(title);
                });
            },
        );
        if back || dock {
            self.ai.threads.page_owner = None;
            self.ai.show_changes = false;
            if dock {
                self.back_or_forward(false);
                self.ai.floating = false;
                self.open_ai(ui.ctx());
            } else {
                self.refocus_chat_library();
            }
            ui.ctx().request_repaint();
            return;
        }
        ui.separator();
        self.conversation(ui, busy, size);
    }
}
