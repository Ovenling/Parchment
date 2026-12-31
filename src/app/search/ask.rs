//! A separate plain-text editor preserves the ordinary search's query,
//! completion, filters and preview. Typing never contacts a provider.
use super::*;

pub(super) enum Choice {
    Back,
    Close,
    Submit,
}

fn field() -> egui::Id {
    entry().with("question")
}

impl Search {
    pub(super) fn ask(&mut self, ctx: &egui::Context) {
        self.completion.reset();
        self.question = Some(self.query.clone());
        egui::Popup::close_all(ctx);
        egui::text_edit::TextEditState::default().store(ctx, field());
        ctx.memory_mut(|m| m.request_focus(field()));
        ctx.request_repaint();
    }
}

pub(super) fn panel(ui: &mut Ui, text: &mut String) -> Option<Choice> {
    let mut choice = None;
    let touch = theme::touch(ui.ctx());
    let height = if touch { dialog::TOUCH_SIZE } else { 32. };
    let margin = if touch { 10 } else { 16 };
    let tall = ui.available_height() >= 204.;
    Frame::new()
        .inner_margin(egui::Margin::symmetric(margin, if tall { 10 } else { 6 }))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(7., if tall { 9. } else { 4. });
            ui.spacing_mut().interact_size.y = height;
            ui.horizontal(|ui| {
                if ui
                    .add(
                        Button::new((
                            theme::icon(ui, Icon::ArrowLeft, 16.).tint(theme::palette().muted),
                            RichText::new("Search")
                                .size(14.)
                                .color(theme::palette().nav_text),
                        ))
                        .gap(6.)
                        .frame_when_inactive(false),
                    )
                    .accessible_name("Back to search")
                    .clicked()
                {
                    choice = Some(Choice::Back);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog::touch_icon_button(ui, Icon::X, "Close search", true).clicked() {
                        choice = Some(Choice::Close);
                    }
                });
            });
            let press = ui.memory(|m| m.has_focus(field()))
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ui.add(
                theme::search_field_size(text, "Ask about your workspace…", 16.)
                    .id(field())
                    .margin(egui::Margin::symmetric(10, 7)),
            )
            .accessible_name("Ask about your workspace");
            if ui.available_width() < 412. && tall {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Matching notes go to your AI provider. The answer opens in chat.",
                        )
                        .color(theme::palette().muted)
                        .size(12.5),
                    )
                    .wrap(),
                );
            }
            ui.horizontal(|ui| {
                let wide = ui.available_width() >= 412.;
                if wide || !tall {
                    let label = if wide {
                        "Matching notes go to your AI provider. The answer opens in chat."
                    } else {
                        "Answer in chat"
                    };
                    ui.add_sized(
                        [(ui.available_width() - 115.).max(1.), height],
                        egui::Label::new(
                            RichText::new(label)
                                .size(12.5)
                                .color(theme::palette().muted),
                        )
                        .halign(Align::Min)
                        .wrap(),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let valid = !text.trim().is_empty();
                    let ask = ui
                        .add_enabled(
                            valid,
                            Button::new((
                                theme::icon(ui, Icon::Glyph("sparkles"), 16.)
                                    .tint(theme::palette().on_primary),
                                RichText::new("Ask AI").color(theme::palette().on_primary),
                            ))
                            .fill(theme::palette().primary)
                            .gap(7.)
                            .min_size(vec2(99., height)),
                        )
                        .accessible_name("Submit question");
                    if valid && choice.is_none() && (press || ask.clicked()) {
                        choice = Some(Choice::Submit);
                    }
                });
            });
        });
    choice
}
