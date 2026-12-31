use super::*;
use egui::{Frame, Stroke};

pub(in crate::app::ai) struct Content {
    doc: Option<markdown::Document>,
    cards: Vec<Card>,
    sources: Vec<Id>,
}

impl Content {
    // Keep a stopped reply readable, but never build actionable cards from
    // incomplete model output.
    pub(in crate::app::ai) fn interrupted(text: &str) -> Self {
        Self {
            doc: Some(markdown::parse(text)),
            cards: Vec::new(),
            sources: Vec::new(),
        }
    }

    pub(in crate::app::ai) fn new(text: &str, sources: Vec<Id>, app: &mut Notebook) -> Self {
        Self::parse(text, sources, || app.snapshot().workspace, false)
    }

    pub(in crate::app::ai) fn restored(
        text: &str,
        sources: Vec<Id>,
        capture: impl FnOnce() -> Arc<Workspace>,
    ) -> Self {
        // A fenced embed captures the workspace at reopen time. Ordinary
        // history can defer Markdown parsing until the line approaches view.
        if text.contains("```") || text.contains("~~~") {
            Self::parse(text, sources, capture, true)
        } else {
            Self {
                doc: None,
                cards: Vec::new(),
                sources,
            }
        }
    }

    fn parse(
        text: &str,
        mut sources: Vec<Id>,
        capture: impl FnOnce() -> Arc<Workspace>,
        restored: bool,
    ) -> Self {
        let doc = markdown::parse(text);
        let snapshot = doc.embeds().next().map(|_| capture());
        let mut seen: BTreeSet<Id> = doc.references().into_iter().collect();
        let cards = doc
            .embeds()
            .take(24)
            .map(|spec| {
                seen.extend(spec.id);
                let mut card = Card::new(spec.clone(), snapshot.as_ref().unwrap().clone());
                card.restored = restored;
                card
            })
            .collect();
        sources.retain(|id| seen.insert(*id));
        Self {
            doc: Some(doc),
            cards,
            sources,
        }
    }
    pub(in crate::app::ai) fn show(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        text: &str,
        actions: &mut Vec<Action>,
        cache: &mut Cache,
    ) {
        let doc = self.doc.get_or_insert_with(|| {
            let doc = markdown::parse(text);
            let mut seen: BTreeSet<_> = doc.references().into_iter().collect();
            self.sources.retain(|id| seen.insert(*id));
            doc
        });
        let incomplete = self.cards.is_empty();
        let mut cards = self.cards.iter_mut().enumerate();
        markdown::show(ui, doc, w, actions, &mut |ui, _spec, actions| {
            if let Some((idx, card)) = cards.next() {
                ui.push_id(("card", idx), |ui| card.show(ui, w, actions, false, cache));
            } else if incomplete {
                ui.weak("Preview unavailable in an interrupted reply");
            } else {
                ui.weak("Card limit reached");
            }
        });
        let visible: Vec<_> = self
            .sources
            .iter()
            .copied()
            .filter(|&id| !w.is_hidden(id))
            .collect();
        if !visible.is_empty() {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 1.;
                ui.label(
                    RichText::new("Sources")
                        .font(bold(12.))
                        .color(theme::palette().muted),
                );
                let height = if theme::touch(ui.ctx()) {
                    dialog::TOUCH_SIZE
                } else {
                    25.
                };
                for id in visible {
                    let icon = if w.collections.contains_key(&id) {
                        Icon::Table
                    } else {
                        Icon::FileText
                    };
                    let row = ui
                        .push_id(id, |ui| {
                            let button = Button::new((
                                theme::icon(ui, icon, 15.).tint(theme::palette().muted),
                                RichText::new(w.item_name(id)).size(14.),
                                egui::Atom::grow(),
                            ))
                            .frame_when_inactive(false)
                            .gap(6.)
                            .truncate();
                            ui.add_sized([ui.available_width(), height], button)
                        })
                        .inner;
                    if let Some(destination) = menu::page_shortcut(&row) {
                        actions.push(Action::Shortcut(id, destination))
                    } else if row.clicked() {
                        actions.push(Action::Open(id))
                    }
                }
            });
        }
    }
}

#[derive(Clone)]
pub(in crate::app::ai) struct Card {
    pub(super) spec: Spec,
    original: Arc<Workspace>,
    snapshot_id: Id,
    change_check: Option<(u64, bool)>,
    draft: Option<Arc<markdown::Document>>,
    frozen: bool,
    settings: bool,
    collapsed: bool,
    restored: bool,
}

impl Card {
    pub(super) fn new(spec: Spec, original: Arc<Workspace>) -> Self {
        let frozen = spec.snapshot.unwrap_or(matches!(
            spec.kind.as_str(),
            "comparison" | "diff" | "generated"
        ));
        let draft = if spec.kind == "generated" {
            spec.text.as_deref().map(markdown::parse).map(Arc::new)
        } else {
            None
        };
        Self {
            draft,
            spec,
            original,
            snapshot_id: Id::new_v4(),
            change_check: None,
            frozen,
            settings: false,
            collapsed: false,
            restored: false,
        }
    }

    fn changed(&self, w: &Workspace) -> bool {
        let old = &*self.original;
        let page_changed =
            |id| w.pages.get(&id) != old.pages.get(&id) || w.is_hidden(id) != old.is_hidden(id);
        if self.spec.block() {
            let a = self.spec.source(old).ok();
            let b = self.spec.source(w).ok();
            return a.map(|(p, b)| (p.id, b)) != b.map(|(p, b)| (p.id, b));
        }
        if self.spec.kind == "comparison" {
            return self.spec.ids.iter().any(|&id| page_changed(id))
                || w.collections != old.collections;
        }
        match self.spec.id {
            Some(id) if self.spec.database() => {
                w.collections.get(&id) != old.collections.get(&id)
                    || w.collections
                        .get(&id)
                        .is_some_and(|db| db.records.keys().any(|&p| page_changed(p)))
            }
            Some(id) if !matches!(self.spec.kind.as_str(), "tree" | "graph") => {
                page_changed(id)
                    || matches!(self.spec.kind.as_str(), "record" | "property")
                        && w.collections != old.collections
            }
            _ => w != old,
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        actions: &mut Vec<Action>,
        expanded: bool,
        cache: &mut Cache,
    ) {
        let immutable = matches!(self.spec.kind.as_str(), "diff" | "generated")
            || self.spec.kind == "equation" && self.spec.id.is_none();
        let show_options = self.spec.database()
            || matches!(
                self.spec.kind.as_str(),
                "tasks" | "search" | "gallery" | "tree" | "graph"
            );
        let frame = if expanded {
            Frame::NONE
        } else {
            Frame::new()
                .corner_radius(9)
                .fill(theme::palette().surface)
                .stroke(Stroke::new(1., theme::palette().line))
                .inner_margin(9)
        };
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(4., 6.);
            ui.spacing_mut().interact_size.y = 25.;
            let original = self.original.clone();
            let source = if self.frozen { &original } else { w };
            let title = self.spec.title(source).to_owned();
            let icon = if self.spec.database() {
                Icon::Table
            } else {
                match self.spec.kind.as_str() {
                    "graph" => Icon::Glyph("share-2"),
                    "tasks" => Icon::Glyph("list-checks"),
                    "search" => Icon::Search,
                    "gallery" => Icon::Glyph("images"),
                    "code" => Icon::Glyph("code"),
                    "diff" => Icon::Glyph("diff"),
                    "tree" => Icon::Glyph("folder-tree"),
                    "bookmark" => Icon::Bookmark,
                    "generated" => Icon::Glyph("sparkles"),
                    _ => Icon::FileText,
                }
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.;
                let width = ui.available_width();
                let options = usize::from(!expanded)
                    + usize::from(show_options)
                    + usize::from(self.spec.kind == "page");
                let key = self.spec.id.and_then(|id| {
                    source
                        .pages
                        .get(&id)
                        .and_then(|p| p.icon.as_deref())
                        .or_else(|| source.collections.get(&id)?.icon.as_deref())
                });
                let image = page_icons::image(ui, key, icon, 16., theme::palette().muted);
                let button = Button::new((
                    image,
                    RichText::new(title).font(bold(14.)),
                    egui::Atom::grow(),
                ))
                .truncate()
                .frame_when_inactive(false)
                .gap(5.);
                let r = ui.add_sized([(width - 29. * options as f32).max(40.), 27.], button);
                if let Some(id) = self.spec.id
                    && let Some(dst) = menu::page_shortcut(&r)
                {
                    actions.push(Action::Shortcut(id, dst));
                } else if r.clicked() {
                    if let Some(a) = self.spec.go() {
                        actions.push(a)
                    } else if !expanded {
                        actions.push(Action::Popout(Box::new(self.clone())))
                    }
                }
                if self.spec.kind == "page"
                    && dialog::icon_button(
                        ui,
                        Icon::Glyph(if self.collapsed {
                            "panel-top-open"
                        } else {
                            "panel-top-close"
                        }),
                        "Toggle page preview",
                        true,
                    )
                    .clicked()
                {
                    self.collapsed = !self.collapsed;
                }
                if show_options
                    && dialog::icon_button(
                        ui,
                        Icon::Glyph("sliders-horizontal"),
                        "Customize this card",
                        true,
                    )
                    .clicked()
                {
                    self.settings = !self.settings;
                }
                if !expanded
                    && dialog::icon_button(ui, Icon::Glyph("maximize-2"), "Expand", true).clicked()
                {
                    actions.push(Action::Popout(Box::new(self.clone())));
                }
            });
            if self.settings {
                options(ui, source, &mut self.spec);
                ui.separator();
            }
            if !self.collapsed || expanded {
                let spec = &self.spec;
                let result = match spec.kind.as_str() {
                    "database" | "property" | "record" | "calendar" | "timeline" | "progress"
                    | "metric" | "comparison" | "chart" => cache.show(
                        ui,
                        source,
                        spec,
                        actions,
                        self.frozen.then_some(self.snapshot_id),
                    ),
                    "pdf" | "gallery" | "code" | "bookmark" | "equation" => {
                        media::show(ui, source, spec, actions, expanded)
                    }
                    "generated" => {
                        actions::draft(ui, source, spec, self.draft.as_deref(), actions, expanded)
                    }
                    "diff" => {
                        crate::widgets::comparison(
                            ui,
                            spec.before.as_deref().unwrap_or_default(),
                            spec.after.as_deref().unwrap_or_default(),
                            expanded && ui.available_width() > 560.,
                            if expanded { 500. } else { 210. },
                        );
                        Ok(())
                    }
                    _ => notes::show(ui, source, spec, actions, expanded, self.frozen),
                };
                if let Err(error) = result {
                    ui.add(
                        Label::new(RichText::new(error.to_string()).color(theme::palette().muted))
                            .wrap(),
                    );
                }
                if !immutable {
                    // Customize edits the presentation only. A card's source
                    // and original snapshot are fixed for its lifetime.
                    let changed = match self.change_check {
                        Some((revision, changed)) if revision == cache.revision => changed,
                        _ => {
                            let changed = self.changed(w);
                            self.change_check = Some((cache.revision, changed));
                            changed
                        }
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.;
                        let state = if !self.frozen {
                            "Live"
                        } else if self.restored {
                            "At reopen"
                        } else {
                            "Snapshot"
                        };
                        if ui
                            .small_button(state)
                            .on_hover_text(if self.frozen {
                                "Use current workspace"
                            } else if self.restored {
                                "Show data from when this conversation was reopened"
                            } else {
                                "Show original data"
                            })
                            .clicked()
                        {
                            self.frozen = !self.frozen;
                        }
                        if changed {
                            ui.label(
                                RichText::new("Source changed")
                                    .size(12.)
                                    .color(theme::palette().muted),
                            );
                        }
                        if self.spec.database()
                            && !self.frozen
                            && let Ok(view) = data::view(w, &self.spec)
                            && let Some(id) = self.spec.id
                        {
                            if ui.small_button("Save as view").clicked() {
                                actions.push(Action::SaveView(id, Box::new(view)))
                            }
                            if ui
                                .small_button("Insert into page")
                                .on_hover_text("Save this view and insert it on the current page")
                                .clicked()
                            {
                                actions.push(Action::Insert(Box::new(self.spec.clone())))
                            }
                        }
                    });
                }
            }
        });
    }
}

impl Notebook {
    pub(in crate::app) fn chat_expanded(&mut self, ctx: &egui::Context) {
        let Some(card) = self.ai.expanded.as_mut() else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("chat-expanded"))
            .frame(dialog::adaptive_frame(ctx))
            .show(ctx, |ui| {
                let size = dialog::adaptive_available(ctx);
                ui.set_width(size.x.clamp(160., 920.));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Chat preview").color(theme::palette().muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close =
                            dialog::touch_icon_button(ui, Icon::X, "Close preview", true).clicked();
                    });
                });
                ui.separator();
                ScrollArea::vertical()
                    .max_height((size.y - 62.).clamp(100., 760.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        card.show(
                            ui,
                            &self.workspace,
                            &mut self.ai.actions,
                            true,
                            &mut self.ai.threads.cards,
                        );
                    });
            });
        if close || modal.should_close() {
            self.ai.expanded = None;
        }
        if !self.ai.actions.is_empty() {
            ctx.request_repaint()
        }
    }
}
