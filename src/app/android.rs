//! The Android Activity owns the system UI. Only the render thread mutates the notebook.
use super::*;
use crate::android::{call, connect};
use egui::{Event, ImeEvent, OutputCommand};
use mobile::keyboard::{Keyboard, Request};
use protection::Shell;

mod image_input;
pub(super) use image_input::image_target;

pub(crate) fn run_android(app: android_activity::AndroidApp, dir: &Path) -> Result<()> {
    let directory = dir.join("parchment");
    let (path, locator) = workspace_paths::resolve(&directory, &directory, false)?;
    let mut shell = Shell::open(&path, locator, false, false)?;
    let options = eframe::NativeOptions {
        android_app: Some(app),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Parchment",
        options,
        Box::new(move |creation| {
            let ctx = &creation.egui_ctx;
            theme::configure(ctx);
            shell.preferences().apply(ctx);
            connect(ctx);
            shell.connect_desktop(ctx)?;
            Ok(Box::new(Mobile {
                shell,
                paused: false,
                pending_pause: None,
                resume_error: None,
                keyboard: Keyboard::default(),
                images: image_input::Input::default(),
                insets: [0.; 4],
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

struct Mobile {
    shell: Shell,
    paused: bool,
    pending_pause: Option<String>,
    resume_error: Option<String>,
    keyboard: Keyboard,
    images: image_input::Input,
    insets: [f32; 4],
}

fn key(events: &mut Vec<Event>, key: Key) {
    for pressed in [true, false] {
        events.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    }
}

impl Mobile {
    fn resume(&mut self, ctx: &egui::Context) {
        self.paused = false;
        if let Shell::Open(app, _) = &mut self.shell {
            self.resume_error = app.resume_lan(ctx).err().map(|e| format!("{e:#}"));
        }
        ctx.request_repaint();
    }

    fn back(&mut self, ctx: &egui::Context, events: &mut Vec<Event>) {
        if egui::Popup::is_any_open(ctx) || ctx.memory(|m| m.top_modal_layer().is_some()) {
            key(events, Key::Escape);
        } else if ctx.memory(|m| m.focused().is_some()) {
            ctx.memory_mut(|m| m.stop_text_input());
            key(events, Key::Escape);
        } else if let Shell::Open(app, _) = &mut self.shell
            && app.mobile_sheet.take().is_some()
        {
            ctx.request_repaint();
        } else if let Shell::Open(app, _) = &mut self.shell
            && app.tabs.current_mut().close_node()
        {
            ctx.request_repaint();
        } else if let Shell::Open(app, _) = &mut self.shell
            && let Route::Record { collection, .. } = app.route()
        {
            app.close_record(collection);
            ctx.request_repaint();
        } else {
            let _ = call("background", "");
        }
    }

    fn receive(&mut self, ctx: &egui::Context, events: &mut Vec<Event>, kind: &str, text: String) {
        match kind {
            "pause" => {
                // Any final IME commit in this batch still needs to be
                // applied before saving and relinquishing the workspace.
                self.pending_pause = Some(text);
            }
            "resume" => {
                self.pending_pause = None;
                self.resume(ctx);
            }
            "insets" => {
                if let Ok(value) = serde_json::from_str(&text) {
                    self.insets = value;
                }
            }
            _ if self.paused || self.resume_error.is_some() => (),
            "back" => self.back(ctx, events),
            "paste" => events.push(Event::Paste(text)),
            "images" => self.images.receive(ctx, &text),
            "imageError" => {
                let _ = call("error", &text);
            }
            "copy" => events.push(Event::Copy),
            "cut" => events.push(Event::Cut),
            "key" => {
                if let Some(k) = Key::from_name(&text) {
                    key(events, k);
                }
            }
            "commit" => events.push(Event::Ime(ImeEvent::Commit(text))),
            "text" => events.push(Event::Text(text)),
            "preedit" => events.push(Event::Ime(ImeEvent::Preedit {
                text,
                active_range_chars: None,
            })),
            "delete" => {
                if let Ok([before_chars, after_chars]) = serde_json::from_str::<[usize; 2]>(&text) {
                    events.push(Event::Ime(ImeEvent::DeleteSurrounding {
                        before_chars,
                        after_chars,
                    }));
                }
            }
            _ => (),
        }
    }

    fn output(&mut self, ctx: &egui::Context) {
        let (ime, commands) =
            ctx.output_mut(|out| (out.ime.take(), std::mem::take(&mut out.commands)));
        for command in commands {
            match command {
                OutputCommand::CopyText(text) => {
                    let _ = call("copy", &text);
                }
                OutputCommand::OpenUrl(url) => {
                    let _ = call("url", &url.url);
                }
                _ => (),
            }
        }
        self.images.update(
            ctx,
            self.pending_pause.is_some() || self.resume_error.is_some(),
        );
        match self.keyboard.update(ctx, ime.as_ref()) {
            Some(Request::Set(mode)) => {
                let _ = call("keyboard", mode);
            }
            Some(Request::Reopen) => {
                let _ = call("showKeyboard", "");
            }
            None => {}
        }
    }
}

impl App for Mobile {
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.shell.on_exit(gl);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Ok(json) = call("poll", "")
            && let Ok(batch) = serde_json::from_str::<Vec<(String, String)>>(&json)
        {
            for (kind, value) in batch {
                self.receive(ctx, &mut raw.events, &kind, value);
            }
        }
        if !self.paused && self.pending_pause.is_none() && self.resume_error.is_none() {
            self.images.poll(ctx, &mut raw.events);
        }
        let [left, top, right, bottom] = self.insets.map(|v| v / ctx.pixels_per_point());
        raw.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            left,
            top,
            right,
            bottom,
        }));
        if self.paused {
            raw.events.clear();
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if !self.paused && self.resume_error.is_none() {
            self.shell.logic(ctx, frame);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if self.paused {
            return;
        }
        // egui's root Ui covers the entire native surface, including system
        // bars. Constrain the panels as well as floating menus and popups.
        let content = ui.ctx().content_rect();
        ui.painter()
            .rect_filled(ui.max_rect(), 0., theme::palette().paper);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(content));
        ui.set_clip_rect(content);
        if let Some(error) = self.resume_error.clone() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.heading("Could not reopen this workspace");
                ui.label(error);
                if ui.button("Retry").clicked() {
                    self.resume(ui.ctx());
                }
            });
        } else {
            self.shell.ui(ui, frame);
        }
        self.output(ui.ctx());
        if let Some(token) = self.pending_pause.take() {
            self.paused = true;
            if let Shell::Open(app, _) = &mut self.shell {
                if let Err(e) = app.suspend_lan() {
                    eprintln!("Could not suspend sync: {e:#}");
                }
                app.refresh_android_reminders();
            }
            let _ = call("paused", &token);
        }
    }
}
