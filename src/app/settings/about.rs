//! Inline adaptation of ovenling-ui e5b8ccb8 src/about.rs (MIT).
//! Settings owns scrolling and dismissal. The shared dialog body is private.
use super::{egui, theme};
use egui::{Align, Button, Frame, Layout, RichText, Ui, vec2};

pub(super) fn show(ui: &mut Ui) {
    let app = "Parchment";
    let version = env!("CARGO_PKG_VERSION");
    let revision = option_env!("OVENLING_REVISION")
        .or(option_env!("GITHUB_SHA"))
        .unwrap_or("Local build");
    let build = if revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        &revision[..10]
    } else {
        revision
    };
    let system = format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH);
    let scale = format!("{:.0}%", ui.ctx().pixels_per_point() * 100.);
    let theme = if ui.visuals().dark_mode {
        "Dark"
    } else {
        "Light"
    };
    let compact = ui.ctx().content_rect().height() < 380.;

    ui.spacing_mut().item_spacing = vec2(8., if compact { 5. } else { 10. });
    ui.horizontal(|ui| {
        ui.add(theme::logo(ui, 60.));
        ui.add_space(4.);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ui.label(RichText::new(app).strong().size(23.));
            ui.weak(format!("Version {version}"));
            let site = "ovenl.ing/parchment";
            ui.hyperlink_to(site, format!("https://{site}"));
        });
    });
    Frame::new()
        .fill(theme::palette().sidebar)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = if compact { 18. } else { 22. };
            for (label, value) in [
                ("Build", build),
                ("System", &system),
                ("Display scale", &scale),
                ("Theme", theme),
            ] {
                ui.horizontal(|ui| {
                    ui.weak(label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(value).truncate())
                            .on_hover_text(value);
                    });
                });
            }
        });
    ui.collapsing("Licenses", |ui| {
        ui.hyperlink_to("MIT License", "https://spdx.org/licenses/MIT.html");
        ui.label("See OSS licenses for third-party notices.");
    });
    ui.separator();
    ui.horizontal(|ui| {
        if ui
            .add_sized([194., 36.], Button::new("Copy system information"))
            .clicked()
        {
            ui.ctx().copy_text(format!(
                "{app} {version}\nBuild {revision}\n{system}\nDisplay scale {scale}\nTheme {theme}"
            ));
            #[cfg(any(target_os = "linux", windows))]
            ovenling_ui::toast(
                ui.ctx(),
                "System information copied",
                ovenling_ui::Severity::Success,
            );
        }
    });
}
