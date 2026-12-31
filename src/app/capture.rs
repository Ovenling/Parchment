//! A capture is a draft until Save. The same editor runs in the notebook and
//! in the small window opened by the desktop action when no notebook is open.
use super::*;
use crate::{
    database::Schedule,
    model::{Block, RichText as Body},
};
use chrono::{Local, NaiveDate};
use egui::{Frame, Margin, vec2};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Destination {
    #[default]
    Inbox,
    Today,
    Page(Id),
}

impl Destination {
    fn label(self, w: &Workspace) -> &str {
        match self {
            Self::Inbox => w.library.inbox.map_or("Inbox", |id| w.item_name(id)),
            Self::Today => "Today’s note",
            Self::Page(id) => w.item_name(id),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Inbox => Icon::Glyph("inbox"),
            Self::Today => Icon::Glyph("calendar-days"),
            Self::Page(_) => Icon::FileText,
        }
    }
}

#[derive(Default)]
pub(super) struct Capture {
    text: String,
    task: bool,
    reminder: Option<Schedule>,
    target: Destination,
    opening: bool,
    prior: Option<egui::Id>,
    error: Option<String>,
}

pub(super) fn entry() -> egui::Id {
    egui::Id::unique("quick-capture-input")
}

impl Capture {
    pub(super) fn has_draft(&self) -> bool {
        !self.text.is_empty() || self.reminder.is_some()
    }

    fn save(&self, w: &mut Workspace, today: NaiveDate) -> Result<Id> {
        let text = self.text.trim();
        anyhow::ensure!(!text.is_empty(), "Write something first.");
        let id = match self.target {
            Destination::Today => w.daily_note(today)?,
            Destination::Page(id) => id,
            Destination::Inbox => match w.library.inbox {
                Some(id) => id,
                None => {
                    let id = w.add_page("Inbox", None);
                    w.pages.get_mut(&id).unwrap().icon = Some("inbox".into());
                    w.library.inbox = Some(id);
                    id
                }
            },
        };
        anyhow::ensure!(
            !w.is_hidden(id),
            "Restore the destination from Trash or choose another page."
        );
        let page = w.pages.get_mut(&id).context("Choose another page.")?;
        anyhow::ensure!(!page.locked, "This page is locked. Choose another page.");
        let mut block = Block::of(if self.task {
            BlockKind::Checklist { checked: false }
        } else {
            BlockKind::Paragraph
        });
        block.text = Body::from_plain(text);
        if self.task {
            block.reminder = self.reminder;
        }
        // Respect the journal's section boundaries. A blank template, or a
        // journal without the named section, still accepts an append.
        let mut at = page.blocks.len();
        if self.target == Destination::Today {
            let section = if self.task { "Priorities" } else { "Notes" };
            if let Some(header) = page.blocks.iter().position(|b| {
                b.depth == 0 && b.kind == BlockKind::Heading2 && b.text.plain() == section
            }) {
                at = (header + 1..at)
                    .find(|&i| {
                        let b = &page.blocks[i];
                        b.depth == 0 && matches!(b.kind, BlockKind::Heading1 | BlockKind::Heading2)
                    })
                    .unwrap_or(at);
            }
        }
        // Reuse the empty line, retaining its ID for any existing block links.
        if let Some(last) = page.blocks[..at].last_mut()
            && last.depth == 0
            && (last.kind == BlockKind::Paragraph || last.kind == block.kind)
            && last.reminder.is_none()
            && last.background.is_none()
            && last.text.is_empty()
        {
            block.id = last.id;
            *last = block;
        } else {
            page.blocks.insert(at, block);
        }
        Ok(id)
    }

    fn destination(&mut self, ui: &mut Ui, w: &Workspace, current: Option<Id>) {
        let button = Button::new((
            theme::icon(ui, self.target.icon(), 16.).tint(theme::palette().accent),
            RichText::new(self.target.label(w))
                .size(14.)
                .color(theme::palette().nav_text),
            theme::icon(ui, Icon::ChevronDown, 14.).tint(theme::palette().muted),
        ))
        .gap(7.)
        .frame_when_inactive(false)
        .truncate();
        let anchor = ui
            .add(button)
            .accessible_name("Capture destination")
            .on_hover_text(format!("Save to {}", self.target.label(w)))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let choice = crate::editor::searchable(
            &anchor,
            "Find a page",
            |query| {
                let hidden = w.hidden_pages();
                let today = w
                    .library
                    .journal
                    .days
                    .get(&Local::now().date_naive())
                    .copied();
                let mut pages: Vec<_> = w
                    .pages
                    .values()
                    .filter(|p| {
                        !p.locked
                            && !hidden.contains(&p.id)
                            && Some(p.id) != w.library.inbox
                            && Some(p.id) != today
                    })
                    .map(|p| Destination::Page(p.id))
                    .collect();
                pages.sort_by_cached_key(|p| {
                    (
                        Some(*p) != current.map(Destination::Page),
                        p.label(w).to_lowercase(),
                    )
                });
                [Destination::Inbox, Destination::Today]
                    .into_iter()
                    .chain(pages)
                    .filter(|p| p.label(w).to_lowercase().contains(query))
                    .collect()
            },
            |ui, target| {
                let name = target.label(w);
                let icon = theme::icon(ui, target.icon(), 15.).tint(theme::palette().muted);
                menu::option(ui, self.target == target, (icon, name), name)
            },
        );
        if let Some(target) = choice {
            self.target = target;
            self.error = None;
            ui.memory_mut(|m| m.request_focus(entry()));
        }
    }

    fn reminder(&mut self, ui: &mut Ui) {
        let (icon, label, color) = match self.reminder {
            None => (
                "bell-plus",
                "Set reminder".to_owned(),
                theme::palette().muted,
            ),
            Some(schedule) => {
                let today = Local::now().date_naive();
                let mut when = if schedule.start == today {
                    "Today".to_owned()
                } else if Some(schedule.start) == today.succ_opt() {
                    "Tomorrow".to_owned()
                } else {
                    schedule.start.format("%b %-d").to_string()
                };
                if let Some(time) = schedule.time {
                    when.push_str(&time.format(", %H:%M").to_string());
                }
                if schedule.remind_minutes.is_some() {
                    ("bell", when, theme::palette().accent)
                } else {
                    ("calendar", when, theme::palette().accent)
                }
            }
        };
        let image = theme::icon(ui, Icon::Glyph(icon), 15.).tint(color);
        let button = if ui.available_width() < 112. {
            Button::image(image)
        } else {
            Button::new((image, RichText::new(&label).color(color).size(13.5)))
                .gap(6.)
                .truncate()
        };
        let trigger = ui
            .add(button.frame_when_inactive(self.reminder.is_some()))
            .accessible_name(match self.reminder {
                Some(s) if s.remind_minutes.is_none() => "Edit task schedule",
                Some(_) => "Edit reminder",
                None => "Set reminder",
            })
            .on_hover_text(self.reminder.map_or(label, |s| {
                if s.remind_minutes.is_none() {
                    format!("{} · No notifications", s.label())
                } else {
                    s.label()
                }
            }))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if crate::database_ui::dates::task_picker_for(ui, trigger, &mut self.reminder) {
            ui.memory_mut(|m| m.request_focus(entry()));
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, compact: bool, open: &mut bool) {
        let width = ui.available_width();
        let touch = theme::touch(ui.ctx());
        let tabs = if width >= 362. {
            192.
        } else if touch {
            (width - 2. * dialog::TOUCH_SIZE - 3. * ui.spacing().item_spacing.x).clamp(108., 160.)
        } else {
            (width - 78.).clamp(114., 160.)
        };
        let previous = self.task;
        ui.horizontal(|ui| {
            let modes =
                ui.allocate_ui_with_layout(vec2(tabs, 32.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(tabs);
                    dialog::segmented(
                        ui,
                        &mut self.task,
                        &[
                            (false, "Note", Some(Icon::Glyph("sticky-note"))),
                            (true, "Task", Some(Icon::CheckSquare)),
                        ],
                    );
                });
            if previous != self.task
                || (modes.response.contains_pointer() && ui.input(|i| i.pointer.primary_clicked()))
            {
                // The click outside the text edit would surrender a focus
                // request made here. Request it as the field is rendered.
                self.opening = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !compact
                    && dialog::touch_icon_button(ui, Icon::X, "Cancel capture", true).clicked()
                {
                    *open = false;
                }
                if self.task {
                    self.reminder(ui);
                }
            });
        });
    }

    fn writing_area(&mut self, ui: &mut Ui, height: f32) {
        let hint = if self.task {
            "What needs doing?"
        } else {
            "Write a note…"
        };
        let inset = if height < 130. {
            Margin::symmetric(18, 12)
        } else {
            Margin::symmetric(22, 16)
        };
        let area = Frame::new()
            .inner_margin(inset)
            .fill(theme::palette().paper)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let field_height =
                    (height - inset.sum().y - if self.error.is_some() { 24. } else { 0. }).max(22.);
                egui::ScrollArea::vertical()
                    .max_height(field_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let field = ui
                            .add_sized(
                                [ui.available_width(), field_height],
                                TextEdit::multiline(&mut self.text)
                                    .id(entry())
                                    .margin(egui::Margin::ZERO)
                                    .frame(egui::Frame::NONE)
                                    .font(egui::FontId::proportional(17.))
                                    .hint_text(
                                        RichText::new(hint).size(17.).color(theme::palette().muted),
                                    )
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(1),
                            )
                            .accessible_name("Capture text");
                        if self.opening {
                            field.request_focus();
                            self.opening = false;
                        }
                        if field.changed() {
                            self.error = None;
                        }
                    });
                if let Some(error) = &self.error {
                    ui.add_space(6.);
                    ui.add(
                        egui::Label::new(
                            RichText::new(error)
                                .color(theme::palette().danger)
                                .size(13.),
                        )
                        .truncate(),
                    )
                    .on_hover_text(error);
                }
            });
        let rect = area.response.rect;
        for y in [rect.top(), rect.bottom()] {
            ui.painter().hline(
                rect.x_range(),
                y,
                egui::Stroke::new(1., theme::palette().line),
            );
        }
    }

    fn form(&mut self, ui: &mut Ui, app: &Notebook, open: &mut bool) -> bool {
        dialog::adaptive_form_style(ui);
        let compact = app.desktop.compact;
        let popup = egui::Popup::is_any_open(ui.ctx())
            || crate::database_ui::dates::task_picker_open(ui.ctx());
        let mut submit = !popup && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        // Give the editor all the space between two fixed-height toolbars.
        // Its contents scroll independently, even in the small startup window.
        let height = if compact {
            ui.available_height()
        } else {
            (ui.ctx().content_rect().height() - 36.).clamp(176., 276.)
        };
        ui.set_height(height);
        ui.spacing_mut().item_spacing.y = 0.;
        let margin = if height < 248. || ui.available_width() < 460. {
            Margin::symmetric(12, 10)
        } else {
            Margin::symmetric(17, 13)
        };
        let bar = Frame::new().inner_margin(margin);
        let toolbar = bar.show(ui, |ui| self.toolbar(ui, compact, open));
        let footer = ui.spacing().interact_size.y + margin.sum().y;
        self.writing_area(ui, height - toolbar.response.rect.height() - footer);
        let valid = !self.text.trim().is_empty();
        bar.show(ui, |ui| {
            ui.horizontal(|ui| {
                let width = ui.available_width();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if self.task { "Save task" } else { "Save note" };
                    submit |= ui
                        .add_enabled_ui(valid, |ui| dialog::primary(ui, label))
                        .inner
                        .on_hover_text("Save  Ctrl+Enter")
                        .clicked();
                    if width >= 340. && !theme::touch(ui.ctx()) {
                        ui.label(
                            RichText::new("Ctrl+Enter")
                                .size(12.)
                                .color(theme::palette().muted),
                        );
                        ui.add_space(6.);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let current = match app.route() {
                            Route::Page(id) | Route::Record { page: id, .. } => Some(id),
                            _ => None,
                        };
                        self.destination(ui, &app.workspace, current);
                    });
                });
            });
        });
        valid && submit
    }
}

impl Notebook {
    pub(super) fn organizer_open(&self) -> bool {
        self.capture.is_some() || self.tasks.is_some() || self.journal.is_some()
    }

    pub(super) fn sidebar_actions(&mut self, ui: &mut Ui, compact: bool) {
        let height = sidebar::row_height(ui);
        let accessory = if theme::touch(ui.ctx()) {
            dialog::TOUCH_SIZE
        } else {
            dialog::ICON_BUTTON_SIZE
        };
        for (action, label) in sidebar::ACTIONS {
            if action == Action::Search || !self.sidebar_action_visible(action) {
                continue;
            }
            if action == Action::AiChat {
                self.ai_navigation(ui);
                continue;
            }
            let name = if action == Action::Tasks && compact {
                "Tasks"
            } else {
                label
            };
            ui.horizontal(|ui| {
                let mut width = ui.available_width();
                let calendar = action == Action::Today;
                if calendar {
                    width -= accessory + ui.spacing().item_spacing.x;
                }
                // Keyboard shortcuts stay in the tooltip, leaving the same
                // label space and icon alignment on hover and at rest.
                let button = nav_button(
                    ui,
                    name,
                    theme::icon(ui, action.icon(), 17.).tint(theme::palette().glyph),
                    false,
                    None,
                )
                .min_size(vec2(width, height));
                if ui
                    .add_sized([width, height], button)
                    .accessible_name(name)
                    .on_hover_text(shortcuts::hint(ui.ctx(), action, action.label()))
                    .clicked()
                {
                    self.execute(ui.ctx(), action, None);
                }
                if calendar
                    && dialog::touch_icon_button(
                        ui,
                        Icon::Glyph("calendar-range"),
                        "Daily notes and templates",
                        true,
                    )
                    .clicked()
                {
                    self.execute(ui.ctx(), Action::Journal, None);
                }
            });
        }
    }

    pub(super) fn open_capture(&mut self, task: bool) {
        self.capture.get_or_insert_with(|| Capture {
            task,
            opening: true,
            ..Default::default()
        });
    }

    pub(super) fn focus_capture(&mut self, ctx: &egui::Context) {
        if let Some(capture) = &mut self.capture
            && capture.opening
        {
            egui::text_edit::TextEditState::default().store(ctx, entry());
            capture.prior = ctx.memory_mut(|m| {
                let prior = m.focused();
                m.request_focus(entry());
                prior
            });
        }
    }

    pub(super) fn capture_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.capture.take() else {
            return;
        };
        let mut open = true;
        let picker =
            egui::Popup::is_any_open(ctx) || crate::database_ui::dates::task_picker_open(ctx);
        let modal = egui::Modal::new(egui::Id::unique("capture"))
            .backdrop_color(egui::Color32::from_black_alpha(146))
            .frame(dialog::frame().inner_margin(0))
            .show(ctx, |ui| {
                let gap = if theme::phone(ctx) {
                    2. * dialog::edge(ctx) + 2.
                } else {
                    36.
                };
                ui.set_width((ctx.content_rect().width() - gap).clamp(232., 580.));
                draft.form(ui, self, &mut open)
            });
        if modal.inner {
            match draft.save(&mut self.workspace, Local::now().date_naive()) {
                Ok(id) => {
                    self.last_typing = None;
                    self.status = Some(Notice::success(
                        if draft.task {
                            "Task added"
                        } else {
                            "Note added"
                        },
                        self.workspace.item_name(id),
                    ));
                    open = false;
                }
                Err(error) => draft.error = Some(error.to_string()),
            }
        }
        if open && (picker || !modal.should_close()) {
            self.capture = Some(draft);
        } else if let Some(id) = draft.prior {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub(super) fn compact_capture(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.focus_capture(&ctx);
        let Some(mut draft) = self.capture.take() else {
            return;
        };
        let mut open = true;
        let popup =
            egui::Popup::is_any_open(&ctx) || crate::database_ui::dates::task_picker_open(&ctx);
        let save = egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::palette().surface))
            .show(ui, |ui| draft.form(ui, self, &mut open))
            .inner;
        if save {
            let now = Local::now().naive_local();
            let result = draft.save(&mut self.workspace, now.date()).and_then(|_| {
                self.workspace.track_edits(&self.saved, now);
                self.store
                    .save(&self.saved, &self.workspace, self.saved_page)
            });
            match result {
                Ok(()) => {
                    self.saved = self.workspace.clone().into();
                    open = false;
                }
                Err(error) => {
                    self.workspace = (*self.saved).clone();
                    draft.error = Some(error.to_string());
                }
            }
        }
        if !open || (!popup && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.capture = Some(draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, RawInput};

    #[test]
    fn compact_capture_keeps_the_controls_in_view_with_long_drafts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes"), None, false)?;
        app.desktop.compact = true;
        let page = app
            .workspace
            .add_page("Very long destination title ".repeat(8), None);
        let mut draft = Capture {
            text: "Another line in a long draft\n".repeat(50),
            target: Destination::Page(page),
            reminder: Some(Schedule::at(Local::now().naive_local())),
            opening: true,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(410., 225.));
        for task in [false, true] {
            draft.task = task;
            let mut body = egui::Rect::NOTHING;
            for _ in 0..3 {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default()
                            .frame(Frame::NONE)
                            .show(ui, |ui| {
                                let mut open = true;
                                assert!(!draft.form(ui, &app, &mut open));
                                assert!(open);
                                body = ui.min_rect();
                            });
                    },
                )
                .drop_without_applying_deltas();
            }
            assert!(screen.expand(1.).contains_rect(body), "{body:?}");
        }
        Ok(())
    }

    #[test]
    fn inbox_identity_and_reminder_survive_reopening_and_locks_protect_the_draft() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let date = "2026-12-13".parse::<NaiveDate>()?;
        let mut draft = Capture::default();
        assert!(draft.save(&mut w, date).is_err());
        assert_eq!(w, empty);
        draft.text = "  Quick note 🌿  ".into();
        let inbox = draft.save(&mut w, date)?;
        assert_eq!(w.pages[&inbox].blocks.len(), 1);
        assert_eq!(w.pages[&inbox].blocks[0].text.plain(), "Quick note 🌿");
        w.pages.get_mut(&inbox).unwrap().title = "Inbox renamed".into();
        store.save(&empty, &w, Some(inbox))?;
        let mut reopened = Store::open(&path)?.1;
        draft.text = "Buy basil".into();
        draft.task = true;
        draft.reminder = Some(Schedule {
            remind_minutes: Some(0),
            ..Schedule::new(date)
        });
        assert_eq!(draft.save(&mut reopened, date)?, inbox);
        let blocks = &reopened.pages[&inbox].blocks;
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].kind, BlockKind::Checklist { checked: false });
        assert_eq!(blocks[1].reminder, draft.reminder);
        reopened.pages.get_mut(&inbox).unwrap().locked = true;
        let before = reopened.clone();
        assert!(draft.save(&mut reopened, date).is_err());
        assert_eq!(before, reopened);
        draft.target = Destination::Today;
        let day = draft.save(&mut reopened, date)?;
        assert_eq!(day, reopened.daily_note(date)?);
        assert_eq!(reopened.pages[&day].blocks[1].text.plain(), "Buy basil");
        draft.task = false;
        draft.text = "Garden plan".into();
        draft.save(&mut reopened, date)?;
        let blocks = &reopened.pages[&day].blocks;
        assert_eq!(blocks[3].text.plain(), "Garden plan");
        assert_eq!(blocks[3].reminder, None);
        assert_eq!(blocks[4].text.plain(), "Reflection");
        reopened.pages.get_mut(&day).unwrap().trashed = true;
        assert!(draft.save(&mut reopened, date).is_err());
        assert_eq!(draft.text, "Garden plan");
        reopened.validate()?;
        Ok(())
    }

    #[test]
    fn switching_to_task_accepts_typing_immediately() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        app.open_capture(false);
        let mut frame = |events| {
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.focus_capture(ui.ctx());
                    app.capture_dialog(ui.ctx());
                },
            )
            .drop_without_applying_deltas();
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        let modal = ctx
            .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
            .unwrap();
        let pos = modal.left_top() + vec2(155., 26.);
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        frame(vec![Event::Text("Plan".into())]);
        let draft = app.capture.as_ref().unwrap();
        assert!(draft.task);
        assert_eq!(draft.text, "Plan");
        Ok(())
    }

    #[test]
    fn shortcut_captures_the_first_character_and_returns_to_the_editor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, events| {
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    if let Some(action) = app.take_shortcut(ui.ctx(), false) {
                        app.execute(ui.ctx(), action, None);
                    }
                    app.focus_capture(ui.ctx());
                    app.capture_dialog(ui.ctx());
                },
            )
            .drop_without_applying_deltas();
        };
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            modifiers,
            repeat: false,
        };
        frame(
            &mut app,
            vec![
                key(Key::Q, Modifiers::COMMAND | Modifiers::SHIFT),
                Event::Text("α".into()),
            ],
        );
        assert_eq!(app.capture.as_ref().unwrap().text, "α");
        frame(&mut app, vec![Event::Text("β".into())]);
        frame(&mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
        assert!(app.capture.is_none());
        let inbox = app.workspace.library.inbox.unwrap();
        assert_eq!(app.workspace.pages[&inbox].blocks[0].text.plain(), "αβ");
        assert_ne!(app.route(), Route::Page(inbox));
        Ok(())
    }
}
