//! Stamps and parent links change independently. Keep the small collection
//! preferences in one row and update just the affected records.
use super::*;
use crate::database::{RecordPreferences, Stamp, Tracking};
use chrono::{DateTime, NaiveDateTime};

// Only this local table uses compact stamps. Keep the portable JSON
// representation for backups of individual records and sync. Store little
// endian fields: u64 number, then (i64 seconds, u32 nanos) for each date.
// Keeping the fractional part separate preserves leap seconds and the
// full date range, including dates outside the i64-nanosecond epoch.
fn stamp_bytes(stamp: &Stamp) -> [u8; 32] {
    fn write_date(dst: &mut [u8], date: NaiveDateTime) {
        let date = date.and_utc();
        dst[..8].copy_from_slice(&date.timestamp().to_le_bytes());
        dst[8..].copy_from_slice(&date.timestamp_subsec_nanos().to_le_bytes());
    }
    let mut bytes = [0; 32];
    bytes[..8].copy_from_slice(&stamp.number.to_le_bytes());
    write_date(&mut bytes[8..20], stamp.created);
    write_date(&mut bytes[20..], stamp.edited);
    bytes
}

fn read_stamp(bytes: &[u8]) -> Result<Stamp> {
    fn date(raw: &[u8]) -> Result<NaiveDateTime> {
        DateTime::from_timestamp(
            i64::from_le_bytes(raw[..8].try_into()?),
            u32::from_le_bytes(raw[8..].try_into()?),
        )
        .map(|dt| dt.naive_utc())
        .context("Invalid record date")
    }
    ensure!(bytes.len() == 32, "Invalid record stamp");
    Ok(Stamp {
        number: u64::from_le_bytes(bytes[..8].try_into()?),
        created: date(&bytes[8..20])?,
        edited: date(&bytes[20..])?,
    })
}

#[derive(Serialize, Deserialize)]
struct Header {
    next: u64,
    layout: RecordPreferences,
}

pub(super) fn save(db: &Connection, previous: &Workspace, current: &Workspace) -> Result<()> {
    if current.collections.is_empty() {
        return Ok(());
    }
    for (id, collection) in &current.collections {
        let current = &collection.tracking;
        let old = previous.collections.get(id).map(|c| &c.tracking);
        if old == Some(current) {
            continue;
        }
        let key = id.to_string();
        if old.is_none_or(|old| old.next != current.next || old.layout != current.layout) {
            let header = Header {
                next: current.next,
                layout: current.layout.clone(),
            };
            db.prepare_cached("INSERT OR REPLACE INTO record_tracking VALUES (?1,?2)")?
                .execute(params![key, serde_json::to_string(&header)?])?;
        }
        update(
            db,
            &key,
            false,
            old.map(|t| &t.stamps),
            &current.stamps,
            stamp_bytes,
        )?;
        update(
            db,
            &key,
            true,
            old.map(|t| &t.parents),
            &current.parents,
            |id| *id.as_bytes(),
        )?;
    }
    Ok(())
}

fn update<T: PartialEq, const N: usize>(
    db: &Connection,
    collection: &str,
    parent: bool,
    old: Option<&BTreeMap<Id, T>>,
    next: &BTreeMap<Id, T>,
    encode: impl Fn(&T) -> [u8; N],
) -> Result<()> {
    let mut before = old.into_iter().flatten().peekable();
    let mut after = next.iter().peekable();
    let mut upsert =
        db.prepare_cached("INSERT OR REPLACE INTO record_tracking_items VALUES (?1, ?2, ?3, ?4)")?;
    let mut delete = db.prepare_cached(
        "DELETE FROM record_tracking_items WHERE collection=?1 AND parent=?2 AND page=?3",
    )?;
    while before.peek().is_some() || after.peek().is_some() {
        if let Some(&(id, _)) = before.peek()
            && after.peek().is_none_or(|(key, _)| id < *key)
        {
            delete.execute(params![collection, parent, id.as_bytes()])?;
            before.next();
            continue;
        }
        let (id, value) = after.next().unwrap();
        if before
            .next_if(|(key, _)| id == *key)
            .is_none_or(|(_, old)| old != value)
        {
            upsert.execute(params![
                collection,
                parent,
                id.as_bytes(),
                &encode(value)[..]
            ])?;
        }
    }
    Ok(())
}

pub(super) fn read(db: &Connection, collections: &mut BTreeMap<Id, Collection>) -> Result<()> {
    let mut headers = db.prepare("SELECT collection, data FROM record_tracking")?;
    let mut rows = headers.query([])?;
    while let Some(row) = rows.next()? {
        let data = row.get_ref(1)?.as_str()?;
        let header: Header = serde_json::from_str(data)?;
        collection_for(collections, row)?.tracking = Tracking {
            next: header.next,
            layout: header.layout,
            ..Default::default()
        };
    }
    let mut items =
        db.prepare("SELECT parent, page, data FROM record_tracking_items WHERE collection=?1")?;
    for (key, collection) in collections {
        let tracking = &mut collection.tracking;
        let mut rows = items.query([key.to_string()])?;
        while let Some(row) = rows.next()? {
            let id = Id::from_slice(row.get_ref(1)?.as_blob()?)?;
            let data = row.get_ref(2)?.as_blob()?;
            if row.get::<_, bool>(0)? {
                tracking.parents.insert(id, Id::from_slice(data)?);
            } else {
                tracking.stamps.insert(id, read_stamp(data)?);
            }
        }
    }
    Ok(())
}

#[test]
fn writes_only_changed_stamps_and_links() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tracking");
    let (mut store, empty, _) = Store::open(&path)?;
    let mut w = empty.clone();
    let mut db = Collection::new("Metadata");
    let id = db.id;
    let a = db.add_record(&mut w.pages, "A");
    let b = db.add_record(&mut w.pages, "B");
    assert!(db.set_parent_record(b, Some(a)));
    w.collections.insert(id, db);
    store.save(&empty, &w, None)?;
    drop(store);
    let (mut store, loaded, _) = Store::open_existing(&path)?;
    assert_eq!(loaded, w);
    let mut next = loaded.clone();
    next.collections
        .get_mut(&id)
        .unwrap()
        .tracking
        .stamps
        .get_mut(&a)
        .unwrap()
        .edited += chrono::Duration::seconds(5);
    store.save(&loaded, &next, None)?;
    assert_eq!(Store::open_existing(&path)?.1, next);
    store.connection.execute_batch(&format!(
        "CREATE TEMP TRIGGER no_other_stamp BEFORE INSERT ON record_tracking_items
             WHEN NEW.page=X'{}' BEGIN SELECT RAISE(ABORT, 'untouched row rewritten'); END;
         CREATE TEMP TRIGGER no_header BEFORE INSERT ON record_tracking
             BEGIN SELECT RAISE(ABORT, 'unchanged header rewritten'); END;",
        b.simple()
    ))?;
    let mut last = loaded.clone();
    assert!(
        last.collections
            .get_mut(&id)
            .unwrap()
            .set_parent_record(b, None)
    );
    store.save(&next, &last, None)?;
    assert_eq!(Store::open_existing(&path)?.1, last);
    let backup = dir.path().join("backup");
    store.backup_to(&backup)?;
    let (mut copy, data, _) = Store::open_existing(&backup)?;
    assert_eq!(data, last);
    let keys = (security::Key::new([42; 32]), [15; 16]);
    copy.protect(Some(keys.clone()))?;
    drop(copy);
    assert_eq!(Store::open_with_key(&backup, Some(keys))?.1, last);
    Ok(())
}

#[test]
fn compact_stamp_preserves_fraction_dates_and_full_unsigned_sequence() -> Result<()> {
    let stamp = Stamp {
        number: u64::MAX,
        created: "1899-11-25T10:01:24.999999999".parse()?,
        edited: "2516-12-31T23:59:60.125".parse()?,
    };
    assert_eq!(read_stamp(&stamp_bytes(&stamp))?, stamp);
    assert!(read_stamp(&[0; 31]).is_err());
    assert!(read_stamp(&[255; 32]).is_err());
    Ok(())
}
