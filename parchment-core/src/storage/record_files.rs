//! File properties share the attachment model. Keep the original bytes in
//! BLOBs, including in template snapshots, and only names in record JSON.
use super::*;
use crate::{database::Value, model::Bundle};
use widget_media::Files;
type Cells = BTreeMap<Id, Value>;

fn transfer(row: Id, cells: &mut Cells, data: &mut Files, loading: bool) -> Result<()> {
    for (column, value) in cells {
        if let Value::Files(list) = value {
            for (index, file) in list.iter_mut().enumerate() {
                let key = format!("record/{row}/{column}/{index}");
                let bytes = &mut Arc::make_mut(file).bytes;
                if loading {
                    *bytes = data.remove(&key).context("Missing property file")?;
                } else {
                    data.insert(key, std::mem::take(bytes));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn template(bundle: &mut Bundle, files: &mut Files, loading: bool) -> Result<()> {
    if let Some((_, cells)) = &mut bundle.record {
        transfer(Id::nil(), cells, files, loading)?;
    }
    for db in bundle.collections.values_mut() {
        for (&row, cells) in &mut db.records {
            transfer(row, cells, files, loading)?;
        }
    }
    Ok(())
}

fn has_files(values: &Cells) -> bool {
    values
        .values()
        .any(|v| matches!(v,Value::Files(files) if !files.is_empty()))
}

pub(super) fn save(
    db: &Connection,
    source: &media::Source,
    row: Id,
    key: &str,
    old: Option<&Cells>,
    values: &Cells,
) -> Result<()> {
    let mut metadata = std::borrow::Cow::Borrowed(values);
    let mut files = Files::new();
    if has_files(values) {
        transfer(row, metadata.to_mut(), &mut files, false)?;
    }
    let id = row.to_string();
    db.prepare_cached(
        "INSERT INTO records VALUES (?1, ?2, ?3)
         ON CONFLICT(page) DO UPDATE SET collection=excluded.collection,
             property_values=excluded.property_values",
    )?
    .execute(params![id, key, serde_json::to_string(metadata.as_ref())?])?;
    let mut previous = Files::new();
    if let Some(cells) = old.filter(|cells| has_files(cells)) {
        transfer(row, &mut cells.clone(), &mut previous, false)?;
    }
    if previous == files {
        return Ok(());
    }
    for (owner, old) in &previous {
        if files.get(owner) != Some(old) {
            source.preserve(media::Location::Record(row, owner.clone()))?;
        }
    }
    for owner in previous.keys().filter(|k| !files.contains_key(*k)) {
        db.execute(
            "DELETE FROM property_files WHERE page=?1 AND owner=?2",
            params![id, owner],
        )?;
    }
    for (owner, bytes) in files {
        if previous.get(&owner) != Some(&bytes) {
            db.execute(
                "INSERT OR REPLACE INTO property_files VALUES (?1,?2,?3)",
                params![id, owner, bytes.load()?.as_ref()],
            )?;
        }
    }
    Ok(())
}

pub(super) fn retain(source: &media::Source, row: Id, cells: &Cells) -> Result<()> {
    if has_files(cells) {
        let mut files = Files::new();
        transfer(row, &mut cells.clone(), &mut files, false)?;
        for owner in files.into_keys() {
            source.preserve(media::Location::Record(row, owner))?;
        }
    }
    Ok(())
}

pub(super) fn read(db: &Connection, source: Option<&media::Source>) -> Result<BTreeMap<Id, Files>> {
    let mut all = BTreeMap::<Id, Files>::new();
    let mut stmt = db.prepare(if source.is_some() {
        "SELECT page, owner, length(data) FROM property_files"
    } else {
        "SELECT page, owner, data FROM property_files"
    })?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let page = Id::parse_str(r.get_ref(0)?.as_str()?)?;
        let owner: String = r.get(1)?;
        let bytes = Media::column(r, 2, source, media::Location::Record(page, owner.clone()))?;
        all.entry(page).or_default().insert(owner, bytes);
    }
    Ok(all)
}

pub(super) fn load(all: &mut BTreeMap<Id, Files>, row: Id, json: &str) -> Result<Cells> {
    let mut values: Cells = serde_json::from_str(json)?;
    if has_files(&values) {
        let mut files = all.remove(&row).context("Missing property files")?;
        transfer(row, &mut values, &mut files, true)?;
        ensure!(files.is_empty(), "Unreferenced property files");
    }
    Ok(values)
}

#[test]
fn files_ids_and_templates_round_trip_as_blobs() -> Result<()> {
    use crate::database::PropertyKind;
    let mut w = Workspace::default();
    let mut db = Collection::new("Docs");
    let id = db.id;
    let row = db.add_record(&mut w.pages, "Paper");
    let files = db.add_property("Files", PropertyKind::Files);
    let number = db.add_property("ID", PropertyKind::AutoId);
    let file = Arc::new(Attachment {
        name: "note.bin".into(),
        bytes: vec![94, 231, 199].into(),
    });
    db.records
        .get_mut(&row)
        .unwrap()
        .insert(files, Value::Files(vec![file.clone()]));
    w.collections.insert(id, db);
    let template = w.save_template(row, "Example", false)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let (mut store, empty, _) = Store::open(&path)?;
    store.save(&empty, &w, None)?;
    let text: String =
        store
            .connection
            .query_row("SELECT property_values FROM records", [], |r| r.get(0))?;
    assert!(!text.contains("94,231"));
    let (_, mut loaded, _) = Store::open(&path)?;
    assert_eq!(w, loaded);
    let copy = loaded.use_template(template, None)?;
    assert_eq!(
        loaded.collections[&id].records[&copy][&files],
        Value::Files(vec![file])
    );
    assert_eq!(
        loaded.collections[&id].records[&copy][&number],
        Value::Number(2.0)
    );
    loaded.delete_property(id, files)?;
    store.save(&w, &loaded, None)?;
    assert_eq!(Store::open(&path)?.1, loaded);
    assert_eq!(
        store
            .connection
            .query_row("SELECT count(*) FROM property_files", [], |r| r
                .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
