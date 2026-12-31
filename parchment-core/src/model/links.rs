//! Resolve links against the current placement, including blocks in inactive tabs.
use super::*;

impl Workspace {
    pub fn block_owner(&self, block: Id) -> Option<Id> {
        self.pages
            .values()
            .find(|page| page.find_block(|b| b.id == block).is_some())
            .map(|p| p.id)
            .filter(|id| !self.is_hidden(*id))
    }

    /// (source page, source block, destination page). Keep one reference per
    /// block and destination even when a formatted link spans multiple runs.
    pub fn page_links(&self) -> Vec<(Id, Id, Id)> {
        let hidden = self.hidden_pages();
        let mut owners = BTreeMap::new();
        let mut links = Vec::new();
        for page in self.pages.values().filter(|p| !hidden.contains(&p.id)) {
            page.visit_blocks(&mut |b| {
                if let BlockKind::ChildPage { page: target }
                | BlockKind::PageEmbed { page: Some(target) }
                | BlockKind::PageLink { page: Some(target) } = b.kind
                {
                    links.push((page.id, b.id, Link::Page(target)));
                }
                match b.widget.as_deref() {
                    Some(crate::widgets::Widget::PdfExcerpt(clip)) => {
                        if let Some(target) = clip.source {
                            owners.insert(target, None);
                            links.push((page.id, b.id, Link::Block(target)));
                        }
                    }
                    Some(crate::widgets::Widget::RecordComparison(state)) => {
                        if let Some(db) = state.database.and_then(|id| self.collections.get(&id)) {
                            for &id in &state.records {
                                if db.records.contains_key(&id) {
                                    links.push((page.id, b.id, Link::Page(id)));
                                }
                            }
                        }
                    }
                    _ => {}
                }
                for run in &b.text.runs {
                    if let Some(link @ (Link::Page(_) | Link::Block(_))) = &run.marks.link {
                        if let Link::Block(target) = link {
                            owners.insert(*target, None);
                        }
                        links.push((page.id, b.id, link.clone()));
                    }
                }
            });
        }
        // Most notebooks only have page links. Avoid an index of every block
        // on every frame, and resolve all requested targets in a single pass.
        if !owners.is_empty() {
            for page in self.pages.values().filter(|p| !hidden.contains(&p.id)) {
                page.visit_blocks(&mut |b| {
                    if let Some(owner) = owners.get_mut(&b.id) {
                        *owner = Some(page.id);
                    }
                });
            }
        }
        let mut seen = BTreeSet::new();
        links
            .into_iter()
            .filter_map(|(page, block, link)| {
                let target = match link {
                    Link::Page(id) if self.pages.contains_key(&id) && !hidden.contains(&id) => id,
                    Link::Block(id) => owners[&id]?,
                    _ => return None,
                };
                let edge = (page, block, target);
                seen.insert(edge).then_some(edge)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(link: Link) -> Block {
        let mut b = Block::of(BlockKind::Paragraph);
        b.text = RichText::with_marks(
            "Details",
            Marks {
                link: Some(link),
                ..Default::default()
            },
        );
        b
    }

    #[test]
    fn selected_blocks_follow_source_edits_and_order_without_expanding_the_selection() {
        let mut source = Page::new("Source");
        let first = source.blocks[0].id;
        let mut nested = Block::of(BlockKind::Quote);
        nested.text = RichText::from_plain("Draft");
        let quote = nested.id;
        let layout = Block::in_layout(vec![nested, Block::of(BlockKind::Bullet)]);
        let container = layout.id;
        source.blocks.push(layout);
        let ids = [quote, first, quote, new_id()];
        let selected = source.selected_blocks(&ids);
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].id, first);
        assert_eq!(selected[1].text.plain(), "Draft");
        assert_eq!(source.selected_blocks(&[container, quote]).len(), 2);
        source.blocks.swap(0, 1);
        source.visit_blocks_mut(&mut |block| {
            if block.id == quote {
                block.text = RichText::from_plain("Revised");
            }
        });
        let selected = source.selected_blocks(&ids);
        assert_eq!(selected[0].text.plain(), "Revised");
        assert_eq!(selected[1].id, first);
        let layout = source.blocks.remove(0);
        assert!(source.selected_blocks(&[quote]).is_empty());
        assert!(source.selected_blocks(&[]).is_empty());
        source.blocks.push(layout);
        assert_eq!(source.selected_blocks(&[quote])[0].text.plain(), "Revised");
    }

    #[test]
    fn backlinks_follow_nested_blocks_across_moves_and_trash() -> Result<()> {
        let mut w = Workspace::default();
        let first = w.add_page("First", None);
        let second = w.add_page("Second", None);
        let source = w.add_page("Source", None);
        let target = w.pages[&first].blocks[0].id;
        let mut link = reference(Link::Block(target));
        link.text.format(2..4, |m| m.bold = true);
        let source_block = link.id;
        w.pages.get_mut(&source).unwrap().blocks = vec![Block::in_layout(vec![link])];
        assert_eq!(w.page_links(), vec![(source, source_block, first)]);
        let moved = w.pages.get_mut(&first).unwrap().blocks.pop().unwrap();
        w.pages.get_mut(&second).unwrap().blocks = vec![Block::in_layout(vec![moved])];
        assert_eq!(w.block_owner(target), Some(second));
        assert_eq!(w.page_links(), vec![(source, source_block, second)]);
        w.pages.get_mut(&second).unwrap().trashed = true;
        assert!(w.page_links().is_empty());
        assert_eq!(w.block_owner(target), None);
        w.restore_item(second);
        assert_eq!(w.page_links(), vec![(source, source_block, second)]);
        w.pages.get_mut(&second).unwrap().trashed = true;
        w.delete_forever(Some(second))?;
        let b = w.pages[&source]
            .find_block(|b| b.id == source_block)
            .unwrap();
        assert_eq!(b.text.plain(), "Details");
        assert!(b.text.runs.iter().all(|r| r.marks.link.is_none()));
        Ok(())
    }

    #[test]
    fn linked_excerpts_and_compared_records_have_backlinks_while_visible() {
        use crate::{
            database::Collection,
            widgets::{Kind, Widget, pdf::Excerpt, records::Comparison},
        };
        let mut w = Workspace::default();
        let page = w.add_page("Notes", None);
        let book = w.add_page("Reference", None);
        let pdf = Block::of(BlockKind::Widget(Kind::Pdf));
        let mut clip = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
        clip.widget = Some(
            Widget::PdfExcerpt(Excerpt {
                source: Some(pdf.id),
                ..Default::default()
            })
            .into(),
        );
        w.pages.get_mut(&book).unwrap().blocks = vec![Block::in_layout(vec![pdf])];
        let mut db = Collection::new("Covers");
        let [a, b] = ["Linen", "Cotton"].map(|s| db.add_record(&mut w.pages, s));
        let mut comparison = Block::of(BlockKind::Widget(Kind::RecordComparison));
        comparison.widget = Some(
            Widget::RecordComparison(Comparison {
                database: Some(db.id),
                records: vec![a, b],
                differences_only: false,
            })
            .into(),
        );
        let dbid = db.id;
        w.collections.insert(db.id, db);
        let refs = [
            (page, clip.id, book),
            (page, comparison.id, a),
            (page, comparison.id, b),
        ];
        w.pages.get_mut(&page).unwrap().blocks = vec![clip, comparison];
        assert_eq!(w.page_links(), refs);
        w.pages.get_mut(&a).unwrap().trashed = true;
        w.pages.get_mut(&book).unwrap().trashed = true;
        assert_eq!(w.page_links(), [refs[2]]);
        w.library.trashed_databases.insert(dbid);
        assert!(w.page_links().is_empty());
    }

    #[test]
    fn copying_and_instantiating_rewire_only_owned_targets() -> Result<()> {
        let mut w = Workspace::default();
        let root = w.add_page("Root", None);
        let outside = w.add_page("External", None);
        let internal = Block::of(BlockKind::Heading2);
        let target = internal.id;
        let external = w.pages[&outside].blocks[0].id;
        w.pages.get_mut(&root).unwrap().blocks = vec![
            reference(Link::Block(target)),
            reference(Link::Block(external)),
            Block::in_layout(vec![internal]),
        ];
        let copy = w.duplicate(root, false)?;
        let template = w.save_template(root, "Example", false)?;
        w.pages.get_mut(&root).unwrap().trashed = true;
        w.delete_forever(Some(root))?;
        let instance = w.use_template(template, None)?;
        for id in [copy, instance] {
            let page = &w.pages[&id];
            let copied = page
                .find_block(|b| b.kind == BlockKind::Heading2)
                .unwrap()
                .id;
            assert_ne!(copied, target);
            assert_eq!(
                page.blocks[0].text.runs[0].marks.link,
                Some(Link::Block(copied))
            );
            assert_eq!(
                page.blocks[1].text.runs[0].marks.link,
                Some(Link::Block(external))
            );
        }
        w.validate()
    }

    #[test]
    fn block_group_copy_redirects_internal_links_only() {
        let target = Block::of(BlockKind::Heading3);
        let first = reference(Link::Block(target.id));
        let local = reference(Link::Block(first.id));
        let destination = new_id();
        let mut copy = vec![first, target, local];
        remap_blocks(&mut copy, Some(destination));
        assert_eq!(copy[0].id, destination);
        assert_eq!(
            copy[0].text.runs[0].marks.link,
            Some(Link::Block(copy[1].id))
        );
        assert_eq!(
            copy[2].text.runs[0].marks.link,
            Some(Link::Block(destination))
        );
    }
}
