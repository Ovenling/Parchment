//! Navigation and tray commands for the desktop settings modal.
use super::*;
use ovenling_tray::{Action as TrayAction, Tray};
use std::sync::mpsc;

#[derive(Default)]
pub(in crate::app) struct DesktopSettings {
    pub(in crate::app) quit: bool,
    tray: Option<(Tray, mpsc::Receiver<TrayAction>)>,
    pub(super) scroll: f32,
    pub(super) restore: Option<f32>,
    pub(super) page: Option<SettingsTab>,
}

impl Notebook {
    pub(in crate::app) fn settings_tray(&mut self, ctx: &egui::Context) {
        if self.preferences.hide_tray_icon {
            self.desktop_settings.tray = None;
            return;
        }
        if cfg!(test) {
            return;
        }
        let (_, rx) = self.desktop_settings.tray.get_or_insert_with(|| {
            let (send, rx) = mpsc::channel();
            let ctx = ctx.clone();
            let tray = Tray::start(
                "Parchment",
                "ing.ovenl.parchment",
                "Show Parchment",
                include_bytes!("../../../assets/icons/64x64/ing.ovenl.parchment.png"),
                move |action| {
                    let _ = send.send(action);
                    ctx.request_repaint();
                },
            );
            (tray, rx)
        });
        let Ok(command) = rx.try_recv() else { return };
        self.handle_tray(ctx, command);
    }

    fn handle_tray(&mut self, ctx: &egui::Context, command: TrayAction) {
        ctx.request_repaint();
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        match command {
            TrayAction::Primary => {}
            TrayAction::Quit => self.desktop_settings.quit = true,
            TrayAction::Settings | TrayAction::About => {
                if !matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings)) {
                    // Keep a pending import, password prompt or confirmation intact.
                    if self.workspace_dialog.is_some()
                        || ctx.memory(|m| m.top_modal_layer().is_some())
                    {
                        return;
                    }
                    self.show_settings(SettingsTab::Workspace);
                }
                if matches!(command, TrayAction::About)
                    && !self.recorder.active()
                    && !self.lan.joining_workspace()
                {
                    self.switch_section(ctx, SettingsTab::About);
                }
            }
        }
    }
}

fn title(tab: SettingsTab) -> &'static str {
    SECTIONS.iter().find(|v| v.0 == tab).unwrap().2
}
impl Notebook {
    pub(super) fn remember_section(&mut self, ctx: &egui::Context) {
        if cfg!(test) {
            return;
        }
        let state = &mut self.desktop_settings;
        if self.settings_tab == SettingsTab::Workspace
            && self.settings_directory.open
            && let Some(tab) = state.page
        {
            self.settings_tab = tab;
        }
        if let Some((label, offset)) =
            ovenling_ui::remember(ctx, "Parchment", title(self.settings_tab), state.scroll)
            && let Some((tab, _, _)) = SECTIONS.into_iter().find(|t| t.2 == label)
        {
            if self.settings_tab == SettingsTab::Workspace && self.settings_directory.open {
                self.settings_tab = tab;
            }
            if self.settings_tab == tab {
                state.restore = Some(offset);
            }
        }
        self.settings_directory.open = false;
        if state.page != Some(self.settings_tab) {
            state.page = Some(self.settings_tab);
            state.scroll = 0.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(feature = "visual-tests", target_os = "linux"))]
    #[test]
    fn settings_visual_matrix() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (size, scale, layout) in [
            ([768., 540.], 1.5, "compact-150"),
            ([1080., 720.], 1., "wide-100"),
        ] {
            for (dark, mode) in [(false, "light"), (true, "dark")] {
                let ctx = egui::Context::default();
                let mut app = Notebook::open(
                    &dir.path().join(format!("settings-{mode}-{layout}.sqlite3")),
                    None,
                    false,
                )?;
                theme::configure(&ctx);
                app.preferences = Default::default();
                app.settings_appearance = ovenling_ui::Appearance::fixed(dark);
                ctx.all_styles_mut(|s| s.animation_time = 0.);
                app.show_settings(SettingsTab::Appearance);
                let mut renderer = ovenling_ui::visual::Renderer::default();
                let frame = |app: &mut Notebook| {
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
                    let mut input = egui::RawInput {
                        time: Some(1.),
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
                    viewport.native_pixels_per_point = Some(scale);
                    ctx.run_ui(input, |_| {
                        assert!(matches!(
                            app.workspace_dialog.take(),
                            Some(WorkspaceDialog::Settings)
                        ));
                        app.settings(&ctx);
                    })
                };
                for _ in 0..4 {
                    renderer.update(&mut frame(&mut app));
                }
                let output = frame(&mut app);
                assert!((output.pixels_per_point - scale).abs() < 0.01);
                let image = renderer.render(&ctx, output, size);
                image.assert_golden(
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join(format!("tests/visual/appearance-{layout}-{mode}.png")),
                );
            }
        }
        Ok(())
    }
    #[test]
    fn tray_about_navigates_inline_without_a_second_modal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("tray.sqlite3"), None, false)?;
        let initial = app.preferences.clone();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        app.handle_tray(&ctx, TrayAction::Settings);
        let frame = |app: &mut Notebook, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1120., 790.))),
                    events,
                    ..Default::default()
                },
                |_| {
                    assert!(matches!(
                        app.workspace_dialog.take(),
                        Some(WorkspaceDialog::Settings)
                    ));
                    app.settings(&ctx);
                },
            )
            .drop_without_applying_deltas();
        };
        let key = |key, modifiers| egui::Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![key(Key::F, Modifiers::CTRL)]);
        assert!(!ovenling_ui::tools_open(&ctx));
        let modal = ctx.memory(|m| m.top_modal_layer()).unwrap();
        app.handle_tray(&ctx, TrayAction::About);
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        assert_eq!(app.settings_tab, SettingsTab::About);
        assert_eq!(ctx.memory(|m| m.top_modal_layer()), Some(modal));
        frame(&mut app, vec![key(Key::PageUp, Modifiers::CTRL)]);
        assert_eq!(app.settings_tab, SettingsTab::Licenses);
        frame(&mut app, vec![key(Key::PageDown, Modifiers::CTRL)]);
        assert_eq!(app.settings_tab, SettingsTab::About);
        frame(&mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(app.workspace_dialog.is_none());
        app.handle_tray(&ctx, TrayAction::Quit);
        assert!(app.desktop_settings.quit);
        assert_eq!(app.preferences, initial);
        Ok(())
    }

    #[test]
    fn every_desktop_settings_page_has_a_unique_stable_key() {
        let names = SECTIONS.map(|(tab, _, _)| title(tab));
        assert_eq!(
            names.into_iter().collect::<BTreeSet<_>>().len(),
            SECTIONS.len()
        );
        assert!(names.iter().all(|n| !n.contains('/')));
    }
}
