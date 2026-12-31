//! Keep the top-level primary file in block_attachments. A QR logo, a
//! comparison's second image, gallery items and files in nested layouts are
//! keyed by their owner inside the outer row. Small descriptors remain in JSON.
use super::*;
use crate::widgets::Widget;
use std::borrow::Cow;

pub(super) type Files = BTreeMap<String, Media>;

fn has_media(widget: &Widget) -> bool {
    !widget.panels().is_empty() || matches!(widget, Widget::Gallery(g) if !g.images.is_empty())
}

fn visit(
    block: &mut Block,
    primary: bool,
    bytes: &mut impl FnMut(String, &mut Media) -> Result<()>,
) -> Result<()> {
    if primary && let Some(file) = &mut block.attachment {
        bytes(block.id.to_string(), &mut Arc::make_mut(file).bytes)?;
    }
    if let Some(file) = &mut block.secondary {
        bytes(
            format!("{}/secondary", block.id),
            &mut Arc::make_mut(file).bytes,
        )?;
    }
    if let Some(widget) = block.widget.as_mut().filter(|w| has_media(w)) {
        let widget = Arc::make_mut(widget);
        if let Widget::Gallery(gallery) = widget {
            for item in &mut gallery.images {
                bytes(
                    format!("{}/gallery/{}", block.id, item.id),
                    &mut Arc::make_mut(&mut item.image).bytes,
                )?;
            }
        }
        for panel in widget.panels_mut() {
            if let Some(cover) = &mut panel.cover {
                bytes(format!("{}/cover", panel.id), cover)?;
            }
            for nested in &mut panel.blocks {
                visit(nested, true, bytes)?;
            }
        }
    }
    Ok(())
}

pub(super) fn detach(block: &mut Block, primary: bool, files: &mut Files) -> Result<()> {
    visit(block, primary, &mut |id, bytes| {
        ensure!(
            files.insert(id, std::mem::take(bytes)).is_none(),
            "Duplicate media owner"
        );
        Ok(())
    })
}

pub(super) fn restore(block: &mut Block, primary: bool, files: &mut Files) -> Result<()> {
    visit(block, primary, &mut |id, bytes| {
        *bytes = files.remove(&id).context("Missing attachment data")?;
        Ok(())
    })
}

pub(super) fn split(block: &Block) -> Result<(Cow<'_, Block>, Files)> {
    let mut data = Cow::Borrowed(block);
    let mut files = Files::new();
    if block.secondary.is_some() || block.widget.as_deref().is_some_and(has_media) {
        detach(data.to_mut(), false, &mut files)?;
    }
    Ok((data, files))
}

pub(super) fn retain(source: &media::Source, block: &Block) -> Result<()> {
    if block.attachment.is_some() {
        source.preserve(media::Location::Block(block.id))?;
    }
    for owner in split(block)?.1.into_keys() {
        source.preserve(media::Location::Widget(block.id, owner))?;
    }
    Ok(())
}

pub(super) fn save(
    db: &Connection,
    source: &media::Source,
    block: Id,
    before: Option<&Block>,
    files: Files,
) -> Result<()> {
    let previous = match before {
        Some(old) => split(old)?.1,
        None => Files::new(),
    };
    if files == previous {
        return Ok(());
    }
    for (owner, old) in &previous {
        if files.get(owner) != Some(old) {
            source.preserve(media::Location::Widget(block, owner.clone()))?;
        }
    }
    let key = block.to_string();
    for owner in previous.keys().filter(|id| !files.contains_key(*id)) {
        db.execute(
            "DELETE FROM widget_media WHERE block=?1 AND owner=?2",
            params![key, owner],
        )?;
    }
    let mut insert = db.prepare(
        "INSERT INTO widget_media VALUES (?1, ?2, ?3)
        ON CONFLICT(block,owner) DO UPDATE SET data=excluded.data",
    )?;
    for (owner, bytes) in files {
        if previous.get(&owner) != Some(&bytes) {
            insert.execute(params![key, owner, bytes.load()?.as_ref()])?;
        }
    }
    Ok(())
}

pub(super) fn read(db: &Connection, source: Option<&media::Source>) -> Result<BTreeMap<Id, Files>> {
    let mut all = BTreeMap::<Id, Files>::new();
    let mut statement = db.prepare(if source.is_some() {
        "SELECT block, owner, length(data) FROM widget_media"
    } else {
        "SELECT block, owner, data FROM widget_media"
    })?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let block = Id::parse_str(&row.get::<_, String>(0)?)?;
        let owner: String = row.get(1)?;
        let bytes = Media::column(
            row,
            2,
            source,
            media::Location::Widget(block, owner.clone()),
        )?;
        all.entry(block).or_default().insert(owner, bytes);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::Kind;

    fn document(name: &str, byte: u8) -> Option<Arc<Attachment>> {
        Some(Arc::new(Attachment {
            name: name.to_owned(),
            bytes: vec![byte; 10240].into(),
        }))
    }

    fn first_panel(block: &mut Block) -> &mut Page {
        &mut Arc::make_mut(block.widget.as_mut().unwrap()).panels_mut()[0]
    }

    #[test]
    fn gallery_media_follows_photos_through_edits_and_snapshot_restore() -> Result<()> {
        use crate::widgets::{FileSlot, attach, gallery};
        fn gallery(block: &mut Block) -> &mut gallery::State {
            let Widget::Gallery(g) = Arc::make_mut(block.widget.as_mut().unwrap()) else {
                unreachable!()
            };
            g
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("gallery.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = Workspace::default();
        let id = w.add_page("Photos", None);
        let mut album = Block::of(BlockKind::Widget(Kind::Gallery));
        for byte in [31, 32] {
            attach(
                &mut album,
                FileSlot::Gallery,
                document("scene.png", byte).unwrap(),
            )?;
        }
        gallery(&mut album).images[0].caption = "Sunrise".into();
        gallery(&mut album).layout = gallery::Layout::Masonry;
        let (metadata, files) = split(&album)?;
        assert_eq!(files.len(), 2);
        assert!(serde_json::to_string(&*metadata)?.len() < 2000);
        gallery(&mut album).images.swap(0, 1);
        assert_eq!(split(&album)?.1, files);
        let mut nested = Block::of(BlockKind::Widget(Kind::Gallery));
        attach(
            &mut nested,
            FileSlot::Gallery,
            document("lake.png", 33).unwrap(),
        )?;
        w.pages.get_mut(&id).unwrap().blocks = vec![album, Block::in_layout(vec![nested])];
        w.save_template(id, "Photo collection", true)?;
        store.save(&empty, &w, Some(id))?;
        let version = store.save_version(&w.pages[&id], "Before removing an image")?;
        assert_eq!(
            store.search("Sunrise")?[0].block,
            Some(w.pages[&id].blocks[0].id)
        );
        drop(store);
        let (mut store, mut edited, _) = Store::open(&path)?;
        assert_eq!(edited, w);
        let blocks = &mut edited.pages.get_mut(&id).unwrap().blocks;
        gallery(&mut blocks[0]).images.pop();
        store.save(&w, &edited, Some(id))?;
        let count: i64 =
            store
                .connection
                .query_row("SELECT count(*) FROM widget_media", [], |r| r.get(0))?;
        assert_eq!(count, 2);
        assert!(store.search("Sunrise")?.is_empty());
        assert_eq!(store.read_version(id, version)?, w.pages[&id]);
        drop(store);
        assert_eq!(Store::open(&path)?.1, edited);
        Ok(())
    }

    #[test]
    fn nested_media_and_comparison_images_round_trip_without_json_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("nested.sqlite3");
        let (mut store, empty, _) = Store::open(&db)?;
        let mut w = Workspace::default();
        let id = w.add_page("Gallery", None);
        let mut comparison = Block::of(BlockKind::Widget(Kind::Compare));
        comparison.attachment = document("First.png", 192);
        comparison.secondary = document("Replacement.png", 193);
        let root = comparison.id;
        let mut cols = Block::of(BlockKind::Widget(Kind::Columns));
        let nested_id = cols.id;
        let mut tabs = Block::of(BlockKind::Widget(Kind::Tabs));
        let panel = first_panel(&mut tabs);
        panel.cover = Some(vec![191; 10240].into());
        let mut nested = Block::of(BlockKind::Widget(Kind::Compare));
        nested.attachment = document("Morning.png", 221);
        nested.secondary = document("Evening.png", 222);
        let mut pdf = Block::of(BlockKind::Widget(Kind::Pdf));
        pdf.attachment = document("Quarterly.pdf", 223);
        panel.blocks = vec![nested, pdf];
        first_panel(&mut cols).blocks = vec![tabs];
        w.pages.get_mut(&id).unwrap().blocks = vec![comparison, cols];
        let template = w.save_template(id, "Comparison template", true)?;
        store.save(&empty, &w, Some(id))?;
        assert_eq!(store.search("Replacement")?[0].block, Some(root));
        assert_eq!(store.search("Evening")?[0].block, Some(nested_id));
        assert_eq!(store.search("Quarterly")?[0].block, Some(nested_id));
        let scalar = |q: &str| store.connection.query_row(q, [], |r| r.get::<_, i64>(0));
        assert!(scalar("SELECT MAX(length(rich_text)) FROM blocks")? < 10000);
        assert!(scalar("SELECT MAX(length(snapshot)) FROM templates")? < 10000);
        assert_eq!(scalar("SELECT count(*) FROM widget_media")?, 5);
        assert_eq!(scalar("SELECT count(*) FROM block_attachments")?, 1);
        assert_eq!(scalar("SELECT count(*) FROM template_media")?, 6);
        drop(store);
        let (mut store, mut reopened, _) = Store::open(&db)?;
        assert_eq!(w, reopened);
        let backup = dir.path().join("snapshot");
        store.backup_to(&backup)?;
        assert_eq!(Store::open(&backup)?.1, w);
        reopened.library.templates.remove(&template);
        let blocks = &mut reopened.pages.get_mut(&id).unwrap().blocks;
        blocks[0].secondary = document("Changed.png", 224);
        first_panel(first_panel(&mut blocks[1]).blocks.first_mut().unwrap())
            .blocks
            .pop();
        store.save(&w, &reopened, Some(id))?;
        assert!(store.search("Evening")?.len() == 1 && store.search("Quarterly")?.is_empty());
        assert_eq!(
            store
                .connection
                .query_row("SELECT count(*) FROM widget_media", [], |r| r
                    .get::<_, i64>(0))?,
            4
        );
        assert_eq!(
            store
                .connection
                .query_row("SELECT count(*) FROM template_media", [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
        assert_eq!(Store::open(&db)?.1, reopened);
        let previous = reopened.clone();
        reopened.pages.get_mut(&id).unwrap().blocks = vec![Block::of(BlockKind::Paragraph)];
        store.save(&previous, &reopened, Some(id))?;
        assert_eq!(
            store
                .connection
                .query_row("SELECT count(*) FROM widget_media", [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
        assert_eq!(Store::open(&db)?.1, reopened);
        Ok(())
    }
}
