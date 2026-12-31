use super::*;
use crate::{
    attachments::{Placement, Request},
    widgets::{Event, FileSlot},
};

impl Notebook {
    pub(super) fn widget_event(&mut self, ctx: &egui::Context, owner: Id, block: Id, event: Event) {
        if self.workspace.pages.get(&owner).is_some_and(|p| p.locked)
            && !matches!(
                event,
                Event::Save(_)
                    | Event::Open(_)
                    | Event::Page(_)
                    | Event::Database(_)
                    | Event::Search(_)
                    | Event::OpenPdf { .. }
                    | Event::Jump(..)
                    | Event::PageShortcut { .. }
            )
        {
            return;
        }
        let request = match event {
            Event::Pick(slot) => Some(Request::Choose(
                Placement::Widget(block, slot),
                matches!(
                    slot,
                    FileSlot::Image | FileSlot::SecondImage | FileSlot::Gallery
                ),
            )),
            Event::Save(file) => Some(Request::Save(file)),
            Event::Open(file) => Some(Request::Open(file)),
            Event::Search(selection) => {
                self.open_query_hit(ctx, *selection);
                None
            }
            Event::Database(id) => {
                if !self.workspace.is_hidden(id) {
                    self.navigate(Route::Collection(id));
                }
                None
            }
            Event::OpenPdf { source, number } => {
                if let Some(id) = self.workspace.block_owner(source)
                    && let Some(block) = self.workspace.pages[&id].find_block(|b| b.id == source)
                    && let Some(file) = &block.attachment
                {
                    if block.kind == BlockKind::Widget(crate::widgets::Kind::Pdf) {
                        self.follow_block(source, None);
                        crate::widgets::pdf::reveal(ctx, source, number, "");
                    } else {
                        self.pdf_index.open_file(file.clone(), number);
                    }
                    ctx.request_repaint();
                }
                None
            }
            Event::Page(id) => {
                self.navigate(Route::Page(id));
                None
            }
            Event::PageShortcut {
                page,
                destination,
                block,
            } => {
                self.queue_page_open(Route::Page(page), destination, block);
                None
            }
            Event::Jump(id, target) => {
                if !self.workspace.is_hidden(id) {
                    if !matches!(self.route(), Route::Page(p) | Route::Record { page: p, .. } if p == id)
                    {
                        self.navigate(Route::Page(id));
                    }
                    if let Some(page) = self.workspace.pages.get_mut(&id) {
                        self.tabs.current_mut().reveal_block(page, target);
                    }
                }
                None
            }
            Event::Check(id, target) => {
                if let Some(page) = self
                    .workspace
                    .pages
                    .get_mut(&id)
                    .filter(|p| !p.locked)
                    .and_then(|p| p.containing(target))
                    && let Some(b) = page.blocks.iter_mut().find(|b| b.id == target)
                    && let BlockKind::Checklist { checked } = &mut b.kind
                {
                    *checked = !*checked;
                }
                None
            }
            Event::Sync(source) => {
                source.propagate(&mut self.workspace);
                None
            }
            Event::Run(steps, editor) => {
                if self.status.as_ref().is_some_and(Notice::is_step) {
                    self.status = None;
                }
                match steps.run(&mut self.workspace, owner, block) {
                    Ok(Some(id)) if self.workspace.collections.contains_key(&id) => {
                        self.navigate(Route::Collection(id))
                    }
                    Ok(Some(id)) => self.navigate(Route::Page(id)),
                    Ok(None) => {}
                    Err(err) => self.status = Some(crate::widgets::action_failure(editor, &err)),
                }
                None
            }
            Event::InsertExcerpt(_) | Event::AddNote | Event::RemoveNote(_) => None,
        };
        if let Some(request) = request {
            self.transfers
                .enqueue(self.tabs.current().id, owner, request);
        }
    }
}
