//! Workspace edits use the same snapshot and undo path as a page edit.
//! Preview only editable sources. An exact second scan guards the commit.
use super::*;
use egui::{Color32, FontId, Label, ScrollArea, vec2};
use plan::{Excerpt, Preview, Row};
use unicode_segmentation::UnicodeSegmentation;

mod plan;
#[cfg(test)]
mod tests;

struct Scope {
    pages: BTreeSet<Id>,
    blocks: BTreeSet<Id>,
    titles: bool,
    properties: bool,
}

pub(super) struct Replace {
    query: String,
    replacement: String,
    case: bool,
    whole: bool,
    titles: bool,
    blocks: bool,
    properties: bool,
    scope: Option<Scope>,
    preview: Preview,
    enabled: Vec<bool>,
    opening: bool,
    confirm: bool,
    stale: bool,
}

fn id() -> egui::Id {
    egui::Id::unique("replace-workspace")
}

impl Replace {
    fn new(query: String) -> Self {
        Self {
            query,
            replacement: String::new(),
            case: false,
            whole: false,
            titles: true,
            blocks: true,
            properties: true,
            scope: None,
            preview: Preview::default(),
            enabled: Vec::new(),
            opening: true,
            confirm: false,
            stale: false,
        }
    }

    pub(super) fn restrict_to(
        &mut self,
        pages: BTreeSet<Id>,
        blocks: BTreeSet<Id>,
        titles: bool,
        properties: bool,
    ) {
        self.titles = titles;
        self.blocks = !blocks.is_empty();
        self.properties = properties;
        self.scope = Some(Scope {
            pages,
            blocks,
            titles,
            properties,
        });
        self.opening = true;
    }

    fn refresh(&mut self, w: &Workspace) {
        self.preview = Preview::scan(w, self);
        self.enabled = vec![true; self.preview.len()];
        self.confirm = false;
        self.stale = false;
    }

    fn apply(&mut self, w: &mut Workspace) -> Option<(usize, usize)> {
        if !self.confirm {
            return None;
        }
        let fresh = Preview::scan(w, self);
        if fresh != self.preview {
            self.preview = fresh;
            self.enabled = vec![false; self.preview.len()];
            self.confirm = false;
            self.stale = true;
            return None;
        }
        let totals = self.preview.selected(&self.enabled, &self.replacement);
        if totals.0 == 0 {
            return None;
        }
        self.preview.apply(w, &self.enabled, &self.replacement);
        Some(totals)
    }

    fn controls(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        if self.scope.is_some() {
            let mut clear = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Search filters applied")
                        .color(theme::palette().accent)
                        .size(13.),
                );
                clear = ui.button("Search all pages").clicked();
            });
            if clear {
                self.scope = None;
                self.blocks = true;
                self.titles = true;
                self.properties = true;
                changed = true;
            }
        }
        let query = id().with("query");
        let replace = id().with("replacement");
        let focus = ui.memory(|m| m.focused());
        let enter = matches!(focus, Some(f) if f == query || f == replace)
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        ui.horizontal(|ui| {
            let toggle_width = 17. + ui.spacing().button_padding.x * 2.;
            let width =
                (ui.available_width() - 2. * (toggle_width + ui.spacing().item_spacing.x)).max(80.);
            let field = ui
                .add_sized(
                    [width, 30.],
                    theme::search_field(&mut self.query, "Find text").id(query),
                )
                .accessible_name("Find text in workspace");
            if self.opening {
                field.request_focus();
            }
            changed |= field.changed();
            for (name, icon, active) in [
                ("Match case", "case-sensitive", &mut self.case),
                ("Whole words", "whole-word", &mut self.whole),
            ] {
                let toggle =
                    egui::Button::image(theme::icon(ui, Icon::Glyph(icon), 17.).tint(if *active {
                        theme::palette().accent
                    } else {
                        theme::palette().muted
                    }))
                    .min_size(vec2(28., 28.))
                    .selected(*active);
                if ui
                    .add(toggle)
                    .accessible_name(name)
                    .on_hover_text(name)
                    .clicked()
                {
                    *active = !*active;
                    changed = true;
                }
            }
        });
        ui.add(
            theme::search_field(
                &mut self.replacement,
                "Replace with · Leave empty to remove",
            )
            .id(replace),
        )
        .accessible_name("Replace with");
        if enter {
            ui.memory_mut(|m| m.request_focus(if focus == Some(query) { replace } else { query }));
        }
        ui.horizontal_wrapped(|ui| {
            let scope = self.scope.as_ref();
            for (label, include, allowed) in [
                ("Titles", &mut self.titles, scope.is_none_or(|s| s.titles)),
                (
                    "Blocks",
                    &mut self.blocks,
                    scope.is_none_or(|s| !s.blocks.is_empty()),
                ),
                (
                    "Text properties",
                    &mut self.properties,
                    scope.is_none_or(|s| s.properties),
                ),
            ] {
                changed |= ui
                    .add_enabled(allowed, egui::Checkbox::new(include, label))
                    .changed();
            }
        });
        changed
    }

    fn list(&mut self, ui: &mut Ui, w: &Workspace, reset: bool) {
        let left = ui.available_height();
        let height = (left - 54.).clamp(70., 320.);
        egui::Frame::new()
            .fill(theme::palette().paper)
            .corner_radius(8)
            .inner_margin(7)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.preview.len() == 0 {
                    ui.vertical_centered(|ui| {
                        ui.add_space(12.);
                        let note = if self.query.is_empty() {
                            "Enter text to preview changes."
                        } else {
                            "No matching editable text."
                        };
                        ui.label(RichText::new(note).font(bold(14.)));
                        ui.label(
                            RichText::new("Locked pages and Trash are skipped.")
                                .size(13.)
                                .color(theme::palette().muted),
                        );
                        ui.add_space(12.);
                    });
                    return;
                }
                ui.spacing_mut().item_spacing.y = 0.;
                let mut scroll = ScrollArea::vertical()
                    .max_height(height)
                    .auto_shrink([false, true]);
                if reset {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show_rows(ui, 31., self.preview.len(), |ui, visible| {
                    for index in visible {
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 31.),
                            Layout::left_to_right(Align::Center),
                            |ui| match self.preview.row(index) {
                                Row::Heading(id, title, range) => {
                                    let selected = &mut self.enabled[range];
                                    let count = selected.iter().filter(|&&v| v).count();
                                    let mut all = count == selected.len();
                                    let mixed = !all && count != 0;
                                    if ui
                                        .add(
                                            egui::Checkbox::without_text(&mut all)
                                                .indeterminate(mixed),
                                        )
                                        .accessible_name(format!("Include page {title}"))
                                        .changed()
                                    {
                                        selected.fill(all);
                                    }
                                    let icon = w.pages.get(&id).and_then(|p| p.icon.as_deref());
                                    ui.add(page_icons::image(
                                        ui,
                                        icon,
                                        Icon::FileText,
                                        15.,
                                        theme::palette().muted,
                                    ));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{count} / {}", selected.len()))
                                                .size(12.)
                                                .color(theme::palette().muted),
                                        );
                                        ui.with_layout(
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(title).font(bold(14.)),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(title);
                                            },
                                        );
                                    });
                                }
                                Row::Match(excerpt) => {
                                    if ui.available_width() > 254. {
                                        ui.add_space(20.);
                                    }
                                    let include = &mut self.enabled[index];
                                    theme::checkbox(ui, include).accessible_name(format!(
                                        "Include {} match",
                                        excerpt.label
                                    ));
                                    snippet(ui, excerpt, &self.replacement, *include);
                                }
                            },
                        );
                    }
                });
            });
    }
}

fn snippet(ui: &mut Ui, excerpt: Excerpt<'_>, replacement: &str, include: bool) {
    let mut job = egui::text::LayoutJob::default();
    let mut append = |text: &str, color: Color32| {
        job.append(
            text,
            0.,
            egui::TextFormat {
                color: if include {
                    color
                } else {
                    theme::palette().muted
                },
                font_id: FontId::proportional(13.),
                ..Default::default()
            },
        );
    };
    let short = |s: &str, n| {
        let mut iter = s.graphemes(true);
        let mut part: String = iter.by_ref().take(n).collect();
        if iter.next().is_some() {
            part.push('…');
        }
        part.replace(['\n', '\r', '\t'], " ")
    };
    let space = ui.available_width();
    if space > 300. {
        append(
            &format!("{}  ·  ", short(excerpt.label, 16)),
            theme::palette().muted,
        );
    }
    if space > 225. {
        let start = excerpt
            .before
            .grapheme_indices(true)
            .rev()
            .nth(if space > 420. { 20 } else { 6 })
            .map_or(0, |(i, _)| i);
        if start > 0 {
            append("…", theme::palette().muted);
        }
        append(&short(&excerpt.before[start..], 24), theme::palette().muted);
    }
    append(&short(excerpt.matched, 20), theme::palette().danger);
    append(" → ", theme::palette().muted);
    if replacement.is_empty() {
        append("Remove", theme::palette().danger);
    } else {
        append(&short(replacement, 24), theme::palette().success);
    }
    append(&short(excerpt.after, 50), theme::palette().muted);
    ui.add(Label::new(job).truncate()).on_hover_ui(|ui| {
        ui.set_max_width(380.);
        ui.label(RichText::new(excerpt.label).color(theme::palette().muted));
        ui.label(RichText::new(short(excerpt.matched, 160)).color(theme::palette().danger));
        if !replacement.is_empty() {
            ui.label(short(replacement, 160));
        }
    });
}

impl Notebook {
    pub(super) fn open_replace(&mut self, ctx: &egui::Context, query: String) {
        egui::Popup::close_all(ctx);
        let entry = id().with("query");
        egui::text_edit::TextEditState::default().store(ctx, entry);
        egui::text_edit::TextEditState::default().store(ctx, id().with("replacement"));
        ctx.memory_mut(|m| m.request_focus(entry));
        self.replace = Some(Replace::new(query));
        ctx.request_repaint();
    }

    pub(super) fn replace_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.replace.take() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        let available = dialog::available(ctx);
        let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if escape {
            if draft.confirm {
                draft.confirm = false;
            } else {
                return;
            }
        }
        let modal = egui::Modal::new(id())
            .frame(dialog::frame())
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(available.x.clamp(190., 706.));
                ui.set_max_height(available.y.max(120.));
                dialog::form_style(ui);
                dialog::heading(
                    ui,
                    "Replace in workspace",
                    theme::icon(ui, Icon::Glyph("replace"), 18.).tint(theme::palette().accent),
                    &mut open,
                );
                ui.separator();
                ScrollArea::vertical()
                    .id_salt(("replace-details", draft.confirm))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if !draft.confirm {
                            let changed = draft.controls(ui) || draft.opening;
                            draft.opening = false;
                            if changed {
                                draft.refresh(&self.workspace);
                            }
                            let (count, pages) =
                                draft.preview.selected(&draft.enabled, &draft.replacement);
                            if draft.stale {
                                ui.colored_label(
                                    theme::palette().danger,
                                    "The results changed. Review and select matches again.",
                                );
                            }
                            if draft.preview.len() != 0 {
                                ui.horizontal_wrapped(|ui| {
                                    let total = format!(
                                        "{count} {} in {pages} {}",
                                        if count == 1 { "match" } else { "matches" },
                                        if pages == 1 { "page" } else { "pages" }
                                    );
                                    ui.label(RichText::new(total).font(bold(13.5)));
                                    if ui.small_button("All").clicked() {
                                        draft.enabled.fill(true);
                                    }
                                    if ui.small_button("None").clicked() {
                                        draft.enabled.fill(false);
                                    }
                                });
                            }
                            draft.list(ui, &self.workspace, changed);
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), 31.),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled_ui(count != 0, |ui| {
                                            dialog::primary(ui, "Review changes")
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        draft.confirm = true;
                                    }
                                    if ui.button("Cancel").clicked() {
                                        open = false;
                                    }
                                },
                            );
                        } else {
                            let (count, pages) =
                                draft.preview.selected(&draft.enabled, &draft.replacement);
                            let verb = if draft.replacement.is_empty() {
                                "Remove"
                            } else {
                                "Replace"
                            };
                            let what = if count == 1 { "match" } else { "matches" };
                            let units = if pages == 1 { "page" } else { "pages" };
                            ui.label(
                                RichText::new(format!("{verb} {count} {what} in {pages} {units}?"))
                                    .font(bold(16.)),
                            );
                            ui.label(
                                RichText::new("You can undo all changes together with Ctrl+Z.")
                                    .color(theme::palette().muted),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(&draft.query)
                                    .color(theme::palette().danger)
                                    .strikethrough(),
                            );
                            if !draft.replacement.is_empty() {
                                ui.label(
                                    RichText::new(&draft.replacement)
                                        .color(theme::palette().success),
                                );
                            }
                            ui.add_space(4.);
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), 31.),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    apply = dialog::primary(ui, verb).clicked();
                                    if ui.button("Back").clicked() {
                                        draft.confirm = false;
                                    }
                                },
                            );
                        }
                    });
            });
        if open && !modal.should_close() {
            if apply {
                if let Some((count, pages)) = draft.apply(&mut self.workspace) {
                    self.status = Some(Notice::success(
                        "Changes applied",
                        format!(
                            "{count} {} in {pages} {}",
                            if count == 1 {
                                "replacement"
                            } else {
                                "replacements"
                            },
                            if pages == 1 { "page" } else { "pages" }
                        ),
                    ));
                    self.last_typing = None;
                    ctx.request_repaint();
                    return;
                }
                ctx.request_repaint();
            }
            self.replace = Some(draft);
        }
    }
}
