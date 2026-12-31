use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

/// Only normal launches remember the active workspace. Explicit file paths
/// and the example workspace have no locator.
pub(super) fn remember(locator: Option<&Path>, path: &Path) -> Result<()> {
    let Some(locator) = locator else {
        return Ok(());
    };
    let parent = locator.parent().context("Missing local state directory")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(
        path.to_str()
            .context("Workspace path cannot be displayed")?
            .as_bytes(),
    )?;
    file.as_file().sync_all()?;
    file.persist(locator)?;
    Ok(())
}

pub(super) fn resolve(
    data: &Path,
    state: &Path,
    example: bool,
) -> Result<(PathBuf, Option<PathBuf>)> {
    if example {
        return Ok((data.join("example.sqlite3"), None));
    }
    let locator = state.join("active-workspace");
    let path = match fs::read_to_string(&locator) {
        Ok(saved) => PathBuf::from(saved),
        Err(error) if error.kind() == ErrorKind::NotFound => data.join("workspace.sqlite3"),
        Err(error) => return Err(error.into()),
    };
    Ok((path, Some(locator)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_creates_nothing_and_resolves_the_example_independently() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = root.path().join("data");
        let state = root.path().join("state");
        let locator = state.join("active-workspace");
        let default = (data.join("workspace.sqlite3"), Some(locator.clone()));
        let example = (data.join("example.sqlite3"), None);

        assert_eq!(resolve(&data, &state, false)?, default);
        assert_eq!(resolve(&data, &state, true)?, example);
        assert_eq!(fs::read_dir(root.path())?.count(), 0);

        let other = root.path().join("parchment");
        fs::create_dir(&other)?;
        fs::write(other.join("workspace.sqlite3"), [])?;
        fs::write(other.join("example.sqlite3"), [])?;
        fs::write(other.join("active-workspace"), "unrelated.sqlite3")?;
        assert_eq!(resolve(&data, &state, false)?, default);
        assert_eq!(resolve(&data, &state, true)?, example);

        fs::create_dir(&data)?;
        fs::write(data.join("active-workspace"), "unrelated.sqlite3")?;
        assert_eq!(resolve(&data, &state, false)?, default);
        let custom = root.path().join("My notes.sqlite3");
        remember(Some(&locator), &custom)?;
        assert_eq!(resolve(&data, &state, false)?, (custom, Some(locator)));
        assert_eq!(resolve(&data, &state, true)?, example);
        Ok(())
    }
}
