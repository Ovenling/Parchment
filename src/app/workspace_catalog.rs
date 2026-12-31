//! Per-installation labels for the switcher and the pre-unlock screen. The
//! workspace itself owns its name. Only a successful open can refresh a label.
use super::desktop::workspace_key;
use crate::security::{WorkspaceId, encrypted_id};
use crate::storage::file_identity;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) encrypted: bool,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Saved {
    path: PathBuf,
    file: (u64, u64),
    salt: Option<WorkspaceId>,
    // Hiding a name removes the old plaintext label as well.
    name: Option<String>,
}

#[cfg(not(test))]
fn directory() -> Option<PathBuf> {
    parchment_sync::paths::state_dir().map(|state| state.join("workspaces"))
}

#[cfg(test)]
fn directory() -> Option<PathBuf> {
    // Opening a notebook in an app test must never touch the user's catalog.
    thread_local! {
        static CONFIG: tempfile::TempDir = tempfile::tempdir().unwrap();
    }
    Some(CONFIG.with(|dir| dir.path().join("workspaces")))
}

fn record(path: &Path) -> Option<PathBuf> {
    Some(directory()?.join(format!("{}.json", workspace_key(path))))
}

fn read(file: &Path) -> Option<Saved> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

/// One atomically replaced record per path lets two open workspaces update
/// their labels independently. Never read note contents to render a lock.
pub(super) fn remember(path: &Path, name: &str, hidden: bool) -> Result<()> {
    let path = path.canonicalize()?;
    let file = record(&path).context("No local state directory for workspace names.")?;
    let identity = file_identity(&path)?;
    let salt = encrypted_id(&path)?;
    let saved = Saved {
        path,
        file: identity,
        salt,
        name: (!(hidden && salt.is_some())).then(|| name.to_owned()),
    };
    if read(&file).as_ref() == Some(&saved) {
        return Ok(());
    }
    let dir = file.parent().context("No workspace catalog directory.")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut temp, &saved)?;
    temp.as_file().sync_all()?;
    temp.persist(file)?;
    Ok(())
}

pub(super) fn hidden(path: &Path) -> bool {
    // Retain the privacy preference when a password change replaces the file.
    record(path)
        .and_then(|file| read(&file))
        .is_some_and(|saved| saved.name.is_none())
        && matches!(encrypted_id(path), Ok(Some(_)))
}

fn fallback(path: &Path) -> &'static str {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("workspace.sqlite3") => "Personal",
        Some("example.sqlite3") => "Example",
        _ => "Workspace",
    }
}

fn inspect(path: &Path) -> Option<Entry> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let salt = encrypted_id(path).ok()?;
    let saved = record(path).and_then(|file| read(&file));
    let name = match saved {
        Some(saved) if saved.file == file_identity(path).ok()? && saved.salt == salt => {
            saved.name.unwrap_or_else(|| "Locked workspace".into())
        }
        Some(_) if salt.is_some() => "Locked workspace".into(),
        _ => fallback(path).into(),
    };
    Some(Entry {
        path: path.to_owned(),
        name,
        encrypted: salt.is_some(),
    })
}

pub(super) fn label(path: &Path) -> String {
    inspect(path).map_or_else(|| fallback(path).into(), |entry| entry.name)
}

pub(super) fn new_path(active: &Path) -> PathBuf {
    active.with_file_name(format!("{}.sqlite3", crate::model::new_id()))
}

pub(super) fn entries(active: &Path) -> Vec<Entry> {
    #[cfg(not(test))]
    let data = parchment_sync::paths::data_dir();
    #[cfg(test)]
    let data: Option<PathBuf> = None;
    list(active, data.as_deref())
}

fn list(active: &Path, data: Option<&Path>) -> Vec<Entry> {
    let mut paths = BTreeSet::new();
    if let Some(dir) = directory()
        && let Ok(files) = fs::read_dir(dir)
    {
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(saved) = read(&path)
                && saved.path.is_file()
            {
                paths.insert(saved.path);
            }
        }
    }
    // A custom --workspace location may contain unrelated SQLite databases.
    if let Some(data) = data
        && let Ok(files) = fs::read_dir(data)
    {
        for file in files.flatten() {
            let path = file.path();
            if file.file_type().is_ok_and(|t| t.is_file())
                && path.extension().is_some_and(|ext| ext == "sqlite3")
                && !file
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"parchment-backup-")
                && let Ok(canonical) = path.canonicalize()
            {
                paths.insert(canonical);
            }
        }
    }
    paths.remove(&active.canonicalize().unwrap_or_else(|_| active.to_owned()));
    let mut names = BTreeSet::from([label(active).to_lowercase()]);
    let mut entries: Vec<_> = paths.iter().filter_map(|p| inspect(p)).collect();
    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    for entry in &mut entries {
        let base = entry.name.clone();
        let mut number = 2;
        while !names.insert(entry.name.to_lowercase()) {
            entry.name = format!("{base} ({number})");
            number += 1;
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_a_name_erases_the_cache_and_rekeying_never_shows_a_stale_name() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("private.sqlite3");
        // Only the first 16 bytes and the file size are used by the lock probe.
        fs::write(&file, [1_u8; 4096])?;
        remember(&file, "Travel journal", false)?;
        assert_eq!(label(&file), "Travel journal");
        fs::write(&file, [2_u8; 4096])?;
        assert_eq!(label(&file), "Locked workspace");
        remember(&file, "Travel journal", true)?;
        assert!(hidden(&file));
        assert!(!fs::read_to_string(record(&file).unwrap())?.contains("Travel journal"));
        fs::write(&file, [3_u8; 4096])?;
        assert!(hidden(&file));
        assert_eq!(label(&file), "Locked workspace");
        remember(&file, "New name", false)?;
        assert!(!hidden(&file));
        assert_eq!(label(&file), "New name");
        Ok(())
    }

    #[test]
    fn switcher_lists_managed_and_known_workspaces_without_exposing_filenames() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let managed = home.join("ing.ovenl.parchment");
        fs::create_dir(&managed)?;
        let active = home.join("external.sqlite3");
        let other = new_path(&active);
        let shared = managed.join("shared-notebook-2.sqlite3");
        let example = managed.join("example.sqlite3");
        for file in [&active, &other, &shared, &example] {
            fs::write(file, b"SQLite format 3\0")?;
        }
        fs::write(home.join("unrelated.sqlite3"), b"SQLite format 3\0")?;
        fs::create_dir(home.join("leafnote"))?;
        fs::write(home.join("leafnote/other.sqlite3"), b"SQLite format 3\0")?;
        remember(&active, "Journal", false)?;
        remember(&other, "Journal", false)?;
        let known = list(&active, Some(&managed));
        assert_eq!(known.len(), 3);
        assert_eq!(known[0].name, "Example");
        assert_eq!(known[1].name, "Journal (2)");
        assert_eq!(known[2].name, "Workspace");
        assert!(
            !known
                .iter()
                .any(|entry| entry.encrypted || entry.path == active)
        );
        fs::remove_file(&other)?;
        assert!(entries(&active).is_empty());
        assert_eq!(label(&managed.join("workspace.sqlite3")), "Personal");
        Ok(())
    }
}
