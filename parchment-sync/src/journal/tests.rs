use super::*;
use parchment_core::{
    database::{Collection, PropertyKind, Value},
    model::{Attachment, Block, BlockKind, RichText},
};

fn peer(index: u128) -> Id {
    Id::from_u128(index)
}

fn initial() -> Result<(Journal, Workspace, Id)> {
    let mut first = Workspace::default();
    let page = first.add_page("Notes", None);
    let mut journal = Journal::default();
    journal.capture(peer(1), &first)?;
    Ok((journal, first, page))
}

fn current(journal: &Journal) -> Result<Workspace> {
    match journal.materialize()? {
        Materialized::Clean(doc) => Ok(doc),
        Materialized::Conflict(_) => bail!("Unexpected conflict"),
    }
}

fn conflict(journal: &Journal) -> Result<Box<Review>> {
    match journal.materialize()? {
        Materialized::Conflict(review) => Ok(review),
        _ => bail!("Expected conflict"),
    }
}

fn entries(journal: &Journal) -> Result<Vec<(Dot, Vec<u8>)>> {
    journal.entries_since(&Vector::new())
}

fn join(a: &Journal, b: &Journal) -> Result<Journal> {
    let mut all = entries(a)?;
    all.extend(b.entries_since(&a.vector())?);
    all.reverse();
    Journal::from_entries(all)
}

fn titled(root: &Journal, page: Id, device: u128, name: &str) -> Result<Journal> {
    let mut fork = Journal::from_entries(entries(root)?)?;
    let mut doc = current(&fork)?;
    doc.pages.get_mut(&page).unwrap().title = name.to_owned();
    fork.capture(peer(device), &doc)?;
    Ok(fork)
}

#[test]
fn selected_embed_and_concurrent_source_edit_survive_journal_replay() -> Result<()> {
    let (mut desktop, mut doc, source) = initial()?;
    let selected = doc.pages[&source].blocks[0].id;
    let host = doc.add_page("Map", None);
    let page = doc.pages.get_mut(&host).unwrap();
    page.mind_map = Some(Default::default());
    page.blocks[0] = Block::of(BlockKind::PageEmbed { page: Some(source) });
    desktop.capture(peer(1), &doc)?;
    let mut phone = Journal::from_entries(entries(&desktop)?)?;
    let mut remote = doc.clone();
    remote.pages.get_mut(&host).unwrap().blocks[0]
        .embedded_blocks
        .push(selected);
    phone.capture(peer(2), &remote)?;
    doc.pages.get_mut(&source).unwrap().blocks[0].text = RichText::from_plain("Revised");
    desktop.capture(peer(1), &doc)?;
    let merged = current(&join(&desktop, &phone)?)?;
    let embed = &merged.pages[&host].blocks[0];
    assert_eq!(embed.embedded_blocks, [selected]);
    assert!(embed.text.is_empty());
    let resolved = merged.pages[&source].selected_blocks(&embed.embedded_blocks);
    assert_eq!(resolved[0].text.plain(), "Revised");
    Ok(())
}

#[test]
fn mind_map_layout_edits_and_concurrent_branches_converge_after_replay() -> Result<()> {
    let (mut desktop, mut original, id) = initial()?;
    let target = original.add_page("Specs", None);
    let map = original
        .pages
        .get_mut(&id)
        .unwrap()
        .mind_map
        .insert(Default::default());
    let root = map.root;
    desktop.capture(peer(1), &original)?;
    let mut phone = Journal::from_entries(entries(&desktop)?)?;
    assert_eq!(current(&phone)?, original);
    let mut on_phone = original.clone();
    let remote = Block::of(BlockKind::PageEmbed { page: Some(target) });
    let there = on_phone
        .pages
        .get_mut(&id)
        .unwrap()
        .add_map_node(root, remote.clone())
        .unwrap();
    phone.capture(peer(2), &on_phone)?;
    let local = Block::of(BlockKind::Checklist { checked: false });
    let here = original
        .pages
        .get_mut(&id)
        .unwrap()
        .add_map_node(root, local.clone())
        .unwrap();
    desktop.capture(peer(1), &original)?;
    let mut shared = join(&desktop, &phone)?;
    let mut merged = current(&shared)?;
    assert_eq!(merged, current(&join(&phone, &desktop)?)?);
    let map = merged
        .pages
        .get_mut(&id)
        .unwrap()
        .mind_map
        .as_mut()
        .unwrap();
    assert_eq!(map.nodes.len(), 3);
    assert_eq!(map.owner(local.id), here);
    assert_eq!(map.owner(remote.id), there);
    assert!(map.reparent(here, there));
    map.nodes[1].x = -100;
    map.nodes[1].size = Some([290, 142]);
    shared.capture(peer(2), &merged)?;
    assert_eq!(current(&join(&desktop, &shared)?)?, merged);
    Ok(())
}

#[test]
fn workspace_renames_and_imported_origins_replicate_as_library_changes() -> Result<()> {
    let (mut root, mut doc, page) = initial()?;
    doc.library.workspace_id = Some(peer(20));
    root.capture(peer(1), &doc)?;
    let mut phone = Journal::from_entries(entries(&root)?)?;
    let mut desktop = Journal::from_entries(entries(&root)?)?;
    let mut renamed = doc.clone();
    renamed.rename("Household")?;
    renamed.library.merged_sources.insert(peer(21));
    phone.capture(peer(2), &renamed)?;
    doc.library.merged_sources.insert(peer(22));
    doc.pages.get_mut(&page).unwrap().wide = true;
    desktop.capture(peer(3), &doc)?;
    let merged = current(&join(&desktop, &phone)?)?;
    assert_eq!(merged.name(), "Household");
    assert_eq!(merged.library.workspace_id, Some(peer(20)));
    assert_eq!(merged.library.merged_sources, [peer(21), peer(22)].into());
    assert!(merged.pages[&page].wide);
    assert_eq!(current(&join(&phone, &desktop)?)?, merged);

    doc.rename("Recipes")?;
    desktop.capture(peer(3), &doc)?;
    let mut combined = join(&phone, &desktop)?;
    let mut review = conflict(&combined)?;
    assert!(!review.whole);
    assert_eq!(review.conflicts.len(), 1);
    assert_eq!(review.conflicts[0].label, "Workspace name");
    let expected = review.conflicts[0].remote.clone();
    review.choices[0] = Some(Side::Remote);
    combined.resolve(peer(2), &mut review)?;
    let resolved = current(&combined)?;
    assert_eq!(resolved.name(), expected);
    assert_eq!(
        resolved.library.merged_sources,
        merged.library.merged_sources
    );
    assert!(resolved.pages[&page].wide);
    assert_eq!(current(&join(&desktop, &combined)?)?, resolved);
    Ok(())
}

#[test]
fn relay_carries_offline_edits_once_and_incremental_updates_converge() -> Result<()> {
    let (mut phone, original, page) = initial()?;
    let mut tablet = Journal::from_entries(entries(&phone)?)?;
    let mut desktop = Journal::from_entries(entries(&tablet)?)?;
    let mut edited = original.clone();
    edited.pages.get_mut(&page).unwrap().title = "By phone".into();
    phone.capture(peer(1), &edited)?;
    let delta = phone.entries_since(&tablet.vector())?;
    assert_eq!(delta.len(), 1);
    assert_eq!(delta[0].0, (peer(1), 2));
    tablet = join(&tablet, &phone)?;
    drop(phone);

    let mut note = original;
    note.pages.get_mut(&page).unwrap().wide = true;
    desktop.capture(peer(3), &note)?;
    let mut local = current(&tablet)?;
    local.pages.get_mut(&page).unwrap().blocks[0].text = RichText::from_plain("By tablet");
    tablet.capture(peer(2), &local)?;
    let mut combined = join(&desktop, &tablet)?;
    let merged = current(&combined)?;
    let mut expected = local;
    expected.pages.get_mut(&page).unwrap().wide = true;
    assert_eq!(merged, expected);
    assert_eq!(current(&join(&tablet, &desktop)?)?, expected);
    let vector = combined.vector();
    combined.capture(peer(3), &merged)?;
    assert_eq!(vector, combined.vector());
    let mut repeated = entries(&combined)?;
    repeated.extend(delta);
    let redundant = Journal::from_entries(repeated)?;
    assert!(redundant.entries_since(&vector)?.is_empty());
    assert_eq!(current(&redundant)?, merged);
    Ok(())
}

#[test]
fn delete_versus_edit_needs_a_choice_and_stale_reviews_never_overwrite() -> Result<()> {
    let (root, mut doc, page) = initial()?;
    let edited = titled(&root, page, 3, "Keep this")?;
    let mut removed = Journal::from_entries(entries(&root)?)?;
    doc.pages.remove(&page);
    removed.capture(peer(2), &doc)?;
    let mut combined = join(&edited, &removed)?;
    let mut review = conflict(&combined)?;
    review.before = Arc::new(current(&edited)?);
    assert_eq!(review.conflicts.len(), 1);
    assert!(combined.resolve(peer(2), &mut review).is_err());
    review.choices[0] = Some(Side::Remote);
    let mut newer = join(&combined, &titled(&root, page, 4, "Also changed")?)?;
    assert!(newer.resolve(peer(2), &mut review).is_err());
    combined.resolve(peer(2), &mut review)?;
    assert!(combined.resolve(peer(2), &mut review).is_err());
    assert_eq!(current(&combined)?, current(&edited)?);
    assert_eq!(current(&join(&removed, &combined)?)?, current(&edited)?);
    Ok(())
}

#[test]
fn three_conflicting_heads_can_be_reviewed_on_the_last_device() -> Result<()> {
    let (root, _, page) = initial()?;
    let a = titled(&root, page, 1, "First")?;
    let b = titled(&root, page, 2, "Second")?;
    let c = titled(&root, page, 3, "Third")?;
    let mut merged = join(&join(&a, &b)?, &c)?;
    let other_order = join(&join(&c, &b)?, &a)?;
    let mut first = conflict(&merged)?;
    assert_eq!(first.conflicts, conflict(&other_order)?.conflicts);
    let vector = merged.vector();
    first.choices.fill(Some(Side::Remote));
    merged.resolve(peer(3), &mut first)?;
    assert!(merged.entries_since(&vector)?.is_empty());
    let mut second = conflict(&merged)?;
    assert_ne!(first.conflicts, second.conflicts);
    assert!(merged.resolve(peer(3), &mut first).is_err());
    second.before = Arc::new(current(&c)?);
    second.choices.fill(Some(Side::Local));
    merged.resolve(peer(3), &mut second)?;
    assert_eq!(merged.entries_since(&vector)?.len(), 1);
    for branch in [&a, &b, &c] {
        assert_eq!(current(&join(branch, &merged)?)?, current(&b)?);
    }
    Ok(())
}

#[test]
fn resolving_a_prefix_includes_remaining_independent_changes() -> Result<()> {
    let (mut c, mut doc, page) = initial()?;
    let a = titled(&c, page, 1, "First")?;
    let b = titled(&c, page, 2, "Second")?;
    doc.pages.get_mut(&page).unwrap().wide = true;
    c.capture(peer(3), &doc)?;
    let mut merged = join(&join(&a, &c)?, &b)?;
    let mut first = conflict(&merged)?;
    first.choices.fill(Some(Side::Remote));
    merged.resolve(peer(3), &mut first)?;
    doc.pages.get_mut(&page).unwrap().title = "Second".into();
    assert_eq!(current(&join(&a, &merged)?)?, doc);
    Ok(())
}

#[test]
fn concurrent_followup_edits_use_the_merged_base_and_not_the_original() -> Result<()> {
    let (mut a, mut doc, page) = initial()?;
    let b = titled(&a, page, 2, "Shared")?;
    doc.pages.get_mut(&page).unwrap().wide = true;
    a.capture(peer(1), &doc)?;
    let common = join(&a, &b)?;
    let left = titled(&common, page, 1, "Newer")?;
    let mut right = join(&a, &b)?;
    let mut recent = current(&right)?;
    recent.pages.get_mut(&page).unwrap().wide = false;
    right.capture(peer(2), &recent)?;
    let merged = join(&right, &left)?;
    recent.pages.get_mut(&page).unwrap().title = "Newer".into();
    assert_eq!(current(&merged)?, recent);
    Ok(())
}

#[test]
fn contradictory_offline_resolutions_require_explicit_review() -> Result<()> {
    let (root, _, page) = initial()?;
    let a = titled(&root, page, 1, "Alpha")?;
    let b = titled(&root, page, 2, "Beta")?;
    let mut resolved_a = join(&a, &b)?;
    let mut resolved_b = join(&b, &a)?;
    for (device, journal, side) in [
        (1, &mut resolved_a, Side::Local),
        (2, &mut resolved_b, Side::Remote),
    ] {
        let mut review = conflict(journal)?;
        review.choices.fill(Some(side));
        journal.resolve(peer(device), &mut review)?;
    }
    let mut merged = join(&resolved_b, &resolved_a)?;
    let mut review = conflict(&merged)?;
    assert!(review.whole);
    review.choices.fill(Some(Side::Remote));
    merged.resolve(peer(2), &mut review)?;
    assert_eq!(current(&merged)?, current(&b)?);
    Ok(())
}

#[test]
fn rejects_wrong_dot_gaps_equivocation_and_unrelated_histories() -> Result<()> {
    let (root, _, page) = initial()?;
    let a = titled(&root, page, 2, "Alpha")?;
    let b = titled(&root, page, 2, "Beta")?;
    let mut all = entries(&a)?;
    assert!(Journal::from_entries(all[1..].to_owned()).is_err());
    all.extend(entries(&b)?);
    assert!(Journal::from_entries(all).is_err());
    let mut all = entries(&root)?;
    all[0].0 = (peer(3), 1);
    assert!(Journal::from_entries(all).is_err());
    let mut unrelated = Journal::default();
    unrelated.capture(peer(3), &Workspace::default())?;
    assert!(join(&root, &unrelated).is_err());
    Ok(())
}

#[test]
fn changes_only_send_changed_items_and_retain_large_files() -> Result<()> {
    let mut w = Workspace::default();
    let page = w.add_page("Media", None);
    let mut block = Block::of(BlockKind::File);
    let bytes: parchment_core::model::Media = vec![17; 64 * 1024].into();
    block.attachment = Some(Arc::new(Attachment {
        name: "test.bin".into(),
        bytes: bytes.clone(),
    }));
    let initial = w.pages.get_mut(&page).unwrap();
    initial.cover = Some(bytes);
    initial.blocks.push(block);
    let mut db = Collection::new("Numbers");
    let prop = db.add_property("Value", PropertyKind::Number);
    let row = db.add_record(&mut w.pages, "Row");
    db.add_record(&mut w.pages, "Untouched");
    let id = db.id;
    w.collections.insert(id, db);
    let mut journal = Journal::default();
    journal.capture(peer(1), &w)?;
    let prior = journal.vector();
    let p = w.pages.get_mut(&page).unwrap();
    p.title = "Revised".into();
    p.blocks[1].text = RichText::from_plain("Caption");
    p.blocks.swap(0, 1);
    w.collections
        .get_mut(&id)
        .unwrap()
        .records
        .get_mut(&row)
        .unwrap()
        .insert(prop, Value::Number(47.));
    w.library.favorites.insert(page);
    journal.capture(peer(2), &w)?;
    let delta = journal.entries_since(&prior)?;
    assert_eq!(delta.len(), 1);
    assert!(delta[0].1.len() < 4096);
    assert!(!String::from_utf8_lossy(&delta[0].1).contains("Untouched"));
    assert_eq!(current(&Journal::from_entries(entries(&journal)?)?)?, w);
    let p = w.pages.get_mut(&page).unwrap();
    p.cover = None;
    p.blocks.remove(0);
    journal.capture(peer(1), &w)?;
    assert_eq!(current(&journal)?, w);
    Ok(())
}

#[test]
fn cell_patches_preserve_files_and_handle_clear_add_delete() -> Result<()> {
    let mut doc = Workspace::default();
    let mut db = Collection::new("Projects");
    let status = db.add_property("Status", PropertyKind::Text);
    let file = db.add_property("Files", PropertyKind::Files);
    let row = db.add_record(&mut doc.pages, "Lamp");
    let removed = db.add_record(&mut doc.pages, "Desk");
    let id = db.id;
    let cells = db.records.get_mut(&row).unwrap();
    cells.insert(status, Value::Text("Working".into()));
    cells.insert(
        file,
        Value::Files(vec![Arc::new(Attachment {
            name: "unchanged.bin".into(),
            bytes: vec![29; 65536].into(),
        })]),
    );
    doc.collections.insert(id, db);
    let mut journal = Journal::default();
    journal.capture(peer(1), &doc)?;
    let before = journal.vector();
    let db = doc.collections.get_mut(&id).unwrap();
    db.records.get_mut(&row).unwrap().remove(&status);
    db.records.remove(&removed);
    db.tracking.stamps.remove(&removed);
    doc.pages.remove(&removed);
    let added = db.add_record(&mut doc.pages, "Wall");
    db.records
        .get_mut(&added)
        .unwrap()
        .insert(status, Value::Text("Next".into()));
    journal.capture(peer(1), &doc)?;
    let delta = &journal.entries_since(&before)?[0].1;
    assert!(delta.len() < 4096);
    assert!(!String::from_utf8_lossy(delta).contains("unchanged.bin"));
    assert_eq!(current(&Journal::from_entries(entries(&journal)?)?)?, doc);
    Ok(())
}

#[test]
fn edits_after_merge_do_not_retransmit_other_devices_attachments() -> Result<()> {
    let (mut phone, mut original, page) = initial()?;
    let tablet = titled(&phone, page, 2, "Tablet")?;
    let mut file = Block::of(BlockKind::File);
    file.attachment = Some(Arc::new(Attachment {
        name: "on the phone".into(),
        bytes: vec![25; 128 * 1024].into(),
    }));
    original.pages.get_mut(&page).unwrap().blocks.push(file);
    phone.capture(peer(1), &original)?;
    let mut desktop = join(&tablet, &phone)?;
    let mut expected = current(&desktop)?;
    let known = desktop.vector();
    expected.pages.get_mut(&page).unwrap().wide = true;
    desktop.capture(peer(3), &expected)?;
    let delta = desktop.entries_since(&known)?;
    assert_eq!(delta.len(), 1);
    assert!(delta[0].1.len() < 1024);
    assert_eq!(current(&join(&phone, &desktop)?)?, expected);
    Ok(())
}

#[test]
fn unrelated_three_way_edits_survive_a_deletion_review() -> Result<()> {
    let (mut source, mut w, page) = initial()?;
    let second = w.add_page("Second", None);
    source.capture(peer(1), &w)?;
    let mut removed = Journal::from_entries(entries(&source)?)?;
    let mut deleted = w.clone();
    deleted.pages.remove(&page);
    deleted.pages.get_mut(&second).unwrap().title = "Tablet edit".into();
    removed.capture(peer(2), &deleted)?;
    let edited = titled(&source, page, 3, "Modified concurrently")?;
    w.pages.get_mut(&second).unwrap().wide = true;
    source.capture(peer(1), &w)?;
    let mut merged = join(&join(&removed, &edited)?, &source)?;
    let mut review = conflict(&merged)?;
    assert_eq!(review.choices.len(), 1);
    review.choices.fill(Some(Side::Local));
    merged.resolve(peer(3), &mut review)?;
    deleted.pages.get_mut(&second).unwrap().wide = true;
    for other in [&source, &removed, &edited] {
        assert_eq!(current(&join(other, &merged)?)?, deleted);
    }
    Ok(())
}

#[test]
fn rejects_cycles_missing_transitive_predecessors_and_forged_resolutions() -> Result<()> {
    let (source, _, page) = initial()?;
    let branch = titled(&source, page, 2, "Second")?;
    let mut history = titled(&branch, page, 3, "Third")?;
    let second = (peer(2), 1);
    let third = (peer(3), 1);
    history
        .changes
        .get_mut(&second)
        .unwrap()
        .context
        .insert(third.0, third.1);
    assert!(Journal::from_entries(entries(&history)?).is_err());
    history
        .changes
        .get_mut(&second)
        .unwrap()
        .context
        .remove(&third.0);
    history
        .changes
        .get_mut(&third)
        .unwrap()
        .context
        .remove(&peer(1));
    assert!(Journal::from_entries(entries(&history)?).is_err());
    let mut bad = Journal::from_entries(entries(&source)?)?;
    bad.changes.get_mut(&(peer(1), 1)).unwrap().resolution = true;
    assert!(bad.materialize().is_err());
    Ok(())
}

#[test]
fn long_linear_history_uses_iterative_replay() -> Result<()> {
    let (mut journal, mut w, id) = initial()?;
    for i in 0..2048 {
        let mut next = w.clone();
        next.pages.get_mut(&id).unwrap().title = format!("Revision {i}");
        journal.append(peer(1), &w, &next, false);
        w = next;
    }
    assert_eq!(current(&journal)?, w);
    assert_eq!(
        journal
            .entries_since(&Vector::from([(peer(1), 2048)]))?
            .len(),
        1
    );
    Ok(())
}

#[test]
fn native_block_settings_replay_with_independent_source_changes() -> Result<()> {
    use parchment_core::{
        model::{CalloutTone, SavedSearch, TextColor, new_id},
        widgets::{
            Kind, Widget,
            connected::{Filter, Query},
            gallery,
            pdf::Excerpt,
            progress::Source,
            records::Comparison,
        },
    };
    use std::sync::Arc;

    let (mut desktop, mut doc, owner) = initial()?;
    let mut db = Collection::new("Materials");
    let records = ["Indigo", "Moss"].map(|title| db.add_record(&mut doc.pages, title));
    let comparison = Comparison {
        database: Some(db.id),
        records: records.to_vec(),
        differences_only: true,
    };
    let mut meter = Block::of(BlockKind::Progress);
    meter.progress = Some(Box::new(Source::Database {
        view: Some(db.views[0].id),
        property: None,
        status: None,
        target: 4.,
    }));
    doc.collections.insert(db.id, db);
    let query = new_id();
    doc.library.searches.insert(
        query,
        SavedSearch {
            name: "Work".into(),
            query: "type:task AND is:open".into(),
        },
    );
    let guide = doc.add_page("Manual", None);
    let mut pdf = Block::of(BlockKind::Widget(Kind::Pdf));
    let source = pdf.id;
    pdf.attachment = Some(Arc::new(Attachment {
        name: "Manual.pdf".into(),
        bytes: (&b"%PDF-test"[..]).into(),
    }));
    doc.pages.get_mut(&guide).unwrap().blocks.push(pdf);
    let mut callout = Block::of(BlockKind::Callout {
        tone: CalloutTone::Tip,
    });
    callout.background = Some(TextColor::Blue);
    callout.callout_icon = Some("book-open".into());
    meter.depth = 1;
    let blocks = &mut doc.pages.get_mut(&owner).unwrap().blocks;
    blocks.extend([callout, meter]);
    for widget in [
        Widget::RecordComparison(comparison),
        Widget::PdfExcerpt(Excerpt {
            source: Some(source),
            page: 2,
            region: [100, 200, 8100, 9000],
        }),
        Widget::Query(Query {
            filter: Filter::Saved(query),
            search: String::new(),
        }),
        Widget::Gallery(gallery::State {
            images: vec![gallery::Item::new(Arc::new(Attachment {
                name: "Clip.webm".into(),
                bytes: (&b"\x1a\x45\xdf\xa3webm"[..]).into(),
            }))],
            layout: gallery::Layout::Masonry,
        }),
    ] {
        let mut block = Block::of(BlockKind::Widget(widget.kind()));
        block.widget = Some(Arc::new(widget));
        blocks.push(block);
    }
    desktop.capture(peer(1), &doc)?;
    let mut phone = Journal::from_entries(entries(&desktop)?)?;
    let mut remote = current(&phone)?;
    assert_eq!(remote.pages[&owner], doc.pages[&owner]);
    remote.pages.get_mut(&records[0]).unwrap().title = "Navy".into();
    phone.capture(peer(2), &remote)?;
    let block = &mut doc.pages.get_mut(&owner).unwrap().blocks[4];
    let Widget::PdfExcerpt(clip) = Arc::make_mut(block.widget.as_mut().unwrap()) else {
        unreachable!()
    };
    clip.page = 3;
    desktop.capture(peer(1), &doc)?;
    let merged = current(&join(&desktop, &phone)?)?;
    assert_eq!(merged.pages[&owner], doc.pages[&owner]);
    assert_eq!(merged.pages[&records[0]].title, "Navy");
    merged.validate()
}
