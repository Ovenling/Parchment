use super::*;
use crate::editor::PageLink;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Index {
    pub names: Vec<PageLink>,
    incoming: BTreeMap<Id, Vec<(Id, Id)>>,
    pub slots: std::sync::Arc<std::collections::HashMap<Id, usize>>,
    source: crate::editor::LinkSource,
}

fn caption(b: &crate::model::Block, w: &Workspace) -> Option<String> {
    let caption = match b.kind {
        BlockKind::Widget(k) => k.label().to_owned(),
        BlockKind::ChildPage { page }
        | BlockKind::PageEmbed { page: Some(page) }
        | BlockKind::PageLink { page: Some(page) } => w.item_name(page).to_owned(),
        BlockKind::DatabaseView { view } => w
            .collections
            .values()
            .find(|db| db.views.iter().any(|v| v.id == view) && !w.is_hidden(db.id))
            .map_or_else(
                || "Database view".into(),
                |db| format!("Database · {}", w.item_name(db.id)),
            ),
        BlockKind::Divider => "Divider".into(),
        BlockKind::Bookmark if b.bookmark.is_some() => b
            .bookmark
            .as_ref()
            .and_then(|v| v.title.clone())
            .unwrap_or_else(|| b.text.plain()),
        BlockKind::TableOfContents => "Table of contents".into(),
        _ => b
            .text
            .runs
            .iter()
            .flat_map(|r| r.text.chars())
            .take(180)
            .collect::<String>()
            .replace('\n', " "),
    };
    let text = caption.trim();
    if text.is_empty() {
        b.attachment
            .as_ref()
            .map(|a| a.name.clone())
            .filter(|s| !s.is_empty())
    } else {
        Some(text.to_owned())
    }
}

fn captions(p: &crate::model::Page, w: &Workspace) -> Vec<(Id, String)> {
    let mut blocks = Vec::new();
    p.visit_blocks(&mut |b| {
        if let Some(label) = caption(b, w) {
            blocks.push((b.id, label));
        }
    });
    blocks
}

impl PageLink {
    pub(crate) fn captions(&self) -> &[(Id, String)] {
        self.blocks.get_or_init(|| {
            let Some(w) = self.saved_source() else {
                return Vec::new();
            };
            w.pages
                .get(&self.id)
                .map(|page| captions(page, &w))
                .unwrap_or_default()
        })
    }

    pub(crate) fn has_block(&self, id: Id) -> bool {
        if let Some(labels) = self.blocks.get() {
            return labels.iter().any(|(block, _)| *block == id);
        }
        self.saved_source().is_some_and(|w| {
            w.pages
                .get(&self.id)
                .is_some_and(|p| p.find_block(|b| b.id == id).is_some())
        })
    }
    fn saved_source(&self) -> Option<std::sync::Arc<Workspace>> {
        self.source
            .as_ref()?
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .upgrade()
    }
}

impl Index {
    // Deferred previews should not keep an entire previous revision alive.
    pub(super) fn rebase(&self, saved: &std::sync::Arc<Workspace>) {
        *self.source.write().unwrap_or_else(|e| e.into_inner()) = std::sync::Arc::downgrade(saved);
    }

    // Plain typing changes the preview of one page. Changes in placement,
    // block identity, panels or outbound links require a new backlink index.
    pub(super) fn refresh_text(
        &mut self,
        previous: &Workspace,
        current: &Workspace,
        ids: impl Iterator<Item = Id>,
    ) -> bool {
        ids.into_iter()
            .all(|id| self.refresh_page(&previous.pages[&id], current))
    }

    pub(super) fn refresh_page(&mut self, old: &crate::model::Page, current: &Workspace) -> bool {
        let id = old.id;
        let new = &current.pages[&id];
        if old.mind_map.is_some() != new.mind_map.is_some()
            || old.blocks.len() != new.blocks.len()
            || old.blocks.iter().zip(&new.blocks).any(|(a, b)| {
                a.id != b.id
                    || a.kind != b.kind
                    || a.embedded_blocks != b.embedded_blocks
                    || a.widget != b.widget
                    || (a.text != b.text
                        && a.text
                            .runs
                            .iter()
                            .chain(&b.text.runs)
                            .any(|r| r.marks.link.is_some()))
            })
        {
            return false;
        }
        if let Some(&slot) = self.slots.get(&id) {
            let entry = &mut self.names[slot];
            // Compute the first set once. Preserve the existing ordering for
            // text edits and rebuild only if a label appears or disappears.
            entry.source = None;
            if let Some(labels) = entry.blocks.get_mut() {
                for (a, b) in old.blocks.iter().zip(&new.blocks) {
                    if a.text == b.text
                        && a.attachment == b.attachment
                        && a.secondary == b.secondary
                    {
                        continue;
                    }
                    if a.secondary != b.secondary {
                        *labels = captions(new, current);
                        break;
                    }
                    let existing = labels.iter_mut().find(|(key, _)| *key == b.id);
                    match (existing, caption(b, current)) {
                        (Some((_, label)), Some(text)) => *label = text,
                        (None, None) => {}
                        _ => {
                            *labels = captions(new, current);
                            break;
                        }
                    }
                }
            } else {
                entry.blocks = captions(new, current).into();
            }
        }
        true
    }

    pub fn new(w: &Workspace, saved: &std::sync::Arc<Workspace>) -> Self {
        let hidden = w.hidden_pages();
        let mut index = Self::default();
        index.rebase(saved);
        for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
            // Most pages can use the immutable saved version on first hover.
            // Capture unsaved text and any labels pointing at renamed pages now.
            let defer = saved.pages.get(&p.id) == Some(p)
                && p.find_block(|b| match b.kind {
                    BlockKind::ChildPage { page }
                    | BlockKind::PageEmbed { page: Some(page) }
                    | BlockKind::PageLink { page: Some(page) } => {
                        w.item_name(page) != saved.item_name(page)
                    }
                    _ => false,
                })
                .is_none();
            index.names.push(PageLink {
                id: p.id,
                database: false,
                mind_map: p.mind_map.is_some(),
                title: p.display_title().to_owned(),
                icon: p.icon.clone(),
                source: defer.then(|| index.source.clone()),
                blocks: if defer {
                    Default::default()
                } else {
                    captions(p, w).into()
                },
            });
        }
        for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
            index.names.push(PageLink {
                id: db.id,
                database: true,
                mind_map: false,
                title: w.item_name(db.id).to_owned(),
                icon: db.icon.clone(),
                source: None,
                blocks: Default::default(),
            });
        }
        index.names.sort_by_cached_key(|p| p.title.to_lowercase());
        index.slots = std::sync::Arc::new(
            index
                .names
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id, i))
                .collect(),
        );
        for (from, block, to) in w.page_links() {
            if from != to {
                index.incoming.entry(to).or_default().push((from, block));
            }
        }
        index
    }

    pub fn backlinks(&self, ui: &mut Ui, id: Id) -> Option<EditorAction> {
        let incoming = self.incoming.get(&id)?;
        let mut action = None;
        ui.push_id(("incoming", id), |ui| {
            let mut expanded = ui
                .data(|d| d.get_temp::<bool>(ui.scope_id()))
                .unwrap_or(false);
            let count = incoming.len();
            let label = if count == 1 {
                "1 backlink".into()
            } else {
                format!("{count} backlinks")
            };
            if ui
                .add(
                    Button::new((
                        theme::icon(ui, Icon::Glyph("corner-down-right"), 14.)
                            .tint(theme::palette().muted),
                        RichText::new(label).size(13.).color(theme::palette().muted),
                        theme::icon(
                            ui,
                            if expanded {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            },
                            13.,
                        )
                        .tint(theme::palette().muted),
                    ))
                    .frame_when_inactive(false),
                )
                .clicked()
            {
                expanded = !expanded;
                ui.data_mut(|d| d.insert_temp(ui.scope_id(), expanded));
            }
            if expanded {
                egui::Frame::new()
                    .fill(theme::palette().inspector)
                    .inner_margin(5)
                    .corner_radius(7)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.;
                        egui::ScrollArea::vertical()
                            .max_height(180.)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for &(from, block) in incoming {
                                    let Some(page) = self.slots.get(&from).map(|&i| &self.names[i])
                                    else {
                                        continue;
                                    };
                                    let snippet = page
                                        .captions()
                                        .iter()
                                        .find(|(b, _)| *b == block)
                                        .map(|(_, s)| s.as_str())
                                        .unwrap_or("");
                                    let row = ui
                                        .add(
                                            Button::new((
                                                page_icons::image(
                                                    ui,
                                                    page.icon.as_deref(),
                                                    Icon::FileText,
                                                    15.,
                                                    theme::palette().accent,
                                                ),
                                                RichText::new(&page.title).size(14.),
                                                RichText::new(snippet)
                                                    .color(theme::palette().muted)
                                                    .size(13.),
                                                egui::Atom::grow(),
                                            ))
                                            .frame_when_inactive(false)
                                            .min_size(egui::vec2(ui.available_width(), 30.))
                                            .truncate(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    page.preview(&row, Some(block));
                                    let destination = menu::page_shortcut(&row);
                                    if destination.is_some() || row.clicked() {
                                        action = Some(EditorAction::OpenBlock(block, destination));
                                    }
                                }
                            });
                    });
            }
        });
        action
    }
}

impl Notebook {
    pub(super) fn follow_block(&mut self, block: Id, destination: Option<menu::PageOpen>) {
        let Some(id) = self.workspace.block_owner(block) else {
            self.status = Some(Notice::error(
                "Block unavailable",
                "The linked block was removed or its page is in Trash.",
            ));
            return;
        };
        if let Some(destination) = destination {
            self.queue_page_open(Route::Page(id), destination, Some(block));
        } else {
            if !matches!(self.route(),Route::Page(p)|Route::Record{page:p,..} if p==id) {
                self.navigate(Route::Page(id));
            }
            if let Some(target) = self.workspace.pages.get_mut(&id) {
                self.tabs.current_mut().reveal_block(target, block);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Link, Marks, RichText as Body};

    #[test]
    fn database_mentions_follow_their_id_and_survive_markdown_and_trash() -> Result<()> {
        let mut w = Workspace::default();
        let note = w.add_page("Orders", None);
        let mut db = Collection::new("Orders");
        let id = db.id;
        db.parent = Some(note);
        w.collections.insert(id, db);
        let saved = w.clone().into();
        let index = Index::new(&w, &saved);
        assert_eq!(index.names.len(), 2);
        let item = index.names.iter().find(|item| item.database).unwrap();
        assert_eq!((item.id, item.title.as_str()), (id, "Orders"));
        w.pages.get_mut(&note).unwrap().blocks[0].text = Body::with_marks(
            "Orders",
            Marks {
                link: Some(Link::Database(id)),
                ..Default::default()
            },
        );
        w.collections.get_mut(&id).unwrap().name = "Renamed".into();
        assert!(
            Index::new(&w, &saved)
                .names
                .iter()
                .any(|n| n.database && n.id == id && n.title == "Renamed")
        );
        let exported = crate::markdown_io::export(&w, note)?;
        assert!(exported.contains(&format!("parchment://database/{id}")));
        let imported = crate::markdown_io::import(&exported, "Note")?;
        assert_eq!(
            imported.blocks[0].text.marks_at(1).link,
            Some(Link::Database(id))
        );
        w.library.trashed_databases.insert(id);
        assert!(Index::new(&w, &saved).names.iter().all(|n| n.id != id));
        w.restore_item(id);
        assert_eq!(
            w.pages[&note].blocks[0].text.marks_at(1).link,
            Some(Link::Database(id))
        );
        w.library.trashed_databases.insert(id);
        w.delete_forever(Some(id))?;
        assert_eq!(w.pages[&note].blocks[0].text.plain(), "Orders");
        assert_eq!(w.pages[&note].blocks[0].text.marks_at(1).link, None);
        w.validate()
    }

    #[test]
    fn block_labels_load_per_page_and_include_unsaved_edits_and_renames() {
        let mut w = Workspace::default();
        let parent = w.add_page("Links", None);
        let child = w.add_page("Original", Some(parent));
        w.pages.get_mut(&parent).unwrap().blocks[0].kind = BlockKind::ChildPage { page: child };
        for i in 0..1000 {
            let id = w.add_page(format!("Note {i}"), None);
            w.pages.get_mut(&id).unwrap().blocks[0].text = Body::from_plain("Some text");
        }
        let saved = w.clone().into();
        let index = Index::new(&w, &saved);
        assert!(index.names.iter().all(|n| n.blocks.get().is_none()));
        let p = index.names.iter().find(|n| n.title == "Note 30").unwrap();
        let target = w.pages[&p.id].blocks[0].id;
        assert!(p.has_block(target));
        assert!(p.blocks.get().is_none());
        assert_eq!(p.captions()[0], (target, "Some text".to_owned()));
        assert_eq!(
            index
                .names
                .iter()
                .filter(|n| n.blocks.get().is_some())
                .count(),
            1
        );
        w.pages.get_mut(&child).unwrap().title = "Renamed".into();
        w.pages.get_mut(&p.id).unwrap().blocks[0].text = Body::from_plain("Changed");
        let updated = Index::new(&w, &saved);
        let first = |id| {
            updated
                .names
                .iter()
                .find(|n| n.id == id)
                .unwrap()
                .captions()[0]
                .1
                .clone()
        };
        assert_eq!(first(parent), "Renamed");
        assert_eq!(first(p.id), "Changed");
    }
    #[test]
    fn backlinks_follow_targets_and_exclude_trash() {
        let mut w = Workspace::default();
        let a = w.add_page("A", None);
        let b = w.add_page("B", None);
        let target = w.pages[&b].blocks[0].id;
        let source = &mut w.pages.get_mut(&a).unwrap().blocks[0];
        let block = source.id;
        source.text = Body::with_marks(
            "Read this",
            Marks {
                link: Some(Link::Block(target)),
                ..Default::default()
            },
        );
        assert_eq!(Index::new(&w, &w.clone().into()).incoming[&b], [(a, block)]);
        w.pages.get_mut(&a).unwrap().trashed = true;
        assert!(Index::new(&w, &w.clone().into()).incoming.is_empty());
    }
}
