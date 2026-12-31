//! A network request requires explicit acceptance or a manual refresh.
//! Draft typing, rendering saved cards and opening a workspace stay offline.
use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
};

use eframe::egui::{self, Button, RichText, Ui, vec2};
use url::Url;

use crate::{
    model::{Block, BlockKind, BookmarkMetadata, Id, Page, PreviousBookmark, Workspace},
    theme::{self, Icon},
};

mod card;
pub(crate) use card::{Action, Mode};
mod fetch;
pub(crate) use fetch::public_web_request;
pub(crate) use fetch::public_web_url;

pub(crate) use parchment_core::bookmarks::{bookmark_url, matches};

fn status_id(block: Id) -> egui::Id {
    egui::Id::unique(("bookmark-preview", block))
}

#[derive(Clone)]
struct Status {
    target: Url,
    error: Option<String>,
}

struct Pending {
    page: Id,
    target: Url,
    baseline: Option<Arc<BookmarkMetadata>>,
    enrichment: bool,
    receive: Option<mpsc::Receiver<anyhow::Result<BookmarkMetadata>>>,
}

#[derive(Default)]
pub struct Loader {
    // A newer acceptance supersedes the receiver, even for A → B → A.
    jobs: BTreeMap<Id, Pending>,
}

#[derive(Clone)]
struct Request {
    target: Url,
    accepted: bool,
}

#[derive(Clone, Default)]
struct Requests {
    pass: u64,
    blocks: BTreeMap<Id, Request>,
}

fn request_id() -> egui::Id {
    egui::Id::unique("load-bookmark")
}

pub(crate) fn requested(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| {
        data.get_temp::<Requests>(request_id())
            .is_some_and(|requests| requests.pass == pass && !requests.blocks.is_empty())
    })
}

fn queue(ui: &Ui, block: Id, target: &Url, accepted: bool) {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|data| {
        let requests = data.get_temp_mut_or_default::<Requests>(request_id());
        if requests.pass != pass {
            requests.blocks.clear();
            requests.pass = pass;
        }
        requests.blocks.insert(
            block,
            Request {
                target: target.clone(),
                accepted,
            },
        );
    });
}

/// Called after committing a valid URL or accepting the paste offer.
pub fn accept(ui: &Ui, block: &Block) {
    if block.kind == BlockKind::Bookmark
        && let Some(url) = bookmark_url(&block.text.plain())
        && block
            .bookmark
            .as_ref()
            .is_none_or(|old| old.url != url.as_str())
    {
        queue(ui, block.id, &url, true);
    }
}

impl Pending {
    fn current(&self, workspace: &Workspace, id: Id) -> bool {
        workspace
            .pages
            .get(&self.page)
            .filter(|page| !page.locked)
            .and_then(|page| page.find_block(|block| block.id == id))
            .is_some_and(|block| {
                matches(block, self.target.as_str())
                    && match (&self.baseline, &block.bookmark) {
                        (None, None) => true,
                        (Some(old), Some(current)) => Arc::ptr_eq(old, current),
                        _ => false,
                    }
            })
    }
}

impl Loader {
    pub fn after_edit(&mut self, ctx: &egui::Context, page: &mut Page) {
        self.dispatch(ctx, page, |url, send| {
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = send.send(fetch::fetch(&url));
                ctx.request_repaint();
            });
        });
    }

    fn dispatch(
        &mut self,
        ctx: &egui::Context,
        page: &mut Page,
        mut start: impl FnMut(Url, mpsc::Sender<anyhow::Result<BookmarkMetadata>>),
    ) {
        // Polling an editor with no bookmarks should not copy its layout tree.
        if page.locked
            || page
                .find_block(|b| {
                    b.kind == BlockKind::Bookmark
                        || b.bookmark.is_some()
                        || b.previous_bookmark.is_some()
                })
                .is_none()
        {
            return;
        }
        let owner = page.id;
        let pass = ctx.cumulative_pass_nr();
        let mut tasks = Vec::new();
        ctx.data_mut(|data| {
            page.visit_blocks_mut(&mut |block| {
                if block.kind != BlockKind::Bookmark {
                    block.bookmark = None;
                    block.previous_bookmark = None;
                    return;
                }
                // Block IDs are unique workspace-wide. Consume only requests
                // from this page, leaving other visible editors untouched.
                let requests = data.get_temp_mut_or_default::<Requests>(request_id());
                if requests.pass != pass {
                    requests.blocks.clear();
                    requests.pass = pass;
                }
                let target = bookmark_url(&block.text.plain());
                let request = requests
                    .blocks
                    .remove(&block.id)
                    .filter(|r| target.as_ref() == Some(&r.target));
                let previous = block
                    .bookmark
                    .take_if(|old| target.as_ref().is_none_or(|url| old.url != url.as_str()));
                // Only an explicit URL acceptance may carry a preview forward.
                // A subsequent edit reuses that same card, never a chain of cards.
                if let Some(request) = request.as_ref().filter(|r| r.accepted) {
                    let previous = previous
                        .or_else(|| block.previous_bookmark.take().map(|old| old.card.clone()));
                    if let Some(card) = previous.filter(|old| bookmark_url(&old.url).is_some()) {
                        if card.url == request.target.as_str() {
                            block.bookmark = Some(card);
                            block.previous_bookmark = None;
                            self.jobs.remove(&block.id);
                            data.remove::<Status>(status_id(block.id));
                            return;
                        }
                        block.previous_bookmark = Some(Arc::new(PreviousBookmark {
                            target: request.target.to_string(),
                            card,
                        }));
                    }
                }
                if block.bookmark.is_some()
                    || block.previous_bookmark.as_ref().is_some_and(|old| {
                        target.as_ref().is_none_or(|url| old.target != url.as_str())
                    })
                {
                    block.previous_bookmark = None;
                }
                let Some(request) = request else { return };
                let key = status_id(block.id);
                let prior = data.get_temp::<Status>(key);
                if prior
                    .as_ref()
                    .is_some_and(|s| s.target == request.target && s.error.is_none())
                {
                    return;
                }
                let (send, receive) = mpsc::channel();
                self.jobs.insert(
                    block.id,
                    Pending {
                        page: owner,
                        target: request.target.clone(),
                        baseline: block.bookmark.clone(),
                        enrichment: request.accepted,
                        receive: Some(receive),
                    },
                );
                data.insert_temp(
                    key,
                    Status {
                        target: request.target.clone(),
                        error: None,
                    },
                );
                tasks.push((request.target, send));
            });
        });
        for (url, send) in tasks {
            ctx.request_repaint();
            start(url, send);
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context, workspace: &Workspace) -> Vec<Preview> {
        let mut completed = Vec::new();
        self.jobs.retain(|&block, job| {
            let key = status_id(block);
            // Check before receiving so even a quick Undo → Redo detaches
            // the original pending request while its worker is still active.
            if !job.current(workspace, block) {
                ctx.data_mut(|data| data.remove::<Status>(key));
                return false;
            }
            let Some(receive) = &job.receive else {
                return true;
            };
            let result = match receive.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Preview unavailable"))
                }
                Ok(value) => value,
            };
            match result {
                Ok(metadata) => {
                    ctx.data_mut(|data| data.remove::<Status>(key));
                    if metadata.url == job.target.as_str() {
                        completed.push(Preview {
                            page: job.page,
                            block,
                            metadata,
                            enrichment: job.enrichment,
                        });
                    }
                    false
                }
                Err(error) => {
                    job.receive = None;
                    ctx.data_mut(|data| {
                        if let Some(mut status) = data.get_temp::<Status>(key) {
                            status.error = Some(error.to_string());
                            data.insert_temp(key, status);
                        }
                    });
                    true
                }
            }
        });
        completed
    }

    pub fn clear(&mut self, ctx: &egui::Context) {
        ctx.data_mut(|data| {
            data.remove::<Requests>(request_id());
            for block in self.jobs.keys() {
                data.remove::<Status>(status_id(*block));
            }
        });
        self.jobs.clear();
    }
}

pub struct Preview {
    page: Id,
    block: Id,
    metadata: BookmarkMetadata,
    enrichment: bool,
}

impl Preview {
    pub fn is_enrichment(&self) -> bool {
        self.enrichment
    }

    pub fn apply(&self, workspace: &mut Workspace) -> bool {
        self.apply_to_page(workspace.pages.get_mut(&self.page))
    }

    pub(crate) fn page_id(&self) -> Id {
        self.page
    }

    pub(crate) fn apply_to_page(&self, page: Option<&mut crate::model::Page>) -> bool {
        let Some(block) = page
            .filter(|page| !page.locked)
            .and_then(|page| page.containing(self.block))
            .and_then(|page| page.blocks.iter_mut().find(|b| b.id == self.block))
            .filter(|b| matches(b, &self.metadata.url))
        else {
            return false;
        };
        if self.enrichment && block.bookmark.is_some() {
            return false;
        }
        let mut metadata = self.metadata.clone();
        // Only a refresh of the exact same URL can keep previous fields.
        if let Some(old) = &block.bookmark
            && old.url == metadata.url
        {
            if metadata.image.is_none() {
                metadata.image.clone_from(&old.image);
            }
            if metadata.description.is_none() {
                metadata.description.clone_from(&old.description);
            }
            if metadata.site_name.is_none() {
                metadata.site_name.clone_from(&old.site_name);
            }
            if metadata.icon.is_none() {
                metadata.icon.clone_from(&old.icon);
            }
            if metadata.title.is_none() {
                metadata.title.clone_from(&old.title);
            }
        }
        block.bookmark = Some(Arc::new(metadata));
        block.previous_bookmark = None;
        true
    }
}

fn error(ui: &mut Ui, message: &str, saved: bool) {
    let label = if saved {
        "Couldn’t refresh. Showing the saved preview."
    } else if message == "No preview details found" {
        "This page didn’t provide a preview."
    } else {
        "Couldn’t load the preview. Check the address or try again."
    };
    ui.add(
        egui::Label::new(
            RichText::new(label)
                .size(13.0)
                .color(theme::palette().danger),
        )
        .wrap(),
    )
    .on_hover_text(message);
}

pub fn card(ui: &mut Ui, block: &Block, mode: Mode) -> Option<Action> {
    let Some(url) = bookmark_url(&block.text.plain()) else {
        return ui
            .horizontal(|ui| {
                let icon = theme::icon(ui, Icon::Bookmark, 16.0).tint(theme::palette().muted);
                if mode == Mode::Locked {
                    ui.add(icon);
                    ui.weak("Bookmark unavailable");
                    None
                } else if mode == Mode::Editing {
                    ui.add(icon);
                    ui.label(RichText::new("Web bookmark").color(theme::palette().muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                Button::image(theme::icon(ui, Icon::X, 15.0))
                                    .frame_when_inactive(false),
                            )
                            .accessible_name("Cancel editing")
                            .on_hover_text("Cancel editing")
                            .clicked()
                        {
                            Some(Action::Cancel)
                        } else if ui
                            .add(
                                Button::image(theme::icon(ui, Icon::Check, 15.0))
                                    .frame_when_inactive(false),
                            )
                            .accessible_name("Done editing")
                            .on_hover_text("Done editing")
                            .clicked()
                        {
                            Some(Action::Done)
                        } else {
                            None
                        }
                    })
                    .inner
                } else {
                    ui.add(
                        Button::new((icon, "Add bookmark URL"))
                            .frame_when_inactive(false)
                            .truncate(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                    .then_some(Action::Edit)
                }
            })
            .inner;
    };
    let status = ui
        .data(|d| d.get_temp::<Status>(status_id(block.id)))
        .filter(|s| s.target == url);
    let current = block
        .bookmark
        .as_deref()
        .filter(|meta| meta.url == url.as_str());
    let previous = block
        .previous_bookmark
        .as_ref()
        .filter(|old| old.target == url.as_str() && old.card.url != old.target)
        .map(|old| old.card.as_ref());
    let empty = BookmarkMetadata {
        url: url.to_string(),
        ..Default::default()
    };
    let shown = current.or(previous).unwrap_or(&empty);
    let action = card::show(
        ui,
        block.id,
        &url,
        shown,
        mode,
        status.as_ref(),
        current.is_some(),
    );
    if shown.url != url.as_str() {
        let caption = if status.as_ref().is_some_and(|s| s.error.is_none()) {
            "Loading"
        } else {
            "New URL"
        };
        let link = ui
            .horizontal(|ui| {
                ui.label(
                    RichText::new(caption)
                        .color(theme::palette().muted)
                        .size(13.0),
                );
                ui.add(
                    Button::new((
                        theme::icon(ui, Icon::ExternalLink, 13.0).tint(theme::palette().accent),
                        RichText::new(url.as_str())
                            .color(theme::palette().accent)
                            .size(13.0),
                    ))
                    .truncate()
                    .frame_when_inactive(false)
                    .min_size(vec2(0.0, 25.0)),
                )
                .on_hover_text(url.as_str())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            })
            .inner;
        if link {
            return Some(Action::Open);
        }
    }
    if let Some(message) = status.as_ref().and_then(|s| s.error.as_deref()) {
        error(ui, message, current.is_some());
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{BookmarkImage, RichText},
        storage::Store,
    };

    const ADDRESS: &str = "https://example.org/notes";

    fn fixture() -> (Workspace, Id, Id) {
        let mut workspace = Workspace::default();
        let page = workspace.add_page("Links", None);
        let block = &mut workspace.pages.get_mut(&page).unwrap().blocks[0];
        block.kind = BlockKind::Bookmark;
        block.text = RichText::from_plain(ADDRESS);
        let id = block.id;
        (workspace, page, id)
    }

    const NEXT: &str = "https://new.example.net/garden";

    fn details(url: &str, title: &str) -> BookmarkMetadata {
        BookmarkMetadata {
            url: url.into(),
            title: Some(title.into()),
            ..Default::default()
        }
    }

    fn submit(
        ctx: &egui::Context,
        loader: &mut Loader,
        page: &mut Page,
        url: &str,
    ) -> mpsc::Sender<anyhow::Result<BookmarkMetadata>> {
        let mut sender = None;
        ctx.run_ui(Default::default(), |ui| {
            page.blocks[0].text = RichText::from_plain(url);
            accept(ui, &page.blocks[0]);
            loader.dispatch(ctx, page, |target, send| {
                assert_eq!(target.as_str(), url);
                sender = Some(send);
            });
        })
        .drop_without_applying_deltas();
        sender.unwrap()
    }

    #[test]
    fn locking_a_page_detaches_its_pending_preview() {
        let (mut workspace, page, block) = fixture();
        let ctx = egui::Context::default();
        let mut loader = Loader::default();
        let page_ref = workspace.pages.get_mut(&page).unwrap();
        let sender = submit(&ctx, &mut loader, page_ref, ADDRESS);
        page_ref.locked = true;
        let before = workspace.clone();
        sender.send(Ok(details(ADDRESS, "Late"))).unwrap();
        assert!(loader.poll(&ctx, &workspace).is_empty());
        assert!(loader.jobs.is_empty());
        let preview = Preview {
            page,
            block,
            metadata: details(ADDRESS, "Earlier"),
            enrichment: false,
        };
        assert!(!preview.apply(&mut workspace));
        assert_eq!(workspace, before);
    }

    #[test]
    fn hidden_tab_preview_is_applied_only_while_its_block_exists() {
        let (mut workspace, page, block) = fixture();
        let ctx = egui::Context::default();
        let mut loader = Loader::default();
        let edited = workspace.pages.get_mut(&page).unwrap();
        let body = std::mem::take(&mut edited.blocks);
        edited.blocks = vec![Block::in_layout(body)];
        ctx.run_ui(Default::default(), |ui| {
            accept(ui, edited.find_block(|b| b.id == block).unwrap());
            loader.dispatch(&ctx, edited, |target, send| {
                assert_eq!(target.as_str(), ADDRESS);
                send.send(Ok(details(ADDRESS, "Nested preview"))).unwrap();
            });
        })
        .drop_without_applying_deltas();
        let preview = loader.poll(&ctx, &workspace).pop().unwrap();
        let mut removed = workspace.clone();
        removed.pages.get_mut(&page).unwrap().blocks.clear();
        assert!(!preview.apply(&mut removed));
        assert!(preview.apply(&mut workspace));
        let saved = workspace.pages[&page]
            .find_block(|b| b.id == block)
            .unwrap();
        assert_eq!(
            saved.bookmark.as_ref().unwrap().title.as_deref(),
            Some("Nested preview")
        );
    }

    #[test]
    fn acceptance_keeps_previous_card_until_enrichment_and_respects_page_and_history() {
        let (mut workspace, page, block) = fixture();
        workspace.pages.get_mut(&page).unwrap().blocks[0].bookmark =
            Some(Arc::new(details(ADDRESS, "Original")));
        let mut before = workspace.clone();
        let mut other = Page::new("Second pane");
        other.blocks[0].kind = BlockKind::Bookmark;
        other.blocks[0].text = RichText::from_plain(NEXT);
        let ctx = egui::Context::default();
        let mut loader = Loader::default();
        let mut pending = None;
        let original = workspace.pages.get_mut(&page).unwrap();
        ctx.run_ui(Default::default(), |ui| {
            // Editing the draft and accepting the same address are both offline.
            card(ui, &original.blocks[0], Mode::Editing);
            accept(ui, &original.blocks[0]);
            loader.dispatch(&ctx, original, |_, _| panic!("No URL change"));
            original.blocks[0].text = RichText::from_plain(NEXT);
            accept(ui, &original.blocks[0]);
            loader.dispatch(&ctx, &mut other, |_, _| panic!("Wrong pane"));
            loader.dispatch(&ctx, original, |_, send| pending = Some(send));
            loader.dispatch(&ctx, original, |_, _| panic!("Duplicate request"));
        })
        .drop_without_applying_deltas();
        assert!(original.blocks[0].bookmark.is_none());
        let status = ctx
            .data(|d| d.get_temp::<Status>(status_id(block)))
            .unwrap();
        assert_eq!(
            original.blocks[0]
                .previous_bookmark
                .as_ref()
                .unwrap()
                .card
                .title
                .as_deref(),
            Some("Original")
        );
        assert_eq!(status.target.as_str(), NEXT);
        let mut edited = workspace.clone();
        pending.unwrap().send(Ok(details(NEXT, "Updated"))).unwrap();
        let result = loader.poll(&ctx, &workspace).pop().unwrap();
        assert!(result.is_enrichment());
        assert!(result.apply(&mut workspace));
        assert!(result.apply(&mut edited));
        assert!(!result.apply(&mut before));
        assert!(!result.apply(&mut workspace));
        assert_eq!(workspace, edited);
        assert_eq!(
            workspace.pages[&page].blocks[0]
                .bookmark
                .as_ref()
                .unwrap()
                .title
                .as_deref(),
            Some("Updated")
        );
        assert!(
            ctx.data(|d| d.get_temp::<Status>(status_id(block)))
                .is_none()
        );
    }

    #[test]
    fn deleting_undoing_or_superseding_a_request_detaches_old_results() {
        let (mut workspace, page, block) = fixture();
        let ctx = egui::Context::default();
        let mut loader = Loader::default();
        let mut original = workspace.clone();
        let edited = workspace.pages.get_mut(&page).unwrap();
        let old = submit(&ctx, &mut loader, edited, NEXT);
        let current = submit(&ctx, &mut loader, edited, ADDRESS);
        let latest = submit(&ctx, &mut loader, edited, NEXT);
        assert!(old.send(Ok(details(NEXT, "Out of date"))).is_err());
        assert!(current.send(Ok(details(ADDRESS, "Interim"))).is_err());
        assert!(loader.poll(&ctx, &original).is_empty());
        assert!(latest.send(Ok(details(NEXT, "Undone"))).is_err());
        assert!(loader.poll(&ctx, &workspace).is_empty());
        let removed = submit(
            &ctx,
            &mut loader,
            original.pages.get_mut(&page).unwrap(),
            NEXT,
        );
        original.pages.remove(&page);
        assert!(loader.poll(&ctx, &original).is_empty());
        assert!(removed.send(Ok(details(NEXT, "Removed"))).is_err());
        assert!(
            ctx.data(|d| d.get_temp::<Status>(status_id(block)))
                .is_none()
        );
    }

    #[test]
    fn failed_change_keeps_old_source_and_retry_is_bound_to_new_target() {
        let (mut workspace, page, block) = fixture();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut loader = Loader::default();
        let edited = workspace.pages.get_mut(&page).unwrap();
        edited.blocks[0].bookmark = Some(Arc::new(details(ADDRESS, "Old card")));
        let worker = submit(&ctx, &mut loader, edited, NEXT);
        worker.send(Err(anyhow::anyhow!("Offline"))).unwrap();
        assert!(loader.poll(&ctx, &workspace).is_empty());
        let status = || ctx.data(|d| d.get_temp::<Status>(status_id(block)));
        let failure = status().unwrap();
        assert_eq!(failure.error.as_deref(), Some("Offline"));
        let edited = workspace.pages.get_mut(&page).unwrap();
        assert_eq!(
            edited.blocks[0]
                .previous_bookmark
                .as_ref()
                .unwrap()
                .card
                .url,
            ADDRESS
        );
        let mut retry = None;
        ctx.run_ui(Default::default(), |ui| {
            let url = bookmark_url(NEXT).unwrap();
            queue(ui, block, &url, false);
            loader.dispatch(&ctx, edited, |target, send| {
                assert_eq!(target, url);
                retry = Some(send);
            });
        })
        .drop_without_applying_deltas();
        let retrying = status().unwrap();
        assert!(retrying.error.is_none());
        assert_eq!(
            edited.blocks[0]
                .previous_bookmark
                .as_ref()
                .unwrap()
                .card
                .url,
            ADDRESS
        );
        loader.clear(&ctx);
        assert!(status().is_none());
        assert!(
            retry
                .unwrap()
                .send(Ok(details(NEXT, "Previous workspace")))
                .is_err()
        );
    }

    #[test]
    fn previous_preview_reopens_offline_without_indexing_or_automatic_retry() -> anyhow::Result<()>
    {
        for failed in [false, true] {
            let (mut workspace, page, block) = fixture();
            let directory = tempfile::tempdir()?;
            let file = directory.path().join("previous.sqlite3");
            let (mut store, empty, _) = Store::open(&file)?;
            let original = Arc::new(details(ADDRESS, "Historic"));
            workspace.pages.get_mut(&page).unwrap().blocks[0].bookmark = Some(original.clone());
            store.save(&empty, &workspace, Some(page))?;
            assert_eq!(store.search("historic")?[0].block, Some(block));
            let before = workspace.clone();
            let ctx = egui::Context::default();
            let mut loader = Loader::default();
            let worker = submit(
                &ctx,
                &mut loader,
                workspace.pages.get_mut(&page).unwrap(),
                NEXT,
            );
            if failed {
                worker.send(Err(anyhow::anyhow!("Offline"))).unwrap();
                assert!(loader.poll(&ctx, &workspace).is_empty());
            }
            store.save(&before, &workspace, Some(page))?;
            drop(store);
            loader.clear(&ctx);

            let (mut store, mut reopened, _) = Store::open(&file)?;
            assert_eq!(reopened, workspace);
            assert!(store.search("historic")?.is_empty());
            assert_eq!(store.search("garden")?[0].block, Some(block));
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let target = reopened.pages.get_mut(&page).unwrap();
            let saved = target.blocks[0].previous_bookmark.as_ref().unwrap();
            assert_eq!(saved.target, NEXT);
            assert_eq!(saved.card, original);
            let output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(550.0);
                card(ui, &target.blocks[0], Mode::Preview);
                loader.dispatch(&ctx, target, |_, _| panic!("Unexpected automatic retry"));
            });
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(
                labels
                    .iter()
                    .any(|label| label.contains("Previous preview"))
            );
            assert!(labels.contains(&"New URL"));
            output.drop_without_applying_deltas();
            assert!(loader.jobs.is_empty());
            assert_eq!(workspace, reopened);

            let retry = submit(
                &ctx,
                &mut loader,
                reopened.pages.get_mut(&page).unwrap(),
                NEXT,
            );
            retry.send(Ok(details(NEXT, "Replacement"))).unwrap();
            let preview = loader.poll(&ctx, &reopened).pop().unwrap();
            assert!(preview.apply(&mut reopened));
            assert!(reopened.pages[&page].blocks[0].previous_bookmark.is_none());
            store.save(&workspace, &reopened, Some(page))?;
            assert_eq!(store.search("replacement")?[0].block, Some(block));
            assert!(store.search("historic")?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn stored_preview_is_searchable_offline_and_removed_when_url_changes() -> anyhow::Result<()> {
        let (mut workspace, page, block) = fixture();
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("bookmarks.sqlite3");
        let (mut store, empty, _) = Store::open(&file)?;
        let icon = crate::images::icon_key(image::DynamicImage::new_rgb8(32, 32))?;
        let metadata = BookmarkMetadata {
            url: ADDRESS.into(),
            title: Some("Garden schedule".into()),
            description: Some("How to rotate seedlings".into()),
            site_name: Some("Leaf Almanac".into()),
            image: Some(BookmarkImage {
                data: Arc::from(icon.split_once(',').unwrap().1),
                alt: Some("A greenhouse".into()),
            }),
            icon: Some(icon),
        };
        Preview {
            page,
            block,
            enrichment: false,
            metadata: metadata.clone(),
        }
        .apply(&mut workspace);
        store.save(&empty, &workspace, Some(page))?;
        drop(store);
        let (mut store, saved, _) = Store::open(&file)?;
        assert_eq!(saved, workspace);
        for word in ["garden", "seedlings", "almanac", "greenhouse"] {
            assert_eq!(store.search(word)?[0].block, Some(block));
        }
        assert!(store.search("base64")?.is_empty());

        let mut loader = Loader::default();
        let ctx = egui::Context::default();
        let target = workspace.pages.get_mut(&page).unwrap();
        loader.after_edit(&ctx, target);
        assert!(loader.jobs.is_empty());
        target.blocks[0].text = RichText::from_plain("https://example.org/different");
        loader.after_edit(&ctx, target);
        assert!(target.blocks[0].bookmark.is_none());
        assert!(target.blocks[0].previous_bookmark.is_none());
        // A late response associated with the old address must be ignored.
        Preview {
            page,
            block,
            enrichment: false,
            metadata,
        }
        .apply(&mut workspace);
        assert!(workspace.pages[&page].blocks[0].bookmark.is_none());
        store.save(&saved, &workspace, Some(page))?;
        assert!(store.search("garden")?.is_empty());
        Ok(())
    }

    #[test]
    fn partial_refresh_preserves_the_card_and_rejects_removed_blocks() {
        let (mut workspace, page, block) = fixture();
        let mut metadata = BookmarkMetadata {
            url: ADDRESS.into(),
            title: Some("Before".into()),
            icon: Some(Arc::from("globe")),
            description: Some("Original summary".into()),
            site_name: Some("Notebook".into()),
            image: Some(BookmarkImage {
                data: "mock".into(),
                alt: None,
            }),
        };
        Preview {
            page,
            block,
            enrichment: false,
            metadata: metadata.clone(),
        }
        .apply(&mut workspace);
        metadata.title = Some("After".into());
        metadata.icon = None;
        metadata.description = None;
        metadata.site_name = None;
        metadata.image = None;
        Preview {
            page,
            block,
            enrichment: false,
            metadata: metadata.clone(),
        }
        .apply(&mut workspace);
        let refreshed = workspace.pages[&page].blocks[0].bookmark.as_ref().unwrap();
        assert_eq!(refreshed.title.as_deref(), Some("After"));
        assert_eq!(refreshed.icon.as_deref(), Some("globe"));
        assert_eq!(refreshed.description.as_deref(), Some("Original summary"));
        assert_eq!(refreshed.site_name.as_deref(), Some("Notebook"));
        assert_eq!(refreshed.image.as_ref().unwrap().data.as_ref(), "mock");
        workspace.pages.get_mut(&page).unwrap().blocks.clear();
        Preview {
            page,
            block,
            enrichment: false,
            metadata,
        }
        .apply(&mut workspace);
        assert!(workspace.pages[&page].blocks.is_empty());
    }
}
