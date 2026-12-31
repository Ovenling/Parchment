use super::*;

pub(super) fn create(w: &mut Workspace, args: &Json) -> Result<Json> {
    let parent = parent(w, args)?;
    let title = name_arg(args, "title")?;
    let blocks = args
        .get("text")
        .map(|_| -> Result<Vec<_>> {
            let text = str_arg(args, "text")?;
            ensure!(
                text.split('\n').count() <= 1000,
                "At most 1000 paragraphs per page creation"
            );
            Ok(text
                .split('\n')
                .map(|line| {
                    let mut block = Block::of(BlockKind::Paragraph);
                    block.text = RichText::from_plain(line.trim_end_matches('\r'));
                    block
                })
                .collect())
        })
        .transpose()?;
    let page_id = w.add_page(&title, parent);
    if let Some(blocks) = blocks {
        w.pages.get_mut(&page_id).unwrap().blocks = blocks;
    }
    Ok(json!({"page_id":page_id,"title":title}))
}

fn check_tree(w: &Workspace, source: Id, moving_to: Option<Id>) -> Result<()> {
    for page in w.owned_pages(source, moving_to.is_some()) {
        ensure!(
            moving_to != Some(page.id),
            "Cannot move a page into itself or its descendants"
        );
        ensure!(
            (!page.locked && w.library.ai_prompt != Some(page.id)) || w.is_hidden(page.id),
            "This page contains a locked page or the system prompt"
        );
    }
    Ok(())
}

pub(super) fn copy(w: &mut Workspace, args: &Json) -> Result<Json> {
    let source = key(args, "page_id")?;
    writable(w, source)?;
    let title = args
        .get("title")
        .map(|_| name_arg(args, "title"))
        .transpose()?;
    let target = if args.get("parent_id").is_some() {
        parent(w, args)?
    } else {
        let existing = w.parent(source);
        if let Some(id) = existing {
            writable(w, id)?;
        }
        existing
    };
    let owner = w
        .collections
        .values()
        .find(|db| db.records.contains_key(&source));
    if let Some(db) = owner {
        ensure!(
            args.get("parent_id").is_none(),
            "Omit parent_id to copy a record in its database"
        );
        // A standalone record copy writes the inverse side of paired relations.
        for (field, value) in &db.records[&source] {
            if let Value::Relation(ids) = value
                && db.property(*field).is_some_and(|p| p.inverse.is_some())
            {
                for &id in ids {
                    writable(w, id)?;
                }
            }
        }
    }
    let database = owner.map(|db| db.id);
    check_tree(w, source, None)?;
    let copy = w.copy_page_to(source, target, title)?;
    Ok(
        json!({"page_id":copy,"source_page_id":source,"title":w.item_name(copy),
        "parent_id":target,"database_id":database}),
    )
}

pub(super) fn move_page(w: &mut Workspace, args: &Json) -> Result<Json> {
    let id = key(args, "page_id")?;
    writable(w, id)?;
    ensure!(
        args.get("parent_id").is_some(),
        "Provide parent_id, or null for root"
    );
    ensure!(
        !w.collections
            .values()
            .any(|db| db.records.contains_key(&id)),
        "A record belongs to its database"
    );
    let target = parent(w, args)?;
    let previous = w.parent(id);
    if let Some(old) = previous {
        writable(w, old)?;
    }
    check_tree(w, id, target)?;
    ensure!(w.set_parent(id, target), "Invalid or unchanged page parent");
    Ok(json!({"page_id":id,"action":"move","parent_id":target,"previous_parent_id":previous}))
}

pub(super) fn trash(w: &mut Workspace, page_id: Id, restore: bool) -> Result<Json> {
    let page = w.pages.get(&page_id).context("Page not found")?;
    if restore {
        ensure!(
            page.trashed,
            "Restore the trashed parent or database instead"
        );
        let hidden_prompt = w.library.ai_prompt.filter(|&id| w.is_hidden(id));
        w.restore_item(page_id);
        ensure!(
            hidden_prompt.is_none_or(|id| w.is_hidden(id)),
            "Restore the system prompt manually"
        );
    } else {
        writable(w, page_id)?;
        ensure!(
            !w.pages.values().any(
                |child| (child.locked || w.library.ai_prompt == Some(child.id))
                    && !w.is_hidden(child.id)
                    && w.ancestors(child.id).contains(&page_id)
            ),
            "This page contains a locked page or the system prompt"
        );
        w.pages.get_mut(&page_id).unwrap().trashed = true;
    }
    Ok(json!({"page_id":page_id,"trashed":!restore}))
}

fn checked(args: &Json) -> Result<Option<bool>> {
    args.get("checked")
        .map(|value| value.as_bool().context("checked must be a boolean"))
        .transpose()
}

fn block(args: &Json) -> Result<Block> {
    let kind = match args
        .get("kind")
        .map(|_| str_arg(args, "kind"))
        .transpose()?
        .unwrap_or("paragraph")
    {
        "paragraph" => BlockKind::Paragraph,
        "heading1" => BlockKind::Heading1,
        "heading2" => BlockKind::Heading2,
        "heading3" => BlockKind::Heading3,
        "bullet" => BlockKind::Bullet,
        "numbered" => BlockKind::Numbered,
        "checklist" => BlockKind::Checklist {
            checked: checked(args)?.unwrap_or(false),
        },
        "quote" => BlockKind::Quote,
        "toggle" => BlockKind::Toggle { collapsed: false },
        "code" => BlockKind::Code {
            language: crate::syntax::Language::Auto,
        },
        "divider" => BlockKind::Divider,
        _ => bail!("Unsupported block kind"),
    };
    ensure!(
        matches!(kind, BlockKind::Checklist { .. }) || args.get("checked").is_none(),
        "Only a checklist can be checked"
    );
    let mut block = Block::of(kind);
    if kind == BlockKind::Divider {
        ensure!(
            args.get("text").is_none_or(|text| text == ""),
            "Dividers cannot have text"
        );
    } else {
        block.text = RichText::from_plain(str_arg(args, "text")?);
    }
    Ok(block)
}

fn update(block: &mut Block, args: &Json) -> Result<()> {
    ensure!(
        args.get("text").is_some() || args.get("checked").is_some(),
        "Provide text or checked"
    );
    if let Some(value) = checked(args)? {
        let BlockKind::Checklist { checked } = &mut block.kind else {
            bail!("Only a checklist can be checked")
        };
        *checked = value;
    }
    if args.get("text").is_none() {
        ensure!(args.get("find").is_none(), "A replacement requires text");
        return Ok(());
    }
    ensure!(
        matches!(
            block.kind,
            BlockKind::Paragraph
                | BlockKind::Heading1
                | BlockKind::Heading2
                | BlockKind::Heading3
                | BlockKind::Bullet
                | BlockKind::Numbered
                | BlockKind::Checklist { .. }
                | BlockKind::Quote
                | BlockKind::Code { .. }
                | BlockKind::Toggle { .. }
                | BlockKind::ToggleHeading { .. }
                | BlockKind::Callout { .. }
                | BlockKind::File
                | BlockKind::Image { .. }
        ),
        "This block does not have editable body text"
    );
    let text = str_arg(args, "text")?;
    let range = if args.get("find").is_some() {
        let needle = str_arg(args, "find")?;
        let plain = block.text.plain();
        ensure!(!needle.is_empty(), "Empty search text");
        let index = plain
            .find(needle)
            .context("Text no longer found in this block")?;
        ensure!(
            plain.rfind(needle) == Some(index),
            "Text appears more than once. Include enough surrounding text to identify a unique match."
        );
        let start = plain[..index].chars().count();
        start..start + needle.chars().count()
    } else {
        0..block.text.len()
    };
    let marks = block.text.marks_at((range.start + 1).min(block.text.len()));
    block.text.replace(range, RichText::with_marks(text, marks));
    Ok(())
}

pub(super) fn edit(w: &mut Workspace, args: &Json) -> Result<Json> {
    let action = str_arg(args, "action")?;
    if action == "move" {
        only(args, &["page_id", "action", "parent_id"])?;
        return move_page(w, args);
    }
    let id = key(args, "page_id")?;
    writable(w, id)?;
    let mut result = json!({"page_id":id,"action":action});
    match action {
        "rename" => {
            only(args, &["page_id", "action", "title"])?;
            let title = name_arg(args, "title")?;
            w.pages.get_mut(&id).unwrap().title = title;
        }
        "append" => {
            only(args, &["page_id", "action", "kind", "text", "checked"])?;
            let new = block(args)?;
            result["block_id"] = json!(new.id);
            let page = w.pages.get_mut(&id).unwrap();
            if let [old] = page.blocks.as_mut_slice()
                && old.kind == BlockKind::Paragraph
                && old.text.is_empty()
                && old.background.is_none()
            {
                // Reuse the empty page placeholder and its link target.
                *old = Block { id: old.id, ..new };
                result["block_id"] = json!(old.id);
            } else {
                page.blocks.push(new);
            }
        }
        "insert_before" | "insert_after" | "update" | "delete_block" => {
            let block_id = key(args, "block_id")?;
            let page = w
                .pages
                .get_mut(&id)
                .unwrap()
                .containing(block_id)
                .context("Block not found on that page")?;
            ensure!(!page.locked, "Panel is locked");
            let at = page.blocks.iter().position(|b| b.id == block_id).unwrap();
            result["block_id"] = json!(block_id);
            if action == "update" {
                only(
                    args,
                    &["page_id", "action", "block_id", "text", "find", "checked"],
                )?;
                update(&mut page.blocks[at], args)?;
            } else if action == "delete_block" {
                only(args, &["page_id", "action", "block_id"])?;
                page.remove_block(at);
            } else {
                only(
                    args,
                    &["page_id", "action", "block_id", "kind", "text", "checked"],
                )?;
                let mut new = block(args)?;
                new.depth = page.blocks[at].depth;
                result["block_id"] = json!(new.id);
                let index = if action == "insert_before" {
                    at
                } else {
                    // Inserting a sibling must not inadvertently adopt descendants.
                    at + 1
                        + page.blocks[at + 1..]
                            .iter()
                            .take_while(|b| b.depth > new.depth)
                            .count()
                };
                if let Some(map) = &mut page.mind_map {
                    let node = map.owner(page.blocks[at].id);
                    if node != map.root {
                        map.owners.insert(new.id, node);
                    }
                }
                page.blocks.insert(index, new);
            }
        }
        _ => bail!("Unknown page action"),
    }
    Ok(result)
}
