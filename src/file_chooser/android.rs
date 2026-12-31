//! Android content URIs are streams, not POSIX paths. Keep each transfer in a
//! private cache directory for exactly as long as its consumer needs the files.
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use serde_json::{Value, json};

pub(crate) const IMAGES: &[&str] = &["image/png", "image/jpeg", "image/webp"];

pub(crate) struct Selection {
    _staging: tempfile::TempDir,
    pub paths: Vec<PathBuf>,
}

fn documents(request: Value) -> Result<String> {
    crate::android::call("documents", &request.to_string())
}

pub(crate) fn cache() -> Result<PathBuf> {
    Ok(PathBuf::from(documents(json!({"action": "cache"}))?))
}

pub(crate) fn staging() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("parchment-")
        .tempdir_in(cache()?)?)
}

pub(crate) fn open(
    types: &[&str],
    multiple: bool,
    max_file: u64,
    max_batch: u64,
) -> Result<Option<Selection>> {
    let staging = staging()?;
    let response = documents(json!({
        "action": "open", "directory": staging.path(), "types": types,
        "count": if multiple { 32 } else { 1 },
        "max_file": max_file, "max_batch": max_batch,
    }))?;
    if response.is_empty() {
        return Ok(None);
    }
    let names: Vec<String> = serde_json::from_str(&response)?;
    ensure!(
        !names.is_empty() && names.len() <= if multiple { 32 } else { 1 },
        "Invalid selection"
    );
    let mut paths = Vec::with_capacity(names.len());
    for (index, name) in names.into_iter().enumerate() {
        ensure!(
            Path::new(&name).file_name() == Some(name.as_ref()),
            "Invalid document name"
        );
        paths.push(staging.path().join(index.to_string()).join(name));
    }
    Ok(Some(Selection {
        _staging: staging,
        paths,
    }))
}

pub(crate) fn export(path: &Path, name: &str, mime: &str) -> Result<Option<PathBuf>> {
    let saved = documents(json!({
        "action": "save", "path": path, "name": name, "mime": mime,
    }))?;
    Ok((!saved.is_empty()).then(|| PathBuf::from(saved)))
}

pub(crate) fn save(name: &str, mime: &str, bytes: &[u8]) -> Result<Option<PathBuf>> {
    let staging = staging()?;
    let path = staging.path().join("document");
    fs::write(&path, bytes)?;
    export(&path, name, mime)
}

pub(crate) fn view(name: &str, bytes: &[u8]) -> Result<tempfile::TempDir> {
    let staging = staging()?;
    fs::write(staging.path().join("document"), bytes)?;
    documents(json!({
        "action": "view", "directory": staging.path(), "name": name,
    }))?;
    Ok(staging)
}
