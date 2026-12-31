//! Read just enough of a changed revision to run the same alert logic as the
//! editor. The notification worker never needs media, templates or views.
use super::*;
use crate::{database::Value, model::RichText, widgets::Kind};

pub(super) fn read<T>(db: &Connection, project: impl FnOnce(&Workspace) -> T) -> Result<T> {
    let mut w = Workspace {
        pages: page_headers(db, Scope::Reminders)?,
        collections: read_collections(db, Scope::Reminders)?,
        ..Default::default()
    };
    {
        let trash: String = db.query_row(
            "SELECT trashed_databases FROM library WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        w.library.trashed_databases = serde_json::from_str(&trash)?;
        // Even records without dates may own children with reminders.
        let mut records = db.prepare(
            "SELECT collection, page FROM records WHERE collection IN (SELECT value FROM json_each(?1))",
        )?;
        let mut rows = records.query([trash])?;
        while let Some(row) = rows.next()? {
            let page = Id::parse_str(row.get_ref(1)?.as_str()?)?;
            collection_for(&mut w.collections, row)?
                .records
                .entry(page)
                .or_default();
        }
    }

    // Values are externally tagged JSON. Restrict the scan before expanding
    // cells, so text, file and relation values never enter the projection.
    let mut dates = db.prepare(
        r#"SELECT collection, page, cell.key, cell.value
           FROM records JOIN json_each(property_values) AS cell
           WHERE instr(property_values, '"Schedule"') AND json_type(cell.value, '$.Schedule')='object'"#,
    )?;
    let mut rows = dates.query([])?;
    while let Some(row) = rows.next()? {
        let page = Id::parse_str(row.get_ref(1)?.as_str()?)?;
        let field = Id::parse_str(row.get_ref(2)?.as_str()?)?;
        let value: Value = serde_json::from_str(row.get_ref(3)?.as_str()?)?;
        let Some(schedule) = value.schedule() else {
            continue;
        };
        ensure!(schedule.valid(), "Invalid record reminder");
        if schedule.remind_minutes.is_some() {
            ensure!(w.pages.contains_key(&page), "Missing reminder record");
            collection_for(&mut w.collections, row)?
                .records
                .entry(page)
                .or_default()
                .insert(field, value);
        }
    }

    // Top-level blocks store their kind separately. Only open tasks and
    // layouts can contribute reminders.
    let mut blocks = db.prepare(
        r#"SELECT id, page, kind, rich_text FROM blocks
           WHERE kind IN (?1, ?2, ?3) AND instr(rich_text, '"reminder"')
           ORDER BY page, position"#,
    )?;
    let mut rows = blocks.query(params![
        serde_json::to_string(&BlockKind::Checklist { checked: false })?,
        serde_json::to_string(&BlockKind::Widget(Kind::Columns))?,
        serde_json::to_string(&BlockKind::Widget(Kind::Tabs))?,
    ])?;
    while let Some(row) = rows.next()? {
        let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
        let page = Id::parse_str(row.get_ref(1)?.as_str()?)?;
        let target = &mut w
            .pages
            .get_mut(&page)
            .context("Missing reminder page")?
            .blocks;
        let kind = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
        let body: BlockContent<RichText> = serde_json::from_str(row.get_ref(3)?.as_str()?)?;
        if let Some(layout) = body.widget {
            // A nested task is identified by the outer page and block ID,
            // including inside a folded or inactive panel.
            for panel in layout.panels() {
                panel.visit_blocks(&mut |block| {
                    if matches!(block.kind, BlockKind::Checklist { checked: false })
                        && block.reminder.is_some_and(|s| s.remind_minutes.is_some())
                    {
                        target.push(block.clone());
                    }
                });
            }
        } else if let Some(schedule) = body.reminder
            && schedule.remind_minutes.is_some()
        {
            let mut task = Block::of(kind);
            task.id = id;
            task.text = body.text;
            task.reminder = Some(schedule);
            target.push(task);
        }
    }
    read_page_parents(db, &mut w)?;
    ensure!(
        w.pages
            .values()
            .flat_map(|p| p.blocks.iter())
            .filter_map(|b| b.reminder)
            .all(|s| s.valid() && s.remind_minutes.is_some()),
        "Invalid task reminder"
    );
    Ok(project(&w))
}
