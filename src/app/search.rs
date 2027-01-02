//! Ctrl+K keeps focus in one field while navigating titles, blocks, properties and PDF pages.
use super::*;
use crate::storage::SEARCH_LIMIT;
use egui::{Align2, FontId, Frame, Rect, Sense, Stroke, vec2};
use std::collections::BTreeMap;

#[cfg(test)]
mod advanced_tests;
mod ask;
pub(crate) mod block;
mod chips;
mod choices;
mod completion;
pub(super) mod pdf;
mod preview;
mod properties;
mod query;
mod saved;
mod toolbar;

/// The expensive indexes are workspace-scoped. Search dialogs own only
/// the transient query, selection and results. Drop these on a change of
/// structure, record values, workspace or lock state.
#[derive(Default)]
pub(super) struct Cache {
    visibility: Option<query::Visibility>,
    blocks: BTreeMap<Id, block::Results>,
    properties: Option<(chrono::NaiveDate, properties::Index)>,
}

#[derive(Default, PartialEq, Clone, Copy)]
enum Scope {
    #[default]
    All,
    Pages,
    Actions,
}

#[derive(Default)]
pub(super) struct Search {
    scope: Scope,
    previous_focus: Option<egui::Id>,
    mixed_index: usize,
    pub opening: bool,
    query: String,
    question: Option<String>,
    completion: completion::Completion,
    text: String,
    selected: usize,
    reveal_selection: bool,
    results: Option<Vec<Row>>,
    error: Option<String>,
    dates: Option<BTreeMap<Id, chrono::NaiveDate>>,
    search_pdf: bool,
    form: Option<saved::Form>,
    preview: Option<bool>,
    detail: Option<(usize, preview::Preview)>,
}

enum Combined {
    Page(usize, Option<menu::PageOpen>),
    Command(Action),
}

#[derive(Clone, Debug)]
struct Row {
    hit: SearchHit,
    pdf: Option<(Id, usize)>,
    // Actual matching text, never the regex source or a negated clause.
    matched: Option<String>,
}

const LIST_INSET: egui::Margin = egui::Margin::symmetric(11, 10);
const LIST_HEADING: f32 = 30.;
const RESULT_GAP: f32 = 3.;
const RESULT_TITLE_RISE: f32 = 9.;

fn result_height(hit: &SearchHit) -> f32 {
    if hit.block.is_some() || hit.property.is_some() {
        58.
    } else {
        42.
    }
}

type RowKey = (Id, Option<Id>, Option<Id>, Option<(Id, usize)>);

impl Row {
    fn key(&self) -> RowKey {
        (self.hit.page, self.hit.block, self.hit.property, self.pdf)
    }
}

fn entry() -> egui::Id {
    egui::Id::unique("search-dialog").with("query")
}

impl Search {
    /// Computed values and parent names may change even if this page did not.
    pub(super) fn invalidate(&mut self) {
        self.results = None;
        self.dates = None;
        self.completion.invalidate_locations();
    }

    pub(super) fn set_query(&mut self, ctx: &egui::Context, mut query: String) {
        self.completion.reset();
        if query::operators(&query)
            .last()
            .is_some_and(|op| op.valid && op.range.end == query.len())
        {
            query.push(' ');
        }
        self.query = query;
        self.results = None;
        self.selected = 0;
        self.error = None;
        let mut state = egui::text_edit::TextEditState::default();
        let end = egui::text::CCursor::new(self.query.chars().count());
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ctx, entry());
        ctx.memory_mut(|m| m.request_focus(entry()));
        ctx.request_repaint();
    }

    fn refresh(&mut self, app: &mut Notebook, ctx: &egui::Context, changed: bool) {
        let dirty = changed || self.results.is_none();
        if dirty {
            self.search_pdf = false;
            self.error = None;
            self.selected = 0;
        }
        if !(dirty || self.search_pdf && app.pdf_index.refresh(ctx)) {
            return;
        }
        let selected = (!dirty)
            .then(|| self.results.as_ref()?.get(self.selected).map(Row::key))
            .flatten();
        self.detail = None;
        match app.collect_results(self, ctx) {
            Ok(rows) => {
                self.selected = selected
                    .and_then(|key| rows.iter().position(|r| r.key() == key))
                    .unwrap_or_default();
                self.results = Some(rows);
            }
            Err(e) => {
                self.error = Some(e.to_string());
                self.results = Some(Vec::new());
            }
        }
    }
}

impl Cache {
    pub(super) fn invalidate_blocks(&mut self) {
        self.blocks.clear();
    }

    fn execute(
        &mut self,
        ctx: &egui::Context,
        w: &Workspace,
        store: &Store,
        query: &query::Query,
        pdf: &mut pdf::Index,
        search_pdf: &mut bool,
    ) -> Result<Vec<Row>> {
        let visibility = self
            .visibility
            .get_or_insert_with(|| query::Visibility::new(w));
        let scope = query.with_visibility(w, store, visibility)?;
        if query.advanced() {
            return scope.advanced_results(store, Some((ctx, pdf, search_pdf)));
        }

        let mut results = scope.results(store)?;
        if !query.text.is_empty() && scope.include_properties() && !w.collections.is_empty() {
            let today = chrono::Local::now().date_naive();
            let cached = &mut self.properties;
            if cached.as_ref().is_none_or(|(date, _)| *date != today) {
                *cached = Some((today, properties::Index::new(w, &scope.visibility.hidden)?));
            }
            if let Some((_, properties)) = cached {
                properties.merge_filtered(&query.text, &mut results, |id| scope.property(id))?;
            }
        }
        let mut rows: Vec<_> = results
            .into_iter()
            .map(|hit| Row {
                hit,
                pdf: None,
                matched: None,
            })
            .collect();
        *search_pdf = !query.text.is_empty() && scope.include_pdf();
        if *search_pdf {
            pdf.select(ctx, w, |id, property| {
                if property.is_some() {
                    scope.pdf_property(id)
                } else {
                    scope.pdf(id)
                }
            });
            let files = pdf.hits(&query.text);
            // A flood of ordinary matches shouldn't crowd every PDF out.
            rows.truncate(SEARCH_LIMIT - files.len().min(SEARCH_LIMIT / 4));
            rows.extend(
                files
                    .into_iter()
                    .take(SEARCH_LIMIT - rows.len())
                    .map(|file| Row {
                        hit: SearchHit {
                            page: file.page,
                            block: file.property.is_none().then_some(file.block),
                            property: file.property,
                            preview: file.preview,
                        },
                        pdf: Some((file.block, file.number)),
                        matched: None,
                    }),
            );
        }
        Ok(rows)
    }
}

impl Notebook {
    pub(super) fn start_search(&mut self, ctx: &egui::Context) {
        let search = self.search.get_or_insert_default();
        search.previous_focus = ctx.memory(|m| m.focused());
        search.opening = true;
        // Claim focus before the page consumes the first character.
        ctx.memory_mut(|m| m.request_focus(entry()));
    }

    #[cfg(test)]
    fn search_results(&mut self, search: &mut Search) -> Result<Vec<Row>> {
        self.collect_results(search, &egui::Context::default())
    }
    fn collect_results(&mut self, search: &mut Search, ctx: &egui::Context) -> Result<Vec<Row>> {
        // While the picker owns a partial value, keep the remaining terms
        // live instead of showing a syntax error for each keystroke.
        let mut raw = search.query.clone();
        if let Some(range) = search.completion.pending() {
            raw.replace_range(range, "");
        }
        let query = match query::Query::parse(&raw) {
            Ok(q) => q,
            Err(_) if search.completion.pending().is_some() => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        search.text = query.text.clone();
        if !raw.trim().is_empty() {
            return self.search_cache.execute(
                ctx,
                &self.workspace,
                &self.store,
                &query,
                &mut self.pdf_index,
                &mut search.search_pdf,
            );
        }
        let visibility = self
            .search_cache
            .visibility
            .get_or_insert_with(|| query::Visibility::new(&self.workspace));
        let tab = self.tabs.current();
        let mut seen = BTreeSet::new();
        Ok(std::iter::once(&tab.route)
            .chain(tab.back.iter().rev())
            .chain(self.tabs.items.iter().rev().map(|t| &t.route))
            .filter_map(|route| match *route {
                Route::Page(id) | Route::Record { page: id, .. }
                    if !visibility.hidden.contains(&id)
                        && self.workspace.pages.contains_key(&id)
                        && seen.insert(id) =>
                {
                    Some(Row {
                        hit: SearchHit {
                            page: id,
                            block: None,
                            property: None,
                            preview: String::new(),
                        },
                        pdf: None,
                        matched: None,
                    })
                }
                _ => None,
            })
            .take(7)
            .collect())
    }

    fn replace_from_search(&mut self, ctx: &egui::Context, raw: &str) -> Result<()> {
        let query = query::Query::parse(raw)?;
        anyhow::ensure!(
            !query.advanced(),
            "Replace works with literal text and filters. Remove Boolean operators and regular expressions first."
        );
        let filter = if query.filtered() {
            let scope = query.scope(&self.workspace, &self.store)?;
            let pages = scope.replace_pages();
            let mut blocks = BTreeSet::new();
            for id in &pages {
                if let Some(page) = self.workspace.pages.get(id) {
                    page.visit_blocks(&mut |block| {
                        if scope.replace_block(block) {
                            blocks.insert(block.id);
                        }
                    });
                }
            }
            Some((
                pages,
                blocks,
                scope.replace_title(),
                scope.include_properties(),
            ))
        } else {
            None
        };
        self.open_replace(ctx, query.text);
        if let Some((pages, blocks, titles, properties)) = filter
            && let Some(replace) = &mut self.replace
        {
            replace.restrict_to(pages, blocks, titles, properties);
        }
        Ok(())
    }

    pub(super) fn search_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut search) = self.search.take() else {
            return;
        };
        if search.question.is_some() && !super::ai::enabled(ctx) {
            search.question = None;
            ctx.memory_mut(|m| m.request_focus(entry()));
        }
        let screen = ctx.content_rect();
        let phone = theme::phone(ctx);
        let touch = theme::touch(ctx);
        let wide = screen.width() >= 830.;
        let unified = theme::android(ctx);
        let preview = search.preview.unwrap_or(wide && !unified);
        let gap = if phone {
            2. * dialog::edge(ctx) + 2.
        } else {
            40.
        };
        let width = (screen.width() - gap).clamp(
            196.,
            if search.form.is_some() {
                480.
            } else if wide && preview && search.question.is_none() {
                960.
            } else {
                636.
            },
        );
        let offset = if phone {
            dialog::edge(ctx) + 1.
        } else {
            (screen.height() * 0.13).min(114.)
        };
        let height = (screen.height() - offset - 186.).clamp(72., 426.);
        let id = egui::Id::unique("search-dialog");
        let area = egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0., offset));
        let mut close = false;
        let mut chosen = None;
        let mut replace = false;
        let mut ask = None;
        let mut command = None;
        let popup = egui::Popup::is_any_open(ctx);
        let editing = search.form.is_some();
        let modal = egui::Modal::new(id)
            .area(area)
            .backdrop_color(egui::Color32::from_black_alpha(148))
            .frame(
                dialog::frame()
                    .inner_margin(0)
                    .stroke(Stroke::new(1., theme::palette().control_outline)),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_max_height((screen.height() - offset - 16.).max(155.));
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                if let Some(text) = &mut search.question {
                    match ask::panel(ui, text) {
                        Some(ask::Choice::Back) => {
                            search.question = None;
                            ctx.memory_mut(|m| m.request_focus(entry()));
                            ctx.request_repaint();
                        }
                        Some(ask::Choice::Close) => close = true,
                        Some(ask::Choice::Submit) => ask = search.question.take(),
                        None => {}
                    }
                    return;
                }
                if let Some(form) = &mut search.form {
                    let result = egui::ScrollArea::vertical()
                        .max_height((screen.height() - offset - 22.).max(120.))
                        .auto_shrink([false, true])
                        .show(ui, |ui| form.show(ui, &mut self.workspace))
                        .inner;
                    if let Some(query) = result {
                        search.form = None;
                        if let Some(query) = query {
                            search.set_query(ctx, query);
                        }
                        ctx.request_repaint();
                    }
                    return;
                }
                let opening = std::mem::take(&mut search.opening);
                let controls = search.controls(ui, &self.workspace, preview, popup);
                if controls.ask {
                    search.ask(ctx);
                    return;
                }
                close = controls.close;
                replace = controls.replace;
                if search.form.is_some() {
                    ctx.request_repaint();
                    return;
                }
                let mut reset = controls.changed || opening;
                if unified {
                    if search.preview == Some(true) {
                        search.scope = Scope::Pages;
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        for (scope, label) in [
                            (Scope::All, "All"),
                            (Scope::Pages, "Pages"),
                            (Scope::Actions, "Actions"),
                        ] {
                            if ui
                                .add(
                                    Button::new(label)
                                        .selected(search.scope == scope)
                                        .min_size(vec2(52., 44.)),
                                )
                                .clicked()
                            {
                                reset = true;
                                search.scope = scope;
                                search.preview = Some(false);
                            }
                        }
                    });
                    rule(ui);
                }
                search.refresh(self, ctx, controls.changed);
                if unified && search.scope != Scope::Pages {
                    let actions = self
                        .palette_actions(ctx, search.previous_focus)
                        .into_iter()
                        .filter(|(a, _, _)| {
                            !matches!(a, Action::Search | Action::Back | Action::Forward)
                        })
                        .collect::<Vec<_>>();
                    if reset {
                        search.mixed_index = 0;
                    }
                    if let Some(result) =
                        search.combined(ui, &self.workspace, &actions, height, controls, reset)
                    {
                        match result {
                            Combined::Page(i, mode) => chosen = Some((i, mode)),
                            Combined::Command(action) => command = Some(action),
                        }
                    }
                    return;
                }
                let status = search.search_pdf.then(|| self.pdf_index.status()).flatten();
                let rows = search.results.as_deref().unwrap_or_default();
                if let Some(error) = &search.error {
                    message(ui, "Check your search", error);
                } else if rows.is_empty() {
                    if let Some(progress) = &status {
                        message(
                            ui,
                            if self.pdf_index.reading() {
                                "Searching PDFs"
                            } else {
                                "No matching pages"
                            },
                            progress,
                        );
                    } else if search.query.trim().is_empty() {
                        message(
                            ui,
                            "Find a page",
                            "Search titles, notes, properties or PDF text.",
                        );
                    } else {
                        message(
                            ui,
                            "No matching pages",
                            "Try a shorter word or remove a filter.",
                        );
                    }
                } else {
                    let count = rows.len();
                    search.selected = (search.selected as isize + controls.step)
                        .rem_euclid(count as isize) as usize;
                    if let Some(in_tab) = controls.enter {
                        chosen = Some((search.selected, in_tab.then_some(menu::PageOpen::NewTab)));
                    }
                    if preview && search.dates.is_none() {
                        search.dates = self.store.page_edit_dates().ok();
                    }
                    // Size to the query, not the hovered row, keeping the
                    // footer stationary while moving between results.
                    let occupied = LIST_INSET.sum().y
                        + LIST_HEADING
                        + rows
                            .iter()
                            .map(|row| result_height(&row.hit) + RESULT_GAP)
                            .sum::<f32>();
                    let room = if !preview {
                        0.
                    } else if rows.iter().any(|r| r.hit.block.is_none()) {
                        340.
                    } else {
                        258.
                    };
                    // Preserve the touch navigation even when an extraction
                    // warning needs its own line below the results.
                    let status_space = if touch && status.is_some() { 38. } else { 0. };
                    let height = (height - status_space).max(72.).min(occupied.max(room));
                    let list_width = if preview && wide { width * 0.55 } else { width };
                    let stepped = controls.step != 0 || search.reveal_selection;
                    ui.horizontal_top(|ui| {
                        if !preview || wide {
                            search.reveal_selection = false;
                            ui.allocate_ui_with_layout(
                                vec2(list_width, height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(list_width);
                                    ui.set_height(height);
                                    if let Some(choice) = search.list(
                                        ui,
                                        &self.workspace,
                                        opening || controls.changed,
                                        stepped,
                                    ) {
                                        chosen = Some(choice);
                                    }
                                },
                            );
                        }
                        if preview {
                            let size = vec2(ui.available_width(), height);
                            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                                ui.set_width(size.x);
                                ui.set_height(height);
                                preview::show(ui, self, &mut search);
                            });
                        }
                    });
                }
                rule(ui);
                let status =
                    status.filter(|_| search.results.as_ref().is_some_and(|r| !r.is_empty()));
                if let Some(status) = &status {
                    Frame::new()
                        .inner_margin(egui::Margin::symmetric(19, 10))
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(status)
                                        .size(12.5)
                                        .color(theme::palette().muted),
                                )
                                .truncate(),
                            )
                            .on_hover_text(status);
                        });
                }
                if touch {
                    if !search.completion.open()
                        && let Some(choice) = search.touch_footer(ui)
                    {
                        chosen = Some(choice);
                    }
                } else if status.is_none() {
                    shortcuts(ui, search.completion.open());
                }
            });
        if let Some(action) = command {
            self.queued_command = Some((action, search.previous_focus));
            ctx.request_repaint();
        } else if let Some(question) = ask {
            self.ask_search(ctx, question.trim().to_owned());
            ctx.request_repaint();
        } else if let Some((i, destination)) = chosen {
            let row = &search.results.as_ref().unwrap()[i];
            self.open_result(
                ctx,
                row,
                row.matched.as_deref().unwrap_or(&search.text),
                destination,
            );
        } else if replace {
            if let Err(e) = self.replace_from_search(ctx, &search.query) {
                search.error = Some(e.to_string());
                self.search = Some(search);
            }
        } else if !close && (popup || editing || !modal.should_close()) {
            self.search = Some(search);
        } else {
            ctx.request_repaint();
        }
    }

    fn open_result(
        &mut self,
        ctx: &egui::Context,
        row: &Row,
        query: &str,
        destination: Option<menu::PageOpen>,
    ) {
        let SearchHit {
            page,
            block,
            property,
            ..
        } = row.hit;
        ctx.request_repaint();
        self.open_destination(Route::Page(page), destination);
        let tab = self.tabs.current_mut();
        if let Some(property) = property {
            tab.databases.reveal_property(page, property);
        } else {
            tab.databases.clear_property_reveal();
        }
        if let Some(block) = block
            && let Some(target) = self.workspace.pages.get_mut(&page)
        {
            let block = target
                .blocks
                .iter()
                .find(|b| b.id == block)
                .and_then(|b| matching_panel_block(b, query))
                .unwrap_or(block);
            tab.reveal_block(target, block);
        }
        if let Some((id, number)) = row.pdf {
            self.pdf_index.reveal(ctx, id, number, query);
        }
    }
}

impl Search {
    // On a phone the preview replaces the list. Offer the same navigation
    // and destinations as the keyboard, with no hover or right click needed.
    fn touch_footer(&mut self, ui: &mut Ui) -> Option<(usize, Option<menu::PageOpen>)> {
        let count = self.results.as_ref()?.len();
        if count == 0 {
            return None;
        }
        let mut chosen = None;
        Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                ui.spacing_mut().interact_size.y = dialog::TOUCH_SIZE;
                ui.horizontal(|ui| {
                    for (icon, label, step) in [
                        (Icon::ArrowUp, "Previous result", count - 1),
                        (Icon::ArrowDown, "Next result", 1),
                    ] {
                        if dialog::touch_icon_button(ui, icon, label, count > 1).clicked() {
                            self.selected = (self.selected + step) % count;
                            self.reveal_selection = true;
                            ui.ctx().request_repaint();
                        }
                    }
                    if ui.available_width() >= 206. {
                        ui.label(
                            RichText::new(format!("{} / {count}", self.selected + 1))
                                .size(13.)
                                .color(theme::palette().muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if dialog::primary(ui, "Open")
                            .accessible_name("Open result")
                            .clicked()
                        {
                            chosen = Some((self.selected, None));
                        }
                        if dialog::touch_icon_button(ui, Icon::AppWindow, "Open in new tab", true)
                            .clicked()
                        {
                            chosen = Some((self.selected, Some(menu::PageOpen::NewTab)));
                        }
                    });
                });
            });
        chosen
    }

    fn combined(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        actions: &[palette::Item],
        height: f32,
        toolbar::Controls { step, enter, .. }: toolbar::Controls,
        reset: bool,
    ) -> Option<Combined> {
        let all = self.scope == Scope::All;
        let rows = self.results.as_deref().filter(|_| all).unwrap_or_default();
        let action_ids = palette::matches(&self.query, actions);
        let count = rows.len() + action_ids.len();
        if count == 0 {
            message(
                ui,
                "No matches",
                self.error.as_deref().unwrap_or("Try a different search."),
            );
            return None;
        }
        // Keep matches from both categories above the fold and preserve
        // each category's ranking as the query narrows.
        let top = if action_ids.is_empty() {
            rows.len()
        } else {
            rows.len().min(3)
        };
        let first_actions = if top == rows.len() {
            action_ids.len()
        } else {
            action_ids.len().min(3)
        };
        self.mixed_index = (self.mixed_index as isize + step).rem_euclid(count as isize) as usize;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("all-search-results")
            .max_height(height)
            .auto_shrink([false, true]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let mut chosen = None;
        scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = RESULT_GAP;
            let mut index = 0;
            for (commands, range) in [
                (false, 0..top),
                (true, 0..first_actions),
                (false, top..rows.len()),
                (true, first_actions..action_ids.len()),
            ] {
                if range.is_empty() {
                    continue;
                }
                ui.weak(if commands { "Actions" } else { "Pages" });
                for i in range {
                    let selected = self.mixed_index == index;
                    let row = if commands {
                        let (action, name, _) = &actions[action_ids[i]];
                        let response = ui
                            .push_id(("command", action.label()), |ui| {
                                ui.add(
                                    Button::new((
                                        theme::icon(ui, action.icon(), 17.)
                                            .tint(theme::palette().accent),
                                        name.as_str(),
                                        egui::Atom::grow(),
                                    ))
                                    .min_size(vec2(ui.available_width(), 44.))
                                    .truncate()
                                    .selected(selected)
                                    .frame_when_inactive(false),
                                )
                                .accessible_name(name)
                            })
                            .inner;
                        if response.clicked() || selected && enter.is_some() {
                            chosen = Some(Combined::Command(*action));
                        }
                        response
                    } else {
                        let hit = &rows[i];
                        let response = ui
                            .push_id(hit.key(), |ui| search_row(ui, w, &hit.hit, selected))
                            .inner;
                        let mode = menu::page_shortcut(&response);
                        if mode.is_some() || response.clicked() || selected && enter.is_some() {
                            chosen = Some(Combined::Page(
                                i,
                                mode.or_else(|| {
                                    (selected && enter == Some(true))
                                        .then_some(menu::PageOpen::NewTab)
                                }),
                            ));
                        }
                        response
                    };
                    if selected && step != 0 {
                        row.scroll_to_me(None);
                    }
                    index += 1;
                }
            }
        });
        chosen
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        reset: bool,
        stepped: bool,
    ) -> Option<(usize, Option<menu::PageOpen>)> {
        let hits = self.results.as_deref().unwrap_or_default();
        let mut chosen = None;
        let recent = self.query.trim().is_empty();
        let count = hits.len();
        Frame::new().inner_margin(LIST_INSET).show(ui, |ui| {
            let (title, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), LIST_HEADING), Sense::hover());
            let heading = if recent { "Recent pages" } else { "Results" };
            ui.painter().text(
                title.left_center() + vec2(9., -1.),
                Align2::LEFT_CENTER,
                heading,
                bold(12.5),
                theme::palette().muted,
            );
            ui.painter().text(
                title.right_center() - vec2(9., 1.),
                Align2::RIGHT_CENTER,
                format!(
                    "{} / {count}{}",
                    self.selected + 1,
                    if count == SEARCH_LIMIT { "+" } else { "" }
                ),
                FontId::proportional(12.5),
                theme::palette().muted,
            );
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("search-matches")
                .auto_shrink([false, true]);
            if reset {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            let moved = !stepped
                && ui.input(|i| !i.has_touch_screen() && i.pointer.delta() != egui::Vec2::ZERO);
            scroll.max_height(ui.available_height()).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = RESULT_GAP;
                for (i, hit) in hits.iter().enumerate() {
                    let row = ui
                        .push_id(hit.key(), |ui| {
                            search_row(ui, w, &hit.hit, i == self.selected)
                        })
                        .inner;
                    if moved && row.hovered() && self.selected != i {
                        self.selected = i;
                        ui.ctx().request_repaint();
                    }
                    if stepped && i == self.selected {
                        row.scroll_to_me(None);
                    }
                    let destination = menu::page_shortcut(&row);
                    if destination.is_some() || row.clicked() {
                        chosen = Some((i, destination));
                    }
                }
            });
        });
        chosen
    }
}

// FTS indexes a layout as one row. Once it has matched, reveal the
// individual text or file inside that row, even in a hidden tab.
fn matching_panel_block(layout: &crate::model::Block, query: &str) -> Option<Id> {
    if query.trim().is_empty() {
        return None;
    }
    let panels = layout.widget.as_ref()?.panels();
    if panels.is_empty() {
        return None;
    }
    let query = query.to_lowercase();
    let contains = |s: &str| {
        let text = s.to_lowercase();
        query.split_whitespace().all(|term| text.contains(term))
    };
    for panel in panels {
        for block in &panel.blocks {
            if contains(&crate::storage::searchable_text(block)) {
                return Some(matching_panel_block(block, &query).unwrap_or(block.id));
            }
        }
        if contains(&panel.title) {
            return panel.blocks.first().map(|b| b.id);
        }
    }
    None
}

fn rule(ui: &mut Ui) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0, theme::palette().line);
}

fn message(ui: &mut Ui, title: &str, description: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(25.0);
        ui.label(RichText::new(title).font(bold(15.0)));
        ui.add_space(5.0);
        ui.label(
            RichText::new(description)
                .size(13.5)
                .color(theme::palette().muted),
        );
        ui.add_space(27.0);
    });
}

fn search_row(
    ui: &mut Ui,
    workspace: &Workspace,
    hit: &SearchHit,
    selected: bool,
) -> egui::Response {
    let page = &workspace.pages[&hit.page];
    let title = page.display_title();
    let location = page
        .parent
        .and_then(|p| workspace.pages.get(&p))
        .map(|p| p.display_title())
        .or_else(|| {
            workspace
                .collections
                .values()
                .find(|db| db.records.contains_key(&page.id))
                .map(|db| db.name.as_str())
        });
    let preview = (hit.block.is_some() || hit.property.is_some())
        .then(|| hit.preview.split_whitespace().collect::<Vec<_>>().join(" "));
    let height = result_height(hit);
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let row = row
        .accessible_name(match &preview {
            Some(detail) => format!("{title} — {detail}"),
            None => title.to_owned(),
        })
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return row;
    }
    if selected || row.hovered() {
        ui.painter().rect_filled(
            rect,
            7,
            if selected {
                theme::palette().nav_selection
            } else {
                theme::palette().control
            },
        );
    }
    let tint = if selected {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    let center = rect.left_center();
    let y = center.y
        - if preview.is_some() {
            RESULT_TITLE_RISE
        } else {
            0.0
        };
    let icon_center = egui::pos2(center.x + 21.0, y);
    page_icons::image(ui, page.icon.as_deref(), Icon::FileText, 17.0, tint)
        .paint_at(ui, Rect::from_center_size(icon_center, vec2(17.0, 17.0)));
    let start = rect.left() + 42.0;
    let end = rect.right() - 33.0;
    let width = (end - start).max(1.0);
    let line = |text: &str, size, color, max_width| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            FontId::proportional(size),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_width);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let paint = |x, y, galley: std::sync::Arc<egui::Galley>| {
        ui.painter().galley(
            egui::pos2(x, y - galley.size().y / 2.0),
            galley,
            theme::palette().muted,
        );
    };
    let location_width = if let Some(name) = location.filter(|_| width > 160.0) {
        let galley = line(name, 12.5, theme::palette().muted, width * 0.37);
        let w = galley.size().x;
        paint(end - w, y, galley);
        w + 14.0
    } else {
        0.0
    };
    paint(
        start,
        y,
        line(title, 15.0, theme::palette().ink, width - location_width),
    );
    if let Some(preview) = preview {
        paint(
            start,
            y + 20.0,
            line(&preview, 13.0, theme::palette().muted, width),
        );
    }
    if selected {
        theme::icon(ui, Icon::Return, 15.0)
            .tint(theme::palette().accent)
            .paint_at(
                ui,
                Rect::from_center_size(rect.right_center() - vec2(17.0, 0.0), vec2(15.0, 15.0)),
            );
    }
    row
}

fn shortcuts(ui: &mut Ui, picking: bool) {
    Frame::new()
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let key = |ui: &mut Ui, label: &str, icon: Option<Icon>| {
                    let width = if label.is_empty() {
                        20.0
                    } else {
                        12.0 + 6.0 * label.len() as f32
                    };
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
                    ui.painter().rect(
                        rect,
                        4,
                        theme::palette().control,
                        Stroke::new(1.0, theme::palette().line),
                        egui::StrokeKind::Inside,
                    );
                    if let Some(icon) = icon {
                        theme::icon(ui, icon, 13.0)
                            .tint(theme::palette().nav_text)
                            .paint_at(ui, rect.shrink(3.5));
                    } else {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            label,
                            FontId::proportional(11.5),
                            theme::palette().nav_text,
                        );
                    }
                };
                let label = |ui: &mut Ui, text| {
                    ui.label(RichText::new(text).size(12.5).color(theme::palette().muted));
                };
                key(ui, "", Some(Icon::ArrowUp));
                key(ui, "", Some(Icon::ArrowDown));
                label(ui, "Navigate");
                ui.add_space(14.0);
                if picking {
                    if ui.available_width() > 130. {
                        key(ui, "Tab", None);
                        label(ui, "or");
                    }
                    key(ui, "Enter", None);
                    label(ui, "Choose");
                    if ui.available_width() > 176. {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            label(ui, "Dismiss suggestions");
                            key(ui, "Esc", None);
                        });
                    }
                    return;
                }
                key(ui, "Enter", None);
                label(ui, "Open");
                if ui.available_width() > 164.0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        label(ui, "Open in new tab");
                        key(ui, "", Some(Icon::Return));
                        key(ui, "Ctrl", None);
                    });
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Event;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            modifiers,
            pressed: true,
            repeat: false,
            physical_key: None,
        }
    }

    #[test]
    fn layout_hits_reveal_the_matching_block_in_an_inactive_tab() {
        use crate::model::{Block, BlockKind, RichText};
        let mut text = Block::of(BlockKind::Paragraph);
        text.text = RichText::from_plain("Field notes");
        let id = text.id;
        let layout = Block::in_layout(vec![text]);
        assert_eq!(matching_panel_block(&layout, "fiELd no"), Some(id));
        assert_eq!(matching_panel_block(&layout, "absent"), None);
    }

    #[test]
    fn reopening_search_reuses_indexes_until_workspace_mutation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("cached"), None, true)?;
        let mut search = Search {
            query: "Bindery".into(),
            ..Default::default()
        };
        assert!(!app.search_results(&mut search)?.is_empty());
        let visibility = app.search_cache.visibility.as_ref().unwrap().hidden.clone();
        assert!(app.search_cache.properties.is_some());
        let mut reopened = Search {
            query: "Budget".into(),
            ..Default::default()
        };
        app.search_results(&mut reopened)?;
        assert!(std::sync::Arc::ptr_eq(
            &visibility,
            &app.search_cache.visibility.as_ref().unwrap().hidden
        ));
        app.mark_dirty();
        assert!(app.search_cache.visibility.is_none() && app.search_cache.properties.is_none());
        Ok(())
    }

    #[test]
    fn search_finds_displayed_and_computed_record_values_across_views() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("properties.sqlite3"), None, true)?;
        let recipe = app.recent_page.unwrap();
        let mut search = Search::default();
        search.results = Some(app.search_results(&mut search)?);
        assert!(app.search_cache.properties.is_none());
        for (query, expected) in [
            ("€80", "Budget · €80"),
            ("48", "Spent · €48"),
            ("€32", "Left · €32"),
            ("prog in", "Status · In progress"),
            ("bindery", "Suppliers · The Bindery"),
        ] {
            search.query = query.into();
            let hits = app.search_results(&mut search)?;
            let hit = hits
                .iter()
                .map(|r| &r.hit)
                .find(|h| h.page == recipe && h.property.is_some())
                .unwrap();
            assert_eq!(hit.preview, expected);
            assert!(hit.block.is_none());
        }
        let supplier = app
            .workspace
            .pages
            .values_mut()
            .find(|p| p.title == "The Bindery")
            .unwrap();
        supplier.title = "Westside".into();
        app.search = Some(search);
        app.mark_dirty();
        assert!(app.flush());
        let mut search = app.search.take().unwrap();
        assert!(search.results.is_none() && app.search_cache.properties.is_none());
        assert!(
            !app.search_results(&mut search)?
                .iter()
                .map(|r| &r.hit)
                .any(|hit| hit.page == recipe && hit.property.is_some())
        );
        search.query = "Westside".into();
        assert!(
            app.search_results(&mut search)?
                .iter()
                .map(|r| &r.hit)
                .any(|hit| hit.page == recipe && hit.preview == "Suppliers · Westside")
        );
        Ok(())
    }

    #[test]
    fn opening_a_property_reveals_it_only_on_the_selected_record_tab() -> Result<()> {
        use crate::database::{PropertyKind, Value};
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("reveal.sqlite3"), None, false)?;
        let mut db = Collection::new("Trips");
        let region = db.add_property("Region", PropertyKind::Text);
        db.properties.last_mut().unwrap().hidden_in_record = true;
        let owner = db.add_record(&mut app.workspace.pages, "Weekend");
        db.records
            .get_mut(&owner)
            .unwrap()
            .insert(region, Value::Text("Glacier".into()));
        app.workspace.collections.insert(db.id, db);
        app.mark_dirty();
        assert!(app.flush());
        let before = app.workspace.clone();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        app.start_search(&ctx);
        for events in [
            vec![],
            vec![Event::Text("Glacier".into())],
            vec![key(Key::Enter, Modifiers::COMMAND)],
        ] {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |_| app.search_dialog(&ctx),
            )
            .drop_without_applying_deltas();
        }
        assert_eq!(app.route(), Route::Page(owner));
        assert_eq!(app.tabs.items.len(), 2);
        let region_visible = |app: &mut Notebook| {
            let output = ctx.run_ui(Default::default(), |ui| {
                app.tabs
                    .current_mut()
                    .databases
                    .record_properties(ui, &mut app.workspace, owner);
            });
            let found = output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text == "Region"));
            output.drop_without_applying_deltas();
            found
        };
        assert!(region_visible(&mut app));
        assert_eq!(app.workspace, before);
        app.navigate(Route::Trash);
        app.navigate(Route::Page(owner));
        assert!(!region_visible(&mut app));
        Ok(())
    }

    #[test]
    fn phone_preview_supports_touch_navigation_and_opening_a_new_tab() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("phone.sqlite3"), None, false)?;
        app.workspace.add_page("Garden 1", None);
        app.workspace.add_page("Garden 2", None);
        app.mark_dirty();
        assert!(app.flush());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        app.start_search(&ctx);
        app.search
            .as_mut()
            .unwrap()
            .set_query(&ctx, "Garden".into());
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(320., 568.));
        let frame = |app: &mut Notebook, events, label: &str| {
            let out = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |_| app.search_dialog(&ctx),
            );
            let bounds = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    if node.label() != Some(label) {
                        return None;
                    }
                    let b = node.bounds()?;
                    Some(Rect::from_min_max(
                        egui::pos2(b.x0 as f32, b.y0 as f32),
                        egui::pos2(b.x1 as f32, b.y1 as f32),
                    ))
                });
            out.drop_without_applying_deltas();
            bounds
        };
        let tap = |app: &mut Notebook, label: &str| {
            for _ in 0..2 {
                frame(app, vec![], "");
            }
            let rect = frame(app, vec![], label).unwrap_or_else(|| panic!("No {label}"));
            assert!(screen.contains_rect(rect), "{label} {rect:?}");
            assert!(rect.height() >= 40., "{label} {rect:?}");
            let pos = rect.center();
            for pressed in [true, false] {
                let phase = if pressed {
                    egui::TouchPhase::Start
                } else {
                    egui::TouchPhase::End
                };
                let mut events = vec![Event::Touch {
                    device_id: egui::TouchDeviceId(1),
                    id: egui::TouchId(1),
                    phase,
                    pos,
                    force: None,
                }];
                if pressed {
                    events.push(Event::PointerMoved(pos));
                }
                events.push(Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                });
                // Match egui-winit: the pointer vanishes on lift, so the
                // next tap starts without hovering over the previous row.
                if !pressed {
                    events.push(Event::PointerGone);
                }
                frame(app, events, "");
            }
        };
        tap(&mut app, "Search filters");
        tap(&mut app, "Content type type:");
        tap(&mut app, "Pages type:page");
        assert_eq!(app.search.as_ref().unwrap().query, "Garden type:page ");
        tap(&mut app, "Toggle preview");
        assert_eq!(app.search.as_ref().unwrap().preview, Some(true));
        tap(&mut app, "Next result");
        let search = app.search.as_ref().unwrap();
        assert_eq!(search.selected, 1);
        let selected = search.results.as_ref().unwrap()[1].hit.page;
        tap(&mut app, "Open in new tab");
        assert!(app.search.is_none());
        assert_eq!(app.route(), Route::Page(selected));
        assert_eq!(app.tabs.items.len(), 2);
        Ok(())
    }

    #[test]
    fn ai_search_is_opt_in_preserves_the_original_query_and_requires_submit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("search.sqlite3"), None, false)?;
        let route = app.route();
        for size in [vec2(320., 568.), vec2(736., 300.), vec2(1260., 820.)] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.enable_accesskit();
            app.start_search(&ctx);
            let frame = |app: &mut Notebook, events, label: &str| {
                let out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |_| app.search_dialog(&ctx),
                );
                let result = out
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .find_map(|(_, node)| {
                        if node.label() != Some(label) {
                            return None;
                        }
                        let b = node.bounds()?;
                        Some(Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        ))
                    });
                out.drop_without_applying_deltas();
                result
            };
            let click = |app: &mut Notebook, name: &str| {
                frame(app, vec![], "");
                frame(app, vec![], "");
                let bounds = frame(app, vec![], name).unwrap_or_else(|| panic!("Missing {name}"));
                assert!(screen.contains_rect(bounds), "{name}: {bounds:?}");
                let pos = bounds.center();
                for pressed in [true, false] {
                    frame(
                        app,
                        vec![
                            Event::PointerMoved(pos),
                            Event::PointerButton {
                                pos,
                                pressed,
                                button: egui::PointerButton::Primary,
                                modifiers: Modifiers::NONE,
                            },
                        ],
                        "",
                    );
                }
            };
            frame(&mut app, vec![], "");
            assert!(frame(&mut app, vec![], "Ask AI").is_none());
            crate::app::ai::enable_for_test(&ctx);
            click(&mut app, "Ask AI");
            frame(&mut app, vec![key(Key::Enter, Modifiers::NONE)], "");
            assert_eq!(app.search.as_ref().unwrap().question.as_deref(), Some(""));
            click(&mut app, "Back to search");
            frame(&mut app, vec![Event::Text("Garden".into())], "");
            click(&mut app, "Ask AI");
            frame(&mut app, vec![Event::Text(" notes?".into())], "");
            let search = app.search.as_ref().unwrap();
            assert_eq!(search.query, "Garden");
            assert_eq!(search.question.as_deref(), Some("Garden notes?"));
            if size.x <= 320. {
                click(&mut app, "Submit question");
            } else {
                frame(&mut app, vec![key(Key::Enter, Modifiers::NONE)], "");
            }
            assert!(app.search.is_none());
            assert_eq!(app.route(), route);
        }
        Ok(())
    }

    #[test]
    fn compact_preview_shortcut_and_save_keep_keyboard_navigation_intact() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        let mut app = Notebook::open(&path, None, false)?;
        app.workspace.add_page("Seed 1", None);
        app.workspace.add_page("Seed 2", None);
        app.mark_dirty();
        assert!(app.flush());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(520., 420.))),
                    ..Default::default()
                },
                |_| app.search_dialog(&ctx),
            )
            .drop_without_applying_deltas();
        };
        app.start_search(&ctx);
        frame(&mut app, vec![Event::Text("type:page Seed".into())]);
        frame(&mut app, vec![key(Key::Space, Modifiers::COMMAND)]);
        frame(&mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        let search = app.search.as_ref().unwrap();
        assert_eq!(search.selected, 1);
        assert_eq!(search.detail.as_ref().unwrap().0, 1);
        assert_eq!(search.query, "type:page Seed");
        frame(&mut app, vec![key(Key::S, Modifiers::COMMAND)]);
        frame(&mut app, vec![]);
        frame(&mut app, vec![Event::Text("Garden".into())]);
        frame(&mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        frame(&mut app, vec![]);
        assert!(app.search.as_ref().unwrap().form.is_none());
        let item = app.workspace.library.searches.values().next().unwrap();
        assert_eq!(item.name, "Garden");
        assert_eq!(item.query, "type:page Seed");
        assert!(ctx.memory(|m| m.has_focus(entry())));
        Ok(())
    }

    #[test]
    fn arrows_keep_focus_wrap_ignore_hidden_and_open_the_selected_block() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("search.sqlite3"), None, false)?;
        let hidden = app.workspace.add_page("Hidden", None);
        app.workspace.add_page("Seed hidden", Some(hidden));
        app.workspace.pages.get_mut(&hidden).unwrap().trashed = true;
        for i in 0..10 {
            app.workspace.add_page(format!("Seed {i}"), None);
        }
        let match_id = app.workspace.add_page("Garden", None);
        let block = &mut app.workspace.pages.get_mut(&match_id).unwrap().blocks[0];
        block.text = crate::model::RichText::from_plain("Seed packets");
        let block_id = block.id;
        app.mark_dirty();
        assert!(app.flush());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, events: Vec<Event>| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(520.0, 420.0))),
                    events,
                    ..Default::default()
                },
                |_| app.search_dialog(&ctx),
            )
            .drop_without_applying_deltas();
        };
        app.start_search(&ctx);
        frame(&mut app, vec![]);
        frame(&mut app, vec![Event::Text("See".into())]);
        frame(&mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(app.search.as_ref().unwrap().selected, 1);
        frame(&mut app, vec![Event::Text("d".into())]);
        let search = app.search.as_ref().unwrap();
        assert_eq!((search.query.as_str(), search.selected), ("Seed", 0));
        assert_eq!(search.results.as_ref().unwrap().len(), 11);
        frame(&mut app, vec![key(Key::ArrowUp, Modifiers::NONE)]);
        assert_eq!(app.search.as_ref().unwrap().selected, 10);
        assert!(ctx.memory(|m| m.has_focus(egui::Id::unique("search-dialog").with("query"))));
        frame(&mut app, vec![key(Key::Enter, Modifiers::COMMAND)]);
        assert!(app.search.is_none());
        assert_eq!(app.route(), Route::Page(match_id));
        assert_eq!(app.tabs.items.len(), 2);
        assert_eq!(
            app.tabs.current().editor.selection().unwrap().focus.block,
            block_id
        );
        app.start_search(&ctx);
        frame(&mut app, vec![]);
        frame(
            &mut app,
            vec![
                Event::Text("missing".into()),
                key(Key::ArrowUp, Modifiers::NONE),
                key(Key::Enter, Modifiers::NONE),
            ],
        );
        assert!(app.search.is_some());
        frame(&mut app, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(app.search.is_none());
        Ok(())
    }
}
