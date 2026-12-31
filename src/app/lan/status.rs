//! Count each authenticated device only once, including exchanges initiated
//! from this notebook. Drop the online indication after two missed polls.
use super::*;
use egui::Color32;

const RECENT: Duration = Duration::from_secs(75);

#[derive(Default)]
pub(super) struct Presence {
    devices: std::collections::BTreeMap<Id, (Instant, Weak<Workspace>)>,
    arrivals: Vec<Id>,
}

impl Presence {
    pub(super) fn recent(&self, id: Id) -> bool {
        self.devices
            .get(&id)
            .is_some_and(|(at, _)| at.elapsed() < RECENT)
    }

    pub(super) fn record(&mut self, ids: &[Id], saved: &Arc<Workspace>, stale: bool) {
        for &id in ids {
            if !self.recent(id) && !self.arrivals.contains(&id) {
                self.arrivals.push(id);
            }
            let doc = if stale {
                Weak::new()
            } else {
                Arc::downgrade(saved)
            };
            self.devices.insert(id, (Instant::now(), doc));
        }
    }

    pub(super) fn retain(&mut self, active: &std::collections::BTreeMap<Id, sync::Peer>) {
        self.devices.retain(|id, _| active.contains_key(id));
        self.arrivals.retain(|id| active.contains_key(id));
    }
}

impl Lan {
    pub(in crate::app) fn show_in_sidebar(&self) -> bool {
        !self.joining_workspace()
            && (self.listener.is_some()
                || self.resume.is_some()
                || self.auto
                || self.background.is_some()
                || self.busy()
                || self.review.is_some())
    }

    pub(in crate::app) fn summary(
        &self,
        saved: &Arc<Workspace>,
        pending: bool,
        show_pairing: bool,
    ) -> (&'static str, Color32, Option<usize>) {
        let activity = self.listener.as_ref().map(sync::Listener::activity);
        let current = Arc::downgrade(saved);
        let mut online = 0;
        let mut updated = !pending;
        for (at, snapshot) in self.presence.devices.values() {
            if at.elapsed() < RECENT {
                online += 1;
                updated &= snapshot.ptr_eq(&current);
            }
        }
        let devices = self.profile.is_some().then_some(online);
        let (label, color) = if self.review.is_some() {
            ("Review changes", theme::palette().warning)
        } else if show_pairing && self.pairing.is_some() {
            ("Pairing device", theme::palette().accent)
        } else if self.resume.is_some() && self.listener.is_none() {
            ("Reconnecting…", theme::palette().warning)
        } else if self.busy() || activity.is_some_and(|a| a.connected > 0) {
            ("Syncing…", theme::palette().accent)
        } else if self.error.is_some() {
            ("Sync paused", theme::palette().danger)
        } else if !self.auto && self.listener.is_none() {
            ("Sync paused", theme::palette().muted)
        } else if online == 0 {
            ("Waiting for devices", theme::palette().muted)
        } else if updated {
            ("Up to date", theme::palette().success)
        } else {
            ("Changes pending", theme::palette().warning)
        };
        (label, color, devices)
    }
}

pub(in crate::app) fn description(label: &str, devices: Option<usize>) -> String {
    let mut description = format!("LAN sync · {label}");
    if let Some(n) = devices {
        let unit = if n == 1 { "device" } else { "devices" };
        description.push_str(&format!(" · {n} {unit}"));
    }
    description
}

impl Notebook {
    pub(in crate::app) fn lan_sidebar_row(&mut self, ui: &mut Ui) {
        if !self.lan.show_in_sidebar() {
            return;
        }
        let (label, tint, devices) = self.lan.summary(&self.saved, self.dirty.is_some(), true);
        let mut button = nav_button(
            ui,
            label,
            theme::icon(ui, Icon::Glyph("network"), 17.).tint(tint),
            false,
            None,
        );
        let description = description(label, devices);
        if let Some(n) = devices {
            let count = if n == 1 {
                "1 device".into()
            } else {
                format!("{n} devices")
            };
            let badge = if ui.available_width() < 218. {
                n.to_string()
            } else {
                count
            };
            button =
                button.right_text(RichText::new(badge).size(13.).color(theme::palette().muted));
        }
        if ui
            .add(button)
            .accessible_name(&description)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_ui(|ui| {
                ui.label(&description);
                if self.lan.listener.is_some() {
                    ui.weak("Includes devices syncing now or active in the last 75 seconds.");
                    if let Some(last) = self.lan.presence.devices.values().map(|(at, _)| *at).max()
                    {
                        let time = chrono::Local::now() - last.elapsed();
                        ui.weak(format!("Last sync at {}", time.format("%H:%M:%S")));
                    }
                } else if let Some(status) = &self.lan.status {
                    ui.weak(status);
                }
                if let Some(error) = &self.lan.error {
                    ui.colored_label(theme::palette().danger, error);
                }
                ui.weak("Open LAN sync settings");
            })
            .clicked()
        {
            self.mobile_sheet = None;
            self.show_settings(SettingsTab::Sync);
        }
    }

    pub(super) fn notify_connections(&mut self, ctx: &egui::Context) {
        // Wait for existing notices instead of replacing an error or an undo action.
        if self.status.is_some() || self.save_error.is_some() {
            return;
        }
        if std::mem::take(&mut self.lan.removal_notice) {
            self.status = Some(Notice::error(
                "Device removed",
                "Sync has stopped. Your local notes are still available.",
            ));
            ctx.request_repaint();
            return;
        }
        let Some(profile) = &self.lan.profile else {
            return;
        };
        if let Some(listener) = &self.lan.listener {
            let incoming = listener.take_connections();
            let unknown: Vec<_> = incoming
                .into_iter()
                .filter(|id| !self.lan.presence.recent(*id))
                .collect();
            self.lan.presence.record(&unknown, &self.saved, false);
        }
        if self.lan.presence.arrivals.is_empty() {
            return;
        }
        let peers = profile.peers();
        self.lan.presence.retain(&peers);
        let names = std::mem::take(&mut self.lan.presence.arrivals)
            .into_iter()
            .filter_map(|id| peers.get(&id).map(|p| p.name.as_str()))
            .collect::<Vec<_>>();
        match names.as_slice() {
            [] => return,
            [name] => {
                self.status = Some(Notice::success(
                    "Device connected",
                    format!("{name} connected to this workspace over LAN."),
                ))
            }
            _ => self.status = Some(Notice::success("Devices connected", names.join(", "))),
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, RawInput, Rect, vec2};

    #[test]
    fn listening_adds_a_status_above_templates_and_notifies_once_after_pairing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("host.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let rows = |app: &mut Notebook| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 820.))),
                    ..Default::default()
                },
                |ui| app.sidebar(ui),
            );
            let positions = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, n)| Some((n.label()?.to_owned(), n.bounds()?.y0)))
                .collect::<std::collections::BTreeMap<_, _>>();
            output.drop_without_applying_deltas();
            positions
        };
        let initial = rows(&mut app);
        assert!(!initial.keys().any(|s| s.starts_with("LAN sync")));
        let mut guest = Notebook::open(&dir.path().join("guest.sqlite3"), None, false)?;
        test_pair::request(&ctx, &mut app, &mut guest)?;
        let sharing = rows(&mut app);
        assert!(sharing["LAN sync · Pairing device"] < sharing["Templates"]);
        assert_eq!(initial["Templates"], sharing["Templates"]);
        test_pair::approve(&ctx, &mut app, &mut guest)?;
        test_pair::finish(&ctx, &mut app, &mut guest)?;
        app.notify_connections(&ctx);
        assert!(app.status.is_some());
        let displayed = rows(&mut app);
        assert!(
            displayed.contains_key("LAN sync · Up to date · 1 device"),
            "{displayed:?}"
        );
        app.status = None;
        app.poll_lan(&ctx);
        assert!(app.status.is_none());
        app.add_page(None);
        app.mark_dirty();
        assert!(app.flush());
        assert!(rows(&mut app).contains_key("LAN sync · Changes pending · 1 device"));
        app.lan.pause();
        assert!(!app.lan.show_in_sidebar());
        assert!(!rows(&mut app).keys().any(|s| s.starts_with("LAN sync")));
        Ok(())
    }
}
