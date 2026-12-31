use eframe::egui::{self, ColorImage, TextureHandle, Ui};

use crate::{
    images::{self, Target},
    menu,
    model::{Id, Page},
    theme::{self, Icon},
};

#[derive(Default)]
pub(super) struct CoverPreview {
    cached: Option<(crate::model::Media, Option<TextureHandle>)>,
}

impl CoverPreview {
    pub(super) fn menu(&mut self, ui: &mut Ui, page: &mut Page) {
        menu::submenu(ui, Icon::Image, "Cover", |ui| {
            let label = if page.cover.is_some() {
                "Change cover…"
            } else {
                "Choose image…"
            };
            if menu::action(ui, Icon::FolderOpen, label).clicked() {
                Target::Cover(page.id).choose(ui);
                ui.close();
            }
            if page.cover.is_some() && menu::danger(ui, Icon::Trash2, "Remove cover").clicked() {
                page.cover = None;
                self.cached = None;
                ui.close();
            }
        });
    }

    pub(super) fn cache(
        &mut self,
        ui: &Ui,
        bytes: crate::model::Media,
        preview: Option<ColorImage>,
    ) {
        let texture = preview.map(|image| {
            ui.ctx().load_texture(
                "page-cover",
                image,
                egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
            )
        });
        self.cached = Some((bytes, texture));
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        bytes: &crate::model::Media,
        height: f32,
        locked: bool,
    ) {
        if self
            .cached
            .as_ref()
            .is_none_or(|(previous, _)| previous.identity() != bytes.identity())
        {
            self.cache(
                ui,
                bytes.clone(),
                bytes.load().and_then(|bytes| images::cover(&bytes)).ok(),
            );
        }
        let Some((_, Some(texture))) = &self.cached else {
            if locked {
                ui.weak("Cover unavailable");
            } else if ui.button("Replace unavailable cover…").clicked() {
                Target::Cover(id).choose(ui);
            }
            return;
        };
        let natural = texture.size_vec2();
        let scale = (ui.available_width() / natural.x)
            .min(height / natural.y)
            .min(1.0);
        let size = natural * scale;
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), size.y),
            egui::Sense::hover(),
        );
        let rect = egui::Rect::from_center_size(row.center(), size);
        egui::Image::new(texture).paint_at(ui, rect);
        if locked {
            return;
        }
        let choose = ui
            .interact(
                rect,
                ui.make_persistent_id(("cover", id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .accessible_name("Change cover")
            .on_hover_text("Change cover");
        if theme::touch(ui.ctx()) || choose.hovered() || choose.has_focus() {
            let center = egui::pos2(
                (rect.right() - 23.0).max(rect.center().x),
                (rect.bottom() - 23.0).max(rect.center().y),
            );
            let badge = egui::Rect::from_center_size(center, egui::Vec2::splat(30.0));
            ui.painter()
                .rect_filled(badge, 7, egui::Color32::from_black_alpha(192));
            theme::icon(ui, Icon::FolderOpen, 18.0)
                .tint(egui::Color32::WHITE)
                .paint_at(ui, badge.shrink(6.0));
        }
        if choose.clicked() {
            Target::Cover(id).choose(ui);
        }
    }
}
