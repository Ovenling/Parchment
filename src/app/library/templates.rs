//! Pick an independent copy, or change the default for future daily notes.
use super::*;
use crate::model::Pattern;
use egui::{Align2, FontId, Rect, pos2};

const ENTRY_HEIGHT: f32 = 54.;

struct Item<'a> {
    pattern: Pattern,
    name: &'a str,
    description: &'a str,
    icon: Icon,
    custom: Option<&'a str>,
    daily: bool,
    enabled: bool,
}

enum Action {
    Use(Pattern),
    Default(Pattern),
    Rename(Id),
    Delete(Id),
    Save(Id),
}

fn items(workspace: &Workspace, nested: bool) -> Vec<Item<'_>> {
    let mut entries: Vec<_> = Pattern::BUILT_INS
        .into_iter()
        .map(|(pattern, name)| {
            let (icon, description) = if pattern == Pattern::Journal {
                (
                    Icon::Glyph("notebook-pen"),
                    "Priorities, notes and reflection",
                )
            } else {
                (Icon::Glyph("file"), "Start with an empty page")
            };
            Item {
                pattern,
                name,
                description,
                icon,
                custom: None,
                daily: true,
                enabled: true,
            }
        })
        .collect();
    for (&id, template) in &workspace.library.templates {
        let record = template.record_collection();
        if nested && record.is_some() {
            continue;
        }
        let (icon, description) = if let Some(db) = record {
            (Icon::FilePlus, workspace.item_name(db))
        } else if template.database() {
            (Icon::Table, "Database")
        } else {
            (Icon::FileText, "Page")
        };
        let custom = template
            .bundle
            .pages
            .get(&template.source)
            .and_then(|p| p.icon.as_deref())
            .or_else(|| {
                template
                    .bundle
                    .collections
                    .get(&template.source)
                    .and_then(|db| db.icon.as_deref())
            });
        entries.push(Item {
            pattern: Pattern::Saved(id),
            name: &template.name,
            description,
            icon,
            custom,
            daily: record.is_none() && !template.database(),
            enabled: record.is_none_or(|id| !workspace.is_hidden(id)),
        });
    }
    entries[Pattern::BUILT_INS.len()..].sort_by_cached_key(|i| i.name.to_lowercase());
    entries
}

fn line(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.));
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}

impl Item<'_> {
    fn row(&self, ui: &mut Ui, current: Pattern, action: &mut Option<Action>) {
        let saved = match self.pattern {
            Pattern::Saved(id) => Some(id),
            _ => None,
        };
        let is_default = current == self.pattern;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            let width = (ui.available_width() - 34.).max(40.);
            let hit = ui
                .add_enabled(
                    self.enabled,
                    Button::new(())
                        .frame_when_inactive(false)
                        .min_size(vec2(width, ENTRY_HEIGHT))
                        .corner_radius(7),
                )
                .accessible_name(self.name);
            let r = hit.rect;
            let center = pos2(r.left() + 24., r.center().y);
            let accent = if self.pattern == Pattern::Journal {
                theme::palette().accent
            } else {
                theme::palette().muted
            };
            ui.painter().rect_filled(
                Rect::from_center_size(center, vec2(32., 32.)),
                8,
                if self.pattern == Pattern::Journal {
                    theme::palette().tint
                } else {
                    theme::palette().control
                },
            );
            page_icons::image(ui, self.custom, self.icon, 18., accent)
                .paint_at(ui, Rect::from_center_size(center, vec2(18., 18.)));
            let mut text = r.shrink2(vec2(6., 5.));
            text.min.x = center.x + 27.;
            if is_default && r.width() > 255. {
                let badge =
                    Rect::from_center_size(pos2(text.right() - 51., center.y), vec2(102., 23.));
                ui.painter().rect_filled(badge, 6, theme::palette().tint);
                theme::icon(ui, Icon::Glyph("calendar-check"), 14.)
                    .tint(theme::palette().accent)
                    .paint_at(
                        ui,
                        Rect::from_center_size(badge.left_center() + vec2(14., 0.), vec2(14., 14.)),
                    );
                ui.painter().text(
                    badge.left_center() + vec2(26., 0.),
                    Align2::LEFT_CENTER,
                    "Daily default",
                    FontId::proportional(12.),
                    theme::palette().accent,
                );
                text.max.x = badge.left() - 8.;
            }
            line(
                ui,
                text.with_max_y(center.y),
                self.name,
                bold(14.5),
                if self.enabled {
                    theme::palette().ink
                } else {
                    theme::palette().muted
                },
            );
            line(
                ui,
                text.with_min_y(center.y),
                if self.enabled {
                    self.description
                } else {
                    "Database in Trash"
                },
                FontId::proportional(13.),
                theme::palette().muted,
            );
            if hit
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("Create from {}", self.name))
                .on_disabled_hover_text("Restore the database to use this template")
                .clicked()
            {
                *action = Some(Action::Use(self.pattern));
            }
            menu::trigger(chrome_button(ui, Icon::Ellipsis))
                .ui(ui, |ui| {
                    if menu::enabled_action(
                        ui,
                        self.enabled,
                        Icon::FilePlus,
                        "Create from template",
                    )
                    .clicked()
                    {
                        *action = Some(Action::Use(self.pattern));
                        ui.close();
                    }
                    if self.daily
                        && menu::enabled_action(
                            ui,
                            !is_default,
                            Icon::Calendar,
                            if is_default {
                                "Default for daily notes"
                            } else {
                                "Set as daily default"
                            },
                        )
                        .on_hover_text("Applies to new notes opened from Today")
                        .clicked()
                    {
                        *action = Some(Action::Default(self.pattern));
                        ui.close();
                    }
                    if let Some(id) = saved {
                        ui.separator();
                        if menu::action(ui, Icon::Pencil, "Rename…").clicked() {
                            *action = Some(Action::Rename(id));
                            ui.close();
                        }
                        if menu::danger(ui, Icon::Trash2, "Delete template…").clicked() {
                            *action = Some(Action::Delete(id));
                            ui.close();
                        }
                    }
                })
                .0
                .accessible_name(format!("Options for {}", self.name));
        });
    }
}

fn section_heading(
    ui: &mut Ui,
    title: &str,
    source: Option<(Id, &str)>,
    action: &mut Option<Action>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(bold(13.))
                .color(theme::palette().muted),
        );
        if let Some((id, label)) = source {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if ui.available_width() > 160. {
                    label
                } else {
                    "Save…"
                };
                let button = Button::new((
                    theme::icon(ui, Icon::Plus, 14.).tint(theme::palette().accent),
                    RichText::new(label)
                        .size(13.5)
                        .color(theme::palette().accent),
                ))
                .frame_when_inactive(false)
                .gap(4.);
                if ui.add(button).clicked() {
                    *action = Some(Action::Save(id));
                }
            });
        }
    });
}

impl Notebook {
    fn template_source(&self) -> Option<(Id, &'static str)> {
        let (id, name) = match self.route() {
            Route::Page(id) => (id, "Save this page"),
            Route::Collection(id) => (id, "Save this database"),
            Route::Record { page, .. } => (page, "Save this record"),
            _ => return None,
        };
        (!self.workspace.is_hidden(id)).then_some((id, name))
    }

    pub(super) fn template_rows(
        &mut self,
        ui: &mut Ui,
        parent: Option<Id>,
        query: &mut String,
        focus: bool,
    ) -> bool {
        let entries = items(&self.workspace, parent.is_some());
        let saved = entries.len() > Pattern::BUILT_INS.len();
        let field = saved.then(|| {
            ui.add(theme::search_field(query, "Search templates"))
                .accessible_name("Search templates")
        });
        if focus && let Some(f) = &field {
            f.request_focus();
        }
        let needle = query.trim().to_lowercase();
        let enter = field
            .as_ref()
            .is_some_and(|f| f.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
        let mut action = None;
        let max = (dialog::available(ui.ctx()).y - if saved { 108. } else { 64. }).clamp(90., 456.);
        let (built_in, personal) = entries.split_at(Pattern::BUILT_INS.len());
        let visible =
            |item: &&Item<'_>| needle.is_empty() || item.name.to_lowercase().contains(&needle);
        let source = self.template_source().filter(|_| parent.is_none());
        let current = self.workspace.library.journal.pattern;
        // Keep the search field in place as matches disappear. Size the
        // viewport for the two headings and the unfiltered row count.
        let height = (104. + entries.len() as f32 * (ENTRY_HEIGHT + 1.)).min(max);
        let mut list = ScrollArea::vertical()
            .id_salt("template-list")
            .max_height(if saved { height } else { max })
            .auto_shrink([false, !saved]);
        if field.as_ref().is_some_and(|f| f.changed()) {
            list = list.vertical_scroll_offset(0.);
        }
        list.show(ui, |ui| {
            let mut found = false;
            for (section, rows, save, show_hint) in [
                ("Built-in", built_in, None, false),
                ("Saved", personal, source, needle.is_empty()),
            ] {
                let mut matches = rows.iter().filter(visible).peekable();
                let empty = matches.peek().is_none();
                if empty && !show_hint {
                    continue;
                }
                if found {
                    ui.add_space(5.);
                }
                section_heading(ui, section, save, &mut action);
                if empty {
                    let text = "Use “Save as template” to keep a page, record or database here.";
                    ui.add(
                        Label::new(RichText::new(text).color(theme::palette().muted).size(13.5))
                            .wrap(),
                    );
                    ui.add_space(4.);
                    continue;
                }
                let group = egui::Frame::new()
                    .inner_margin(4)
                    .corner_radius(9)
                    .fill(theme::palette().paper);
                group.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 1.;
                    for entry in matches {
                        if enter && action.is_none() && entry.enabled {
                            action = Some(Action::Use(entry.pattern));
                        }
                        ui.push_id(entry.pattern, |ui| entry.row(ui, current, &mut action));
                        found = true;
                    }
                });
            }
            if !found {
                ui.add_space(8.);
                ui.weak("No matching templates.");
            }
        });
        match action {
            None => return false,
            Some(Action::Use(pattern)) => {
                let result = self.workspace.create_from_pattern(pattern, parent);
                self.open_created(result);
            }
            Some(Action::Default(pattern)) => {
                self.workspace.library.journal.pattern = pattern;
                return false;
            }
            Some(Action::Rename(id)) => {
                self.library_dialog = Some(LibraryDialog::Name {
                    action: NameAction::Rename(id),
                    name: self.workspace.library.templates[&id].name.clone(),
                    focus: true,
                    records: false,
                })
            }
            Some(Action::Delete(id)) => {
                self.library_dialog = Some(LibraryDialog::RemoveTemplate(id))
            }
            Some(Action::Save(id)) => {
                self.library_dialog = Some(LibraryDialog::Name {
                    action: NameAction::SaveHere(id),
                    name: self.workspace.item_name(id).to_owned(),
                    focus: true,
                    records: !self.workspace.collections.contains_key(&id),
                })
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};

    #[test]
    fn builtins_can_be_used_from_an_empty_library_and_as_subpages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("templates.sqlite3"), None, false)?;
        let original = app.recent_page.unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, events: Vec<Event>, label: &str| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(530., 420.))),
                    events,
                    ..Default::default()
                },
                |_| app.show_library_dialog(&ctx),
            );
            let pos = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    let r = node.bounds()?;
                    (node.label() == Some(label))
                        .then_some(pos2((r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5))
                });
            out.drop_without_applying_deltas();
            pos
        };
        for (parent, name) in [(None, "Daily journal"), (Some(original), "Blank page")] {
            app.open_templates(parent);
            frame(&mut app, vec![], name);
            let pos = frame(&mut app, vec![], name).expect("template button");
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    name,
                );
            }
            assert!(app.library_dialog.is_none());
            let Route::Page(id) = app.route() else {
                panic!("page wasn't opened")
            };
            assert_ne!(id, original);
            assert_eq!(app.workspace.parent(id), parent);
            assert_eq!(
                app.workspace.pages[&id].blocks.len(),
                if parent.is_none() { 6 } else { 1 }
            );
            assert!(app.workspace.library.journal.days.is_empty());
            assert!(app.workspace.library.templates.is_empty());
        }
        Ok(())
    }

    #[test]
    fn record_and_database_templates_are_not_offered_as_daily_defaults() -> Result<()> {
        let mut w = Workspace::default();
        let page = w.add_page("Home", None);
        let mut db = Collection::new("Projects");
        let record = db.add_record(&mut w.pages, "Item");
        let id = db.id;
        w.collections.insert(id, db);
        let note = w.save_template(page, "Notebook", true)?;
        w.save_template(record, "Checklist", true)?;
        w.save_template(id, "Project list", false)?;
        let rows = items(&w, false);
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows.iter()
                .filter(|r| r.daily)
                .map(|r| r.pattern)
                .collect::<Vec<_>>(),
            [Pattern::Journal, Pattern::Blank, Pattern::Saved(note)]
        );
        assert_eq!(items(&w, true).len(), 4);
        w.library.trashed_databases.insert(id);
        assert!(
            !items(&w, false)
                .iter()
                .find(|r| r.name == "Checklist")
                .unwrap()
                .enabled
        );
        Ok(())
    }
}
