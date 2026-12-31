//! Compact settings navigation.
use super::*;
use egui::{Align2, FontId, Sense, Stroke, StrokeKind, pos2};

#[derive(Default)]
pub(in crate::app) struct Directory {
    pub(super) open: bool,
}

impl Directory {
    pub(in crate::app) fn new(tab: SettingsTab) -> Self {
        Self {
            open: tab == SettingsTab::Workspace,
        }
    }
}

impl Notebook {
    pub(super) fn section_summary(&self, tab: SettingsTab) -> String {
        match tab {
            SettingsTab::Workspace => self.workspace.name().to_owned(),
            SettingsTab::Security => "Password and quick unlock".into(),
            SettingsTab::Sync => match self.lan.linked_device_count() {
                0 => "Link a device".into(),
                1 => "1 linked device".into(),
                n => format!("{n} linked devices"),
            },
            #[cfg(any(target_os = "linux", windows))]
            SettingsTab::Appearance => "Writing, block editing and sidebar".into(),
            #[cfg(any(target_os = "linux", windows))]
            SettingsTab::Theme => self.preferences.appearance.theme.name().into(),
            #[cfg(not(any(target_os = "linux", windows)))]
            SettingsTab::Appearance => self.preferences.appearance.theme.name().into(),
            SettingsTab::Notifications => "Reminders and sounds".into(),
            SettingsTab::Ai => if self.ai_enabled() { "On" } else { "Off" }.into(),
            SettingsTab::Shortcuts => "Keyboard bindings".into(),
            SettingsTab::About => format!("Parchment {}", env!("CARGO_PKG_VERSION")),
            SettingsTab::Licenses => "Open-source software".into(),
        }
    }

    pub(super) fn settings_index(&mut self, ui: &mut Ui) {
        let colors = theme::palette();
        let compact = ui.ctx().content_rect().height() < 500.;
        let margin = if ui.available_width() < 350. {
            10.
        } else {
            12.
        };
        let width = (ui.available_width() - 2. * margin).min(540.);
        let mut area = ui.max_rect();
        area.min.x = area.center().x - width / 2.;
        area.set_width(width);
        let ui = &mut pane(ui, area, "directory");
        ui.spacing_mut().item_spacing.y = 0.;
        let mut picked = None;
        ui.add_space(6.);
        egui::ScrollArea::vertical()
            .id_salt("sections")
            .min_scrolled_height(0.)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (heading, tabs) in [
                    ("Your workspace", &SECTIONS[..3]),
                    ("Preferences", &SECTIONS[3..SECTION_COUNT - 2]),
                    ("About", &SECTIONS[SECTION_COUNT - 2..]),
                ] {
                    ui.add_space(if compact {
                        8.
                    } else if tabs[0].0 == SettingsTab::Workspace {
                        14.
                    } else {
                        22.
                    });
                    let (title, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 21.), Sense::hover());
                    ui.painter().text(
                        title.left_center() + vec2(6., 0.),
                        Align2::LEFT_CENTER,
                        heading,
                        bold(15.),
                        colors.accent,
                    );
                    ui.add_space(7.);
                    let height = if compact { 56. } else { 61. };
                    let (_, group) =
                        ui.allocate_space(vec2(ui.available_width(), height * tabs.len() as f32));
                    ui.painter().rect(
                        group,
                        14,
                        colors.surface,
                        Stroke::new(1., colors.line),
                        StrokeKind::Inside,
                    );
                    for (index, (tab, icon, name)) in tabs.iter().enumerate() {
                        let row = Rect::from_min_size(
                            group.min + vec2(0., height * index as f32),
                            vec2(group.width(), height),
                        );
                        if index > 0 {
                            ui.painter().hline(
                                row.left() + 13. ..=row.right() - 13.,
                                row.top(),
                                Stroke::new(1., colors.line),
                            );
                        }
                        if section_row(ui, row, *icon, name, &self.section_summary(*tab)) {
                            picked = Some(*tab);
                        }
                    }
                }
                ui.add_space(16.);
            });
        if let Some(tab) = picked {
            self.switch_section(ui.ctx(), tab);
        }
    }
}

fn section_row(ui: &mut Ui, row: Rect, icon: Icon, name: &str, summary: &str) -> bool {
    let colors = theme::palette();
    let response = ui
        .interact(row, ui.scope_id().with(name), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
        ui.painter().rect_filled(row.shrink(3.), 11, colors.hover);
    }
    for (icon, x, size, tint) in [
        (icon, row.left() + 29., 23., colors.accent),
        (Icon::ChevronRight, row.right() - 23., 18., colors.muted),
    ] {
        theme::icon(ui, icon, size).tint(tint).paint_at(
            ui,
            Rect::from_center_size(pos2(x, row.center().y), vec2(size, size)),
        );
    }
    for (text, font, y, color) in [
        (name, bold(16.), -10., colors.ink),
        (summary, FontId::proportional(13.), 10., colors.muted),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((row.width() - 101.).max(1.));
        let text = ui.painter().layout_job(job);
        let origin = row.left_center() + vec2(61., y - text.size().y / 2.);
        ui.painter().galley(origin, text, color);
    }
    response.clicked()
}
