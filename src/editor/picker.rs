//! Searchable block controls keep the query fixed above the scrolling results.
use super::*;
use egui::{Button, Popup, Response, RichText as Label};

#[derive(Clone, Default)]
struct Search {
    query: String,
    cursor: usize,
}

pub(crate) fn uses_local_undo(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|focused| {
        ctx.data(|d| d.get_temp::<bool>(focused.with("local-undo")))
            .unwrap_or(false)
    })
}

pub(super) fn remember_local_undo(ui: &Ui, field: &Response) {
    ui.data_mut(|d| d.insert_temp(field.id.with("local-undo"), true));
}

pub(crate) fn searchable<T: Copy>(
    trigger: &Response,
    hint: &str,
    options: impl FnOnce(&str) -> Vec<T>,
    row: impl Fn(&mut Ui, T) -> Response,
) -> Option<T> {
    let id = trigger.id.with("picker-state");
    let field_id = id.with("query");
    let mut chosen = None;
    let popup = Popup::menu(trigger)
        .style(menu::style)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .gap(4.0)
        .show(|ui| {
            ui.spacing_mut().interact_size.y = menu::row_size(ui).y;
            ui.set_width((ui.ctx().content_rect().width() - 24.).clamp(180., 248.));
            let stored = ui.data(|d| d.get_temp::<Search>(id));
            let fresh = stored.is_none();
            let mut search = stored.unwrap_or_default();
            if fresh {
                ui.memory_mut(|m| m.request_focus(field_id));
            }
            let (up, down, enter) = if !fresh && ui.memory(|m| m.has_focus(field_id)) {
                ui.input_mut(|i| {
                    (
                        i.consume_key(Modifiers::NONE, Key::ArrowUp),
                        i.consume_key(Modifiers::NONE, Key::ArrowDown),
                        i.consume_key(Modifiers::NONE, Key::Enter),
                    )
                })
            } else {
                (false, false, false)
            };
            let field = ui
                .add(theme::search_field(&mut search.query, hint).id(field_id))
                .accessible_name(hint);
            // During a popup's sizing pass egui disables the widget. Restore
            // its focus after registration so it receives the first key.
            if fresh && !field.has_focus() {
                field.request_focus();
            }
            if field.has_focus() {
                remember_local_undo(ui, &field);
                block_field(&field);
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        field_id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            ..Default::default()
                        },
                    )
                });
            }
            let options = options(&search.query.trim().to_lowercase());
            if field.changed() {
                search.cursor = 0;
            }
            if up {
                search.cursor = search.cursor.saturating_sub(1);
            }
            if down {
                search.cursor += 1;
            }
            search.cursor = search.cursor.min(options.len().saturating_sub(1));
            ui.separator();
            if options.is_empty() {
                ui.weak("No matches");
            } else {
                if enter {
                    chosen = Some(options[search.cursor]);
                }
                let height = menu::row_size(ui).y;
                let stride = height + ui.spacing().item_spacing.y;
                let max_height = (ui.ctx().content_rect().height() - 140.).max(height);
                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((7.0 * stride - ui.spacing().item_spacing.y).min(max_height));
                if fresh || field.changed() {
                    scroll = scroll.vertical_scroll_offset(0.0);
                } else if up || down {
                    scroll = scroll
                        .vertical_scroll_offset(search.cursor.saturating_sub(3) as f32 * stride);
                }
                scroll.show_rows(ui, height, options.len(), |ui, visible| {
                    for i in visible {
                        let response = row(ui, options[i]);
                        if response.clicked() {
                            chosen = Some(options[i]);
                        }
                        if i == search.cursor
                            && (!search.query.is_empty() || up || down || search.cursor != 0)
                        {
                            let _ = response.highlight();
                        }
                    }
                });
            }
            if chosen.is_some() {
                ui.close();
            } else {
                ui.data_mut(|d| d.insert_temp(id, search));
            }
        });
    if popup.is_none() || chosen.is_some() {
        trigger.ctx.data_mut(|d| d.remove::<Search>(id));
    }
    chosen
}

pub(super) fn languages(query: &str) -> Vec<Language> {
    let mut values: Vec<_> = Language::ALL
        .into_iter()
        .filter(|language| language.matches(query))
        .collect();
    if !query.is_empty() {
        values.sort_by_cached_key(|language| {
            let label = language.label().to_lowercase();
            (
                label != query,
                !language.exact_match(query),
                !label.starts_with(query),
            )
        });
    }
    values
}

pub(super) fn language(ui: &mut Ui, current: &mut Language) -> bool {
    let label_width = ui
        .painter()
        .layout_no_wrap(
            current.label().to_owned(),
            egui::FontId::proportional(13.5),
            theme::palette().ink,
        )
        .size()
        .x;
    let width = (ui.available_width() - 70.0).clamp(48.0, (label_width + 44.0).clamp(74.0, 248.0));
    let button = Button::new((Label::new(current.label()).size(13.5), egui::Atom::grow()))
        .right_text(theme::icon(ui, Icon::ChevronDown, 14.0).tint(theme::palette().muted))
        .frame_when_inactive(false)
        .min_size(vec2(width, 28.0))
        .truncate();
    let trigger = ui
        .add_sized(vec2(width, 28.0), button)
        .accessible_name("Code language")
        .on_hover_text(current.label());
    if let Some(selected) = searchable(&trigger, "Find a language", languages, |ui, language| {
        menu::choice(ui, language == *current, language.label())
    }) {
        *current = selected;
        return true;
    }
    false
}

pub(crate) fn embed_targets<'a>(
    names: &'a [PageLink],
    owner: Id,
    query: &str,
    databases: bool,
) -> Vec<&'a PageLink> {
    PageCatalog { owner, names }.targets(&query.trim().to_lowercase(), true, databases)
}

impl<'a> PageCatalog<'a> {
    fn targets(self, query: &str, embed: bool, databases: bool) -> Vec<&'a PageLink> {
        let compact = query.split_whitespace().collect::<String>();
        let len = compact.chars().count();
        let mut matches = self
            .names
            .iter()
            .filter(|p| (databases || !p.database) && p.id != self.owner)
            .filter_map(|p| {
                let title = p.title.to_lowercase();
                let rank = if p.mind_map && matches!(compact.as_str(), "mind" | "map" | "mindmap") {
                    crate::fuzzy::Rank::Exact
                } else {
                    crate::fuzzy::rank(&title, query, &compact, len, false)?
                };
                Some(((rank, embed && !p.mind_map, title), p))
            })
            .collect::<Vec<_>>();
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        matches.into_iter().map(|(_, page)| page).collect()
    }
}

pub(super) fn page_link(
    ui: &mut Ui,
    catalog: PageCatalog<'_>,
    target: &mut Option<Id>,
    linked: Option<&PageLink>,
    open_picker: bool,
    locked: bool,
    selection: Option<&[Id]>,
) -> (Option<EditorAction>, bool) {
    let mut open = None;
    let embed = selection.is_some();
    let mut choose = false;
    let change = if embed {
        "Change embedded page"
    } else {
        "Change linked page"
    };
    let icon = if embed {
        Icon::Glyph("panels-top-left")
    } else {
        Icon::FileSymlink
    };
    let trigger = if let Some(page) = linked {
        let icon = crate::page_icons::image(
            ui,
            page.icon.as_deref(),
            page.fallback_icon(),
            16.0,
            theme::palette().muted,
        );
        let link =
            theme::icon(ui, Icon::Glyph("arrow-up-right"), 14.).tint(theme::palette().accent);
        let name = if embed {
            Label::new(&page.title)
                .font(theme::bold(14.))
                .color(theme::palette().ink)
        } else {
            Label::new(&page.title).color(theme::palette().accent)
        };
        let gap = ui.spacing().item_spacing.x;
        let scope_width = if ui.available_width() < 292. {
            30.
        } else {
            96.
        };
        let tools = if locked {
            0.
        } else if embed {
            30. + scope_width + 2. * gap
        } else {
            30. + gap
        };
        let width = (ui.available_width() - tools).max(30.);
        let button = ui
            .scope(|ui| {
                ui.set_max_width(width);
                let button = if embed {
                    Button::new((icon, name, link, egui::Atom::grow()))
                } else {
                    Button::new((icon, name, link))
                };
                ui.add(
                    button
                        .min_size(vec2(if embed { width } else { 0. }, 30.))
                        .frame_when_inactive(false)
                        .truncate(),
                )
            })
            .inner
            .accessible_name(format!("Open {}", page.title))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if !embed {
            page.preview(&button, None);
        }
        open = page_button(&button, page.id);
        if locked {
            return (open, false);
        }
        if let Some(ids) = selection {
            let label = match ids.len() {
                0 => "Blocks…".into(),
                1 => "1 block".into(),
                n => format!("{n} blocks"),
            };
            let tint = if ids.is_empty() {
                theme::palette().muted
            } else {
                theme::palette().accent
            };
            let icon = theme::icon(ui, Icon::Glyph("blocks"), 15.).tint(tint);
            let button = if scope_width == 30. {
                Button::image(icon)
            } else {
                Button::new((icon, Label::new(label).color(tint)))
            };
            choose = ui
                .add_sized(
                    [scope_width, 30.],
                    button.frame_when_inactive(false).truncate(),
                )
                .accessible_name("Choose blocks to embed")
                .on_hover_text("Choose blocks to embed")
                .clicked();
        }
        ui.add(
            Button::new(theme::icon(ui, Icon::ChevronDown, 15.0).tint(theme::palette().muted))
                .min_size(vec2(30., 30.))
                .frame_when_inactive(false),
        )
        .accessible_name(change)
        .on_hover_text(change)
    } else {
        if locked {
            ui.horizontal(|ui| {
                ui.add(theme::icon(ui, icon, 16.0).tint(theme::palette().muted));
                ui.weak(if target.is_some() {
                    "Page unavailable"
                } else if embed {
                    "No page embedded"
                } else {
                    "No page linked"
                });
            });
            return (None, false);
        }
        let label = if target.is_some() {
            "Page unavailable · Choose another"
        } else if embed {
            "Choose a page or mind map"
        } else {
            "Choose a page"
        };
        ui.add(
            Button::new((
                theme::icon(ui, icon, 16.0).tint(theme::palette().muted),
                label,
            ))
            .right_text(theme::icon(ui, Icon::ChevronDown, 15.0).tint(theme::palette().muted))
            .truncate(),
        )
        .accessible_name(label)
    };
    if open_picker {
        Popup::open_id(ui.ctx(), Popup::default_response_id(&trigger));
    }
    if let Some(page) = searchable(
        &trigger,
        if embed {
            "Find a page or mind map"
        } else {
            "Find a page"
        },
        |query| catalog.targets(query, embed, false),
        |ui, page| {
            let icon = crate::page_icons::image(
                ui,
                page.icon.as_deref(),
                page.fallback_icon(),
                16.0,
                theme::palette().muted,
            );
            let selected = *target == Some(page.id);
            if page.mind_map {
                let kind = Label::new("Mind map")
                    .size(12.)
                    .color(theme::palette().muted);
                menu::option(
                    ui,
                    selected,
                    (icon, page.title.as_str(), egui::Atom::grow(), kind),
                    &page.title,
                )
            } else {
                menu::option(ui, selected, (icon, page.title.as_str()), &page.title)
            }
            .on_hover_text(&page.title)
        },
    ) {
        *target = Some(page.id);
    }
    (open, choose)
}

impl PageLink {
    pub(super) fn fallback_icon(&self) -> Icon {
        if self.database {
            Icon::Table
        } else if self.mind_map {
            Icon::Glyph("git-fork")
        } else {
            Icon::FileText
        }
    }

    pub(super) fn inline_link(&self) -> Link {
        if self.database {
            Link::Database(self.id)
        } else {
            Link::Page(self.id)
        }
    }

    pub(crate) fn preview(&self, response: &Response, target: Option<Id>) {
        response.clone().on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(300.);
            ui.horizontal(|ui| {
                ui.add(crate::page_icons::image(
                    ui,
                    self.icon.as_deref(),
                    self.fallback_icon(),
                    16.,
                    theme::palette().accent,
                ));
                ui.add(egui::Label::new(Label::new(&self.title).font(theme::bold(14.))).truncate());
            });
            let mut lines = self
                .captions()
                .iter()
                .filter(|(id, _)| target.is_none_or(|t| t == *id))
                .take(3)
                .peekable();
            if lines.peek().is_some() {
                ui.separator();
            }
            for (_, snippet) in lines {
                ui.add(
                    egui::Label::new(
                        Label::new(snippet)
                            .size(13.)
                            .color(theme::palette().nav_text),
                    )
                    .wrap(),
                );
            }
        });
    }
}

pub(super) fn link_preview(response: &Response, names: &[PageLink], link: &Link, locked: bool) {
    if locked || response.ctx.input(|i| i.modifiers.command) {
        response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let item = match link {
        Link::Page(id) | Link::Database(id) => names
            .iter()
            .find(|p| p.id == *id && p.database == matches!(link, Link::Database(_)))
            .map(|page| (page, None)),
        Link::Block(block) => names
            .iter()
            .find(|p| p.has_block(*block))
            .map(|page| (page, Some(*block))),
        Link::Url(url) => {
            response.clone().on_hover_text(url);
            return;
        }
    };
    if let Some((p, target)) = item {
        p.preview(response, target);
    }
}

pub(super) fn block_link(
    ui: &mut Ui,
    names: &[PageLink],
    query: &str,
    enter: bool,
) -> Option<(String, Option<Link>)> {
    let needle = query.trim().to_lowercase();
    let mut hits = names
        .iter()
        .flat_map(|p| p.captions().iter().map(move |(id, label)| (p, *id, label)))
        .filter(|(p, _, label)| {
            label.to_lowercase().contains(&needle) || p.title.to_lowercase().contains(&needle)
        })
        .peekable();
    if hits.peek().is_none() {
        ui.weak("No matching blocks");
        return None;
    }
    let mut pick = None;
    egui::ScrollArea::vertical()
        .max_height(320.)
        .show(ui, |ui| {
            for (i, (page, id, label)) in hits.enumerate() {
                let row = ui
                    .push_id(id, |ui| {
                        crate::dialog::row(
                            ui,
                            Icon::Glyph("text-quote"),
                            &format!("{}  ·  {}", page.title, label),
                            i == 0,
                        )
                    })
                    .inner;
                page.preview(&row, Some(id));
                if row.clicked() || (i == 0 && enter) {
                    pick = Some((label.clone(), Some(Link::Block(id))));
                }
            }
        });
    pick
}
