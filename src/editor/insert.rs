//! Resolve the drop or insertion point after the picker/decoder returns.
//! Never write to the currently visible note just because focus changed.
use super::*;
use crate::attachments::Change;
use anyhow::{Context, Result, ensure};

impl Change {
    pub fn apply(self, ctx: &egui::Context, page: &mut Page) -> Result<Option<Id>> {
        ensure!(
            page.id == self.page && !page.trashed,
            "The destination page is unavailable"
        );
        ensure!(
            !page.locked,
            "Unlock the destination page before adding files"
        );
        let anchor = match self.placement {
            Placement::Property(_) | Placement::Form(_, _) => {
                anyhow::bail!("Choose a record for this file")
            }
            Placement::Widget(id, _)
            | Placement::Before(id)
            | Placement::After(id)
            | Placement::Replace(id)
            | Placement::Cursor(id, _) => Some(id),
            Placement::End(id) => id,
        };
        if let Some(map) = &page.mind_map {
            let node = match anchor {
                Some(id) => {
                    transfer::anchor_node(page, id).context("The insertion point was removed")?
                }
                None => map.root,
            };
            let mut draft = map_node::draft(page, node);
            let focus = self.apply_to_body(ctx, &mut draft, anchor)?;
            map_node::apply(page, node, draft);
            return Ok(focus);
        }
        self.apply_to_body(ctx, page, anchor)
    }

    fn apply_to_body(
        self,
        ctx: &egui::Context,
        page: &mut Page,
        anchor: Option<Id>,
    ) -> Result<Option<Id>> {
        let page = match anchor {
            Some(id) => page
                .containing(id)
                .context("The insertion point was removed")?,
            None => page,
        };
        let mut blocks = self.items.into_iter().map(|item| {
            if let (Some(preview), Some(file)) = (item.preview, &item.block.attachment) {
                media::cache(ctx, file.bytes.clone(), preview);
            }
            item.block
        });
        let locate = |id| index(page, id).context("The insertion point was removed");
        let (at, depth) = match self.placement {
            Placement::Property(_) | Placement::Form(_, _) => unreachable!(),
            Placement::Widget(id, slot) => {
                let i = locate(id)?;
                let gallery = slot == crate::widgets::FileSlot::Gallery;
                ensure!(blocks.len() > 0, "Missing file");
                ensure!(gallery || blocks.len() == 1, "Choose a single file");
                // Validate the whole batch before editing the original block.
                let mut updated = page.blocks[i].clone();
                for block in blocks {
                    ensure!(
                        !gallery
                            || matches!(block.kind, BlockKind::Image { .. })
                            || (block.kind == BlockKind::File
                                && block.attachment.as_deref().is_some_and(|file| matches!(
                                    crate::gallery_media::Format::of(file),
                                    crate::gallery_media::Format::Video(_)
                                ))),
                        "Choose images or videos for this gallery"
                    );
                    crate::widgets::attach(
                        &mut updated,
                        slot,
                        block.attachment.context("Missing file")?,
                    )?;
                }
                if updated.kind == BlockKind::Widget(crate::widgets::Kind::PdfExcerpt) {
                    crate::widgets::pdf::excerpt::imported(ctx, &updated);
                }
                page.blocks[i] = updated;
                return Ok(None);
            }
            Placement::Replace(id) => {
                let i = locate(id)?;
                let block = &mut page.blocks[i];
                let replacement = blocks.next().context("Missing replacement")?;
                ensure!(
                    std::mem::discriminant(&block.kind)
                        == std::mem::discriminant(&replacement.kind),
                    "The attachment changed before it could be replaced"
                );
                block.attachment = replacement.attachment;
                return Ok(None);
            }
            Placement::Before(id) => {
                let i = locate(id)?;
                (i, page.blocks[i].depth)
            }
            Placement::After(id) => {
                let i = locate(id)?;
                (edit::subtree_end(&page.blocks, i), page.blocks[i].depth)
            }
            Placement::Cursor(id, offset) => {
                let i = locate(id)?;
                let block = &mut page.blocks[i];
                let depth = block.depth;
                if block.kind == BlockKind::Paragraph && offset < block.text.len() {
                    let offset = snap(&block.text.plain(), offset);
                    if offset == 0 {
                        (i, depth)
                    } else {
                        let mut tail = Block::of(BlockKind::Paragraph);
                        tail.depth = depth;
                        tail.text = block.text.slice(offset..block.text.len());
                        block.text = block.text.slice(0..offset);
                        page.blocks.insert(i + 1, tail);
                        (i + 1, depth)
                    }
                } else if block.kind == BlockKind::Paragraph && block.text.is_empty() {
                    (i, depth)
                } else {
                    (edit::subtree_end(&page.blocks, i), depth)
                }
            }
            Placement::End(_) => {
                let n = page.blocks.len();
                if let Some(b) = page.blocks.last()
                    && b.kind == BlockKind::Paragraph
                    && b.text.is_empty()
                    && edit::visible(&page.blocks).last() == Some(n - 1)
                {
                    (n - 1, b.depth)
                } else {
                    (n, 0)
                }
            }
        };
        let after = at + blocks.len();
        page.blocks.splice(
            at..at,
            blocks.map(|mut block| {
                block.depth = depth;
                block
            }),
        );
        // Preserve the empty slash-command paragraph as a place to keep typing.
        if page
            .blocks
            .get(after)
            .is_none_or(|b| !editable(b.kind) || b.kind == BlockKind::Bookmark)
        {
            let mut tail = Block::of(BlockKind::Paragraph);
            tail.depth = depth;
            page.blocks.insert(after, tail);
        }
        Ok(Some(page.blocks[after].id))
    }
}
