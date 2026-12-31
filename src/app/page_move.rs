//! Search destinations without changing the page tree until a row is chosen.
use super::*;
use crate::fuzzy;
use egui::{FontId, Rect, Sense, vec2};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

fn id() -> egui::Id {
    egui::Id::unique("move-page-dialog")
}

struct Destination {
    id: Id,
    path: String,
    title_key: String,
    full_key: String,
}

fn destinations(workspace: &Workspace, source: Id) -> Vec<Destination> {
    let hidden = workspace.hidden_pages();
    let databases: BTreeMap<_, _> = workspace
        .collections
        .values()
        .flat_map(|db| db.records.keys().map(move |id| (*id, db)))
        .collect();
    let mut pages = Vec::new();
    for page in workspace.pages.values() {
        if page.id == source || hidden.contains(&page.id) {
            continue;
        }
        let ancestors = workspace.ancestors(page.id);
        if ancestors.contains(&source) {
            continue;
        }
        let root = ancestors.last().unwrap_or(&page.id);
        let path = databases
            .get(root)
            .map(|db| database_title(db))
            .into_iter()
            .chain(
                ancestors
                    .iter()
                    .rev()
                    .map(|id| workspace.item_name(*id).to_owned()),
            )
            .collect::<Vec<_>>()
            .join(" / ");
        let title_key = page.display_title().to_lowercase();
        let full_key = format!("{} {title_key}", path.to_lowercase());
        pages.push(Destination {
            id: page.id,
            path,
            title_key,
            full_key,
        });
    }
    pages.sort_unstable_by(|a, b| {
        (&a.title_key, &a.full_key, a.id).cmp(&(&b.title_key, &b.full_key, b.id))
    });
    pages
}

fn matches(pages: &[Destination], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..pages.len()).collect();
    }
    let terms: Vec<_> = query.split_whitespace().collect();
    let compact = terms.concat();
    let len = compact.chars().count();
    let rank = |text: &str| {
        let words = terms.len() > 1 && terms.iter().all(|term| text.contains(*term));
        fuzzy::rank(text, &query, &compact, len, words)
    };
    let mut ranked = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        if let Some(score) = rank(&page.title_key) {
            ranked.push((false, score, index));
        } else if !page.path.is_empty()
            && let Some(score) = rank(&page.full_key)
        {
            ranked.push((true, score, index));
        }
    }
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, index)| index).collect()
}

pub(super) struct MovePage {
    source: Id,
    query: String,
    pages: Option<Vec<Destination>>,
    matches: Vec<usize>,
    // Zero is the fixed root row. A filtered list starts at the first page.
    selected: usize,
    offset: f32,
}

impl MovePage {
    pub(super) fn open(ctx: &egui::Context, source: Id) -> Self {
        let field = id().with("query");
        egui::text_edit::TextEditState::default().store(ctx, field);
        // Reserve the first typed character before the editor sees it. Leave
        // the software keyboard closed until the user taps the search field.
        if !theme::touch(ctx) {
            ctx.memory_mut(|m| m.request_focus(field));
        }
        Self {
            source,
            query: String::new(),
            pages: None,
            matches: Vec::new(),
            selected: 0,
            offset: 0.,
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.pages = None;
    }

    fn show(&mut self, ui: &mut Ui, workspace: &Workspace, open: &mut bool) -> Option<Option<Id>> {
        let available = dialog::adaptive_available(ui.ctx());
        let touch = theme::touch(ui.ctx());
        let compact = available.y < 225.;
        ui.set_width(available.x.clamp(1., 510.));
        dialog::adaptive_form_style(ui);
        ui.spacing_mut().item_spacing.y = 4.;
        if !compact {
            dialog::heading(
                ui,
                "Move page",
                theme::icon(ui, Icon::FolderInput, 18.).tint(theme::palette().accent),
                open,
            );
        }
        let field = id().with("query");
        let typing = ui.input(|i| {
            i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Text(_) | egui::Event::Paste(_)))
        });
        if !touch || typing {
            ui.memory_mut(|m| {
                m.request_focus(field);
                m.move_focus(egui::FocusDirection::None);
            });
        }
        let (arrows, jumps, enter) = ui.input_mut(|i| {
            let mut count = |key| i.count_and_consume_key(Modifiers::NONE, key) as isize;
            (
                count(Key::ArrowDown) - count(Key::ArrowUp),
                count(Key::PageDown) - count(Key::PageUp),
                count(Key::Enter) > 0,
            )
        });
        let changed = ui
            .horizontal(|ui| {
                let control = if touch {
                    dialog::TOUCH_SIZE
                } else {
                    dialog::ICON_BUTTON_SIZE
                };
                let width = (ui.available_width() - control - ui.spacing().item_spacing.x).max(1.);
                let edit = ui
                    .add_sized(
                        [width, control],
                        theme::search_field(&mut self.query, "Find a page or parent…").id(field),
                    )
                    .accessible_name("Search destinations");
                if compact {
                    if dialog::touch_icon_button(ui, Icon::X, "Close", true).clicked() {
                        *open = false;
                    }
                } else if !self.query.is_empty() {
                    if dialog::touch_icon_button(ui, Icon::X, "Clear search", true).clicked() {
                        self.query.clear();
                        edit.request_focus();
                        return true;
                    }
                } else if dialog::touch_icon_button(ui, Icon::Search, "Find a page", true).clicked()
                {
                    edit.request_focus();
                }
                edit.changed()
            })
            .inner;

        let reset = changed || self.pages.is_none();
        let pages = self
            .pages
            .get_or_insert_with(|| destinations(workspace, self.source));
        if reset {
            self.matches = matches(pages, &self.query);
            self.selected = usize::from(!self.query.trim().is_empty());
            self.offset = 0.;
        }
        let owner = workspace.parent(self.source);
        let root_height = if touch { dialog::TOUCH_SIZE } else { 34. };
        let height = if touch { 52. } else { 46. };
        ui.spacing_mut().item_spacing.y = 2.;
        let stride = height + ui.spacing().item_spacing.y;
        let used = ui.next_widget_position().y - ui.min_rect().top() + root_height + 4.;
        let viewport = (available.y - used)
            .max(1.)
            .min(stride * pages.len().clamp(1, 10) as f32);
        let step = arrows + jumps * (viewport / stride).floor().max(1.) as isize;
        if step != 0 && (!self.matches.is_empty() || step < 0) {
            self.selected = self
                .selected
                .saturating_add_signed(step)
                .min(self.matches.len());
        }
        if row(
            ui,
            workspace,
            None,
            root_height,
            self.selected == 0,
            owner.is_none(),
        ) {
            return Some(None);
        }
        if enter {
            if self.selected == 0 {
                return Some(None);
            }
            if let Some(&index) = self.matches.get(self.selected - 1) {
                return Some(Some(pages[index].id));
            }
        }
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.next_widget_position().y,
            (1., theme::palette().line),
        );
        ui.add_space(2.);
        if self.matches.is_empty() {
            ui.vertical_centered(|ui| {
                ui.set_min_height(viewport);
                ui.add_space(8.);
                ui.weak(if pages.is_empty() {
                    "No other pages available."
                } else {
                    "No matching pages."
                });
            });
            return None;
        }
        let mut chosen = None;
        let mut list = egui::ScrollArea::vertical()
            .id_salt("destinations")
            .max_height(viewport)
            .min_scrolled_height(0.)
            .auto_shrink([false, false]);
        if reset || step != 0 {
            // Keyboard navigation can jump past every rendered row.
            let top = self.selected.saturating_sub(1) as f32 * stride;
            let offset = self.offset.max(top + height - viewport).min(top);
            list = list.vertical_scroll_offset(offset);
        }
        let result = list.show_rows(ui, height, self.matches.len(), |ui, visible| {
            for at in visible {
                let page = &pages[self.matches[at]];
                if row(
                    ui,
                    workspace,
                    Some(page),
                    height,
                    self.selected == at + 1,
                    owner == Some(page.id),
                ) {
                    chosen = Some(Some(page.id));
                }
            }
        });
        self.offset = result.state.clamped_offset().y;
        chosen
    }
}

fn row(
    ui: &mut Ui,
    workspace: &Workspace,
    item: Option<&Destination>,
    height: f32,
    selected: bool,
    current: bool,
) -> bool {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let page = item.and_then(|item| workspace.pages.get(&item.id));
    let title = page.map_or("Workspace root", |p| p.display_title());
    let path = item.map_or("", |p| p.path.as_str());
    let label = if path.is_empty() {
        title.to_owned()
    } else {
        format!("{title} — {path}")
    };
    let response = ui
        .interact(rect, id().with(item.map(|p| p.id)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current, &label));
    let response = response.on_hover_text(label);
    let colors = theme::palette();
    if selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            6,
            if selected {
                colors.nav_selection
            } else {
                colors.hover
            },
        );
    }
    let tint = if selected || current {
        colors.accent
    } else {
        colors.muted
    };
    let icon = if let Some(page) = page {
        page_icons::image(ui, page.icon.as_deref(), Icon::FileText, 17., tint)
    } else {
        theme::icon(ui, Icon::Folder, 17.).tint(tint)
    };
    icon.paint_at(
        ui,
        Rect::from_center_size(rect.left_center() + vec2(18., 0.), vec2(17., 17.)),
    );
    if current {
        theme::icon(ui, Icon::Check, 16.)
            .tint(colors.accent)
            .paint_at(
                ui,
                Rect::from_center_size(rect.right_center() - vec2(17., 0.), vec2(16., 16.)),
            );
    }
    let width = (rect.width() - if current { 72. } else { 46. }).max(1.);
    let layout = |text: &str, size, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.into(),
            FontId::proportional(size),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.painter().layout_job(job)
    };
    let paint = |galley: std::sync::Arc<egui::Galley>, offset| {
        ui.painter().galley(
            rect.left_center() + vec2(36., offset - galley.size().y / 2.),
            galley,
            colors.ink,
        );
    };
    paint(
        layout(title, 15., colors.ink),
        if path.is_empty() { 0. } else { -9. },
    );
    if !path.is_empty() {
        let mut location = layout(path, 12.5, colors.muted);
        if location.elided
            && let Some((_, parent)) = path.rsplit_once(" / ")
        {
            // When the whole path won't fit, keep the immediate parent visible.
            location = layout(&format!("… / {parent}"), 12.5, colors.muted);
        }
        paint(location, 10.);
    }
    response.clicked()
}

impl Notebook {
    pub(super) fn move_page_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.move_page.take() else {
            return;
        };
        let source = state.source;
        if !self.workspace.can_detach(source) || self.workspace.is_hidden(source) {
            return;
        }
        let mut open = true;
        let modal = egui::Modal::new(id())
            .frame(dialog::adaptive_frame(ctx))
            .backdrop_color(egui::Color32::from_black_alpha(144))
            .show(ctx, |ui| state.show(ui, &self.workspace, &mut open));
        if open && !modal.should_close() {
            let Some(target) = modal.inner else {
                self.move_page = Some(state);
                return;
            };
            if !target.is_some_and(|id| self.workspace.is_hidden(id))
                && self.workspace.set_parent(source, target)
                && let Some(parent) = target
            {
                self.collapsed.remove(&parent);
            }
        }
        ctx.memory_mut(|m| m.surrender_focus(id().with("query")));
        ctx.request_repaint();
    }
}
