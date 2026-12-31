//! Store reusable snapshots separately from live pages and the search index.
//! Original file bytes stay in BLOBs, even for templates with large covers.
use super::*;
use crate::model::{Library, Template};

fn split(template: &Template) -> Result<(Template, widget_media::Files)> {
    let mut snapshot = template.clone();
    let mut files = widget_media::Files::new();
    let bundle = Arc::make_mut(&mut snapshot.bundle);
    record_files::template(bundle, &mut files, false)?;
    for page in bundle.pages.values_mut() {
        if let Some(bytes) = page.cover.take() {
            files.insert(page.id.to_string(), bytes);
        }
        for block in &mut page.blocks {
            widget_media::detach(block, true, &mut files)?;
        }
    }
    Ok((snapshot, files))
}

pub(super) fn save(
    db: &Connection,
    source: &media::Source,
    old: &Library,
    new: &Library,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if old.favorites != new.favorites || old.trashed_databases != new.trashed_databases {
        db.execute(
            "UPDATE library SET favorites=?1, trashed_databases=?2 WHERE singleton=1",
            params![
                serde_json::to_string(&new.favorites)?,
                serde_json::to_string(&new.trashed_databases)?
            ],
        )?;
    }
    if old.name != new.name
        || old.workspace_id != new.workspace_id
        || old.merged_sources != new.merged_sources
    {
        db.execute(
            "INSERT OR REPLACE INTO workspace_metadata VALUES (1, ?1, ?2, ?3)",
            params![
                new.name,
                new.workspace_id.map(|id| id.to_string()),
                serde_json::to_string(&new.merged_sources)?
            ],
        )?;
    }
    if old.searches != new.searches {
        db.execute("DELETE FROM saved_searches", [])?;
        let mut insert =
            db.prepare("INSERT INTO saved_searches (id, name, query) VALUES (?1, ?2, ?3)")?;
        for (id, item) in &new.searches {
            insert.execute(params![id.to_string(), item.name, item.query])?;
        }
    }
    if old.ai_prompt != new.ai_prompt {
        db.execute("DELETE FROM ai_system_prompt", [])?;
        if let Some(page) = new.ai_prompt {
            db.execute(
                "INSERT INTO ai_system_prompt VALUES (1, ?1)",
                [page.to_string()],
            )?;
        }
    }
    if old.journal != new.journal || old.inbox != new.inbox {
        db.execute(
            "INSERT OR REPLACE INTO organizer VALUES (1, ?1, ?2)",
            params![
                serde_json::to_string(&new.journal)?,
                new.inbox.map(|id| id.to_string())
            ],
        )?;
    }
    if old.automations != new.automations {
        db.execute(
            "INSERT OR REPLACE INTO automations VALUES (1, ?1)",
            [serde_json::to_string(&new.automations)?],
        )?;
    }
    for id in old
        .templates
        .keys()
        .filter(|id| !new.templates.contains_key(id))
    {
        for owner in split(&old.templates[id])?.1.into_keys() {
            source.preserve(media::Location::Template(*id, owner))?;
        }
        db.execute("DELETE FROM templates WHERE id = ?1", [id.to_string()])?;
    }
    for (id, template) in &new.templates {
        if old.templates.get(id) == Some(template) {
            continue;
        }
        let key = id.to_string();
        let (snapshot, files) = split(template)?;
        if let Some(previous) = old.templates.get(id) {
            for (owner, bytes) in split(previous)?.1 {
                if files.get(&owner) != Some(&bytes) {
                    source.preserve(media::Location::Template(*id, owner))?;
                }
            }
        }
        db.execute(
            "INSERT OR REPLACE INTO templates VALUES (?1, ?2)",
            params![key, serde_json::to_string(&snapshot)?],
        )?;
        let mut insert = db.prepare("INSERT INTO template_media VALUES (?1, ?2, ?3)")?;
        for (owner, bytes) in files {
            insert.execute(params![key, owner, bytes.load()?.as_ref()])?;
        }
    }
    Ok(())
}

pub(super) fn read(db: &Connection, source: Option<&media::Source>) -> Result<Library> {
    let (favorites, trash): (String, String) = db.query_row(
        "SELECT favorites, trashed_databases FROM library WHERE singleton = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let prompt: Option<String> = db
        .query_row(
            "SELECT page FROM ai_system_prompt WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let mut library = Library {
        favorites: serde_json::from_str(&favorites)?,
        trashed_databases: serde_json::from_str(&trash)?,
        ai_prompt: prompt.as_deref().map(Id::parse_str).transpose()?,
        ..Library::default()
    };
    if let Some((name, id, sources)) = db
        .query_row(
            "SELECT name, workspace_id, merged_sources FROM workspace_metadata WHERE singleton = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    {
        library.name = name;
        library.workspace_id = id.as_deref().map(Id::parse_str).transpose()?;
        library.merged_sources = serde_json::from_str(&sources)?;
    }
    let mut searches = db.prepare("SELECT id, name, query FROM saved_searches")?;
    let mut rows = searches.query([])?;
    while let Some(row) = rows.next()? {
        let id = Id::parse_str(row.get_ref(0)?.as_str()?)?;
        library.searches.insert(
            id,
            crate::model::SavedSearch {
                name: row.get(1)?,
                query: row.get(2)?,
            },
        );
    }
    if let Some((journal, inbox)) = db
        .query_row(
            "SELECT journal, inbox FROM organizer WHERE singleton = 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?
    {
        library.journal = serde_json::from_str(&journal)?;
        library.inbox = inbox.as_deref().map(Id::parse_str).transpose()?;
    }
    if let Some(data) = db
        .query_row(
            "SELECT data FROM automations WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        library.automations = serde_json::from_str(&data)?;
    }
    let mut list = db.prepare("SELECT id, snapshot FROM templates")?;
    let mut files = db.prepare(if source.is_some() {
        "SELECT owner, length(data) FROM template_media WHERE template = ?1"
    } else {
        "SELECT owner, data FROM template_media WHERE template = ?1"
    })?;
    let mut rows = list.query([])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let mut template: Template = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let mut media = widget_media::Files::new();
        let mut data = files.query([&key])?;
        while let Some(file) = data.next()? {
            let owner: String = file.get(0)?;
            let bytes = Media::column(
                file,
                1,
                source,
                media::Location::Template(Id::parse_str(&key)?, owner.clone()),
            )?;
            media.insert(owner, bytes);
        }
        record_files::template(Arc::make_mut(&mut template.bundle), &mut media, true)?;
        for page in Arc::make_mut(&mut template.bundle).pages.values_mut() {
            page.cover = media.remove(&page.id.to_string());
            for block in &mut page.blocks {
                widget_media::restore(block, true, &mut media)?;
            }
        }
        ensure!(media.is_empty(), "Unknown attachment in template");
        library.templates.insert(Id::parse_str(&key)?, template);
    }
    Ok(library)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::new_id;

    #[test]
    fn new_workspace_has_empty_content_and_never_recreates_missing_tables() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("content");
        let (store, initial, _) = Store::open(&path)?;
        assert_eq!(initial.library, Library::default());
        assert!(store.page_edit_dates()?.is_empty());
        assert!(store.versions(new_id())?.is_empty());
        store.connection.execute("DROP TABLE saved_searches", [])?;
        drop(store);
        assert!(Store::open_existing(&path).is_err());
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert!(!db.table_exists(None, "saved_searches")?);
        Ok(())
    }

    #[test]
    fn workspace_label_defaults_and_validation_do_not_mutate_bad_input() -> Result<()> {
        let mut w = Workspace::default();
        assert_eq!(w.name(), "Personal");
        let payload = serde_json::to_value(&w.library)?;
        for field in ["name", "workspace_id", "merged_sources"] {
            assert!(payload.get(field).is_none());
        }
        assert_eq!(serde_json::from_value::<Library>(payload)?, w.library);
        let name = "界".repeat(80);
        w.rename(&format!("  {name}  "))?;
        for bad in ["", "   ", "a\nb", "\t", "abc\0", &"界".repeat(81)] {
            assert!(w.rename(bad).is_err());
            assert_eq!(w.name(), name);
        }
        Ok(())
    }

    #[test]
    fn workspace_identity_survives_renaming_backup_restore_and_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("original");
        let (mut db, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        w.rename("Family notes")?;
        w.library.workspace_id = Some(new_id());
        w.library.merged_sources.insert(new_id());
        db.save(&empty, &w, None)?;
        let mut next = w.clone();
        next.rename("Кухня")?;
        db.save(&w, &next, None)?;
        let backup = dir.path().join("backup");
        db.backup_to(&backup)?;
        drop(db);
        let restored = dir.path().join("restored");
        Store::restore_to(&backup, &restored)?;
        let copy = dir.path().join("copy");
        Store::save_copy(&next, None, &copy, None)?;
        for file in [path, backup, restored, copy] {
            assert_eq!(Store::open_existing(&file)?.1, next);
        }
        Ok(())
    }
}
