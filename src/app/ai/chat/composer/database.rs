//! A database chip holds a reference or a temporary view. Only Apply or
//! Title only replaces the draft token; opening and dismissing is inert.
use super::*;
use egui::text_edit::TextEditOutput;

pub(super) struct Editor {
    pub key: char,
    pub anchor: Rect,
    pub spec: embeds::Spec,
}

impl Chip {
    pub(super) fn database_spec(&self) -> Option<embeds::Spec> {
        if let Some((_, target)) = self.markdown.rsplit_once("](parchment://database/") {
            return Some(embeds::Spec {
                id: Some(target.strip_suffix(')')?.parse().ok()?),
                kind: "database".into(),
                ..Default::default()
            });
        }
        let source = self
            .markdown
            .trim()
            .strip_prefix("\x60\x60\x60parchment\n")?
            .strip_suffix("\n\x60\x60\x60")?;
        let spec = embeds::parse(source).ok()?;
        spec.database().then_some(spec)
    }
}

impl Editor {
    pub(super) fn card(&self, w: &Workspace) -> Option<Chip> {
        let db = w.collections.get(&self.spec.id?)?;
        let name = self
            .spec
            .layout
            .as_deref()
            .or_else(|| {
                let view = self.spec.view.as_deref()?;
                db.views
                    .iter()
                    .find(|v| v.id.to_string() == view || v.name == view)
                    .map(|v| v.name.as_str())
            })
            .unwrap_or(if self.spec.kind == "database" {
                "View"
            } else {
                &self.spec.kind
            });
        let filtered = !self.spec.filters.is_empty();
        let label = if filtered { "Filtered" } else { name };
        Some(Chip {
            title: format!("{} · {label}", w.item_name(db.id)),
            icon: if filtered { Icon::Filter } else { Icon::Table },
            markdown: format!("\n\n{}\n\n", self.spec.fence()),
        })
    }

    pub(super) fn show(
        &mut self,
        ui: &Ui,
        field: &TextEditOutput,
        w: &Workspace,
        open: &mut bool,
    ) -> Option<Chip> {
        let Some(id) = self
            .spec
            .id
            .filter(|id| w.collections.contains_key(id) && !w.is_hidden(*id))
        else {
            *open = false;
            return None;
        };
        let screen = ui.ctx().content_rect().shrink(8.);
        let width = screen.width().min(356.);
        let left = self
            .anchor
            .left()
            .min(screen.right() - width)
            .max(screen.left());
        let anchor = Rect::from_min_size(egui::pos2(left, self.anchor.top()), vec2(width, 0.));
        let mut chosen = None;
        let mut cancel = false;
        // A dropdown inside the editor can extend outside this popup.
        let close = if egui::Popup::is_any_open(ui.ctx()) {
            egui::PopupCloseBehavior::IgnoreClicks
        } else {
            egui::PopupCloseBehavior::CloseOnClickOutside
        };
        egui::Popup::from_response(&field.response)
            .id(field_id().with(("configure-database", self.key)))
            .anchor(anchor)
            .align(egui::RectAlign::TOP_START)
            .width(width)
            .gap(6.)
            .open_bool(open)
            .close_behavior(close)
            .frame(dialog::frame().inner_margin(10))
            .show(|ui| {
                dialog::adaptive_form_style(ui);
                ui.set_width(width - 22.);
                ui.horizontal(|ui| {
                    ui.add(theme::icon(ui, Icon::Table, 16.).tint(theme::palette().accent));
                    ui.add_sized(
                        [(ui.available_width() - 55.).max(30.), 26.],
                        Label::new(RichText::new(w.item_name(id)).font(bold(14.))).truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel = dialog::touch_icon_button(ui, Icon::X, "Cancel", true).clicked();
                    });
                });
                let room =
                    (self.anchor.top() - screen.top()).max(screen.bottom() - self.anchor.bottom());
                ScrollArea::vertical()
                    .id_salt("settings")
                    .auto_shrink([false, true])
                    .max_height((room - 136.).clamp(68., 374.))
                    .show(ui, |ui| embeds::options(ui, w, &mut self.spec));
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Title only").clicked() {
                        chosen = picker::link(w, id);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if dialog::primary(ui, "Apply card").clicked() {
                            chosen = self.card(w);
                        }
                    });
                });
            });
        if cancel {
            *open = false;
            field.response.request_focus();
        }
        chosen
    }
}
