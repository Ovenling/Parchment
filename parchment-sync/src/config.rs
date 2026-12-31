//! The editor and Quick capture share one writable TOML file. Always reload
//! under a stable sidecar lock so the two writers cannot lose each other's edits.
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use toml_edit::{DocumentMut, Item};

const LIMIT: u64 = 1024 * 1024;

pub(crate) fn document(path: &Path) -> Result<DocumentMut> {
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DocumentMut::new()),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.len() <= LIMIT,
        "Expected a regular Parchment configuration file up to 1 MiB"
    );
    let mut text = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= LIMIT,
        "Parchment configuration exceeds 1 MiB"
    );
    text.parse()
        .map_err(|_| anyhow::anyhow!("Invalid TOML in {}", path.display()))
}

pub(crate) fn edit(path: &Path, update: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<()> {
    let dir = path.parent().context("Missing configuration directory")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".settings.lock"))?;
    lock.try_lock()
        .context("Another window is saving settings. Try again.")?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(
            meta.is_file() && !meta.permissions().readonly(),
            "User configuration is read-only"
        );
    }
    let mut doc = document(path)?;
    update(&mut doc)?;
    let contents = doc.to_string();
    ensure!(
        contents.len() as u64 <= LIMIT,
        "Parchment configuration exceeds 1 MiB"
    );
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn preferences<T: Default + DeserializeOwned>(doc: &DocumentMut) -> Result<T> {
    let Some(item) = doc.get("preferences") else {
        return Ok(T::default());
    };
    let table = item
        .clone()
        .into_table()
        .map_err(|_| anyhow::anyhow!("Expected a preferences table"))?;
    toml_edit::de::from_document(DocumentMut::from(table)).context("Invalid Parchment preferences")
}

pub fn read_preferences<T: Default + DeserializeOwned>(path: &Path) -> Result<T> {
    preferences(&document(path)?)
}

pub fn write_preferences<T: Default + DeserializeOwned + Serialize>(
    path: &Path,
    value: &T,
) -> Result<()> {
    edit(path, |doc| {
        // Do not replace invalid preferences with defaults after a failed load.
        preferences::<T>(doc)?;
        let mut table = toml_edit::ser::to_document(value)?.into_table();
        for (_, item) in table.iter_mut() {
            if item.is_inline_table() {
                *item = Item::Table(std::mem::take(item).into_table().expect("inline table"));
            }
        }
        doc["preferences"] = Item::Table(table);
        Ok(())
    })
}
