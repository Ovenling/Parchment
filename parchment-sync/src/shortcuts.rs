//! Global Quick capture is device-local and independent of notebook preferences.
//! Never read or rewrite a workspace to change a desktop shortcut.
use crate::config;
use ovenling_hotkeys::{
    KeyChord,
    settings::{self, Action, Overrides},
};
use std::path::{Path, PathBuf};
use toml_edit::{Array, DocumentMut, Item, Table, value};

pub const QUICK: Action = Action {
    name: "quick_capture",
    label: "Quick capture",
    default: &[],
};

pub fn supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(ovenling_hotkeys::supported)
}

pub(crate) fn directories() -> Result<Vec<PathBuf>, String> {
    let user = crate::paths::config_dir().ok_or("No configuration directory")?;
    #[cfg(windows)]
    let mut dirs = Vec::new();
    #[cfg(unix)]
    let mut dirs = {
        let search = std::env::var_os("XDG_CONFIG_DIRS")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        let mut dirs: Vec<_> = std::env::split_paths(&search)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(crate::paths::APP_ID))
            .filter(|p| *p != user)
            .collect();
        dirs.reverse();
        dirs
    };
    dirs.push(user);
    Ok(dirs)
}

fn document(path: &Path) -> Result<DocumentMut, String> {
    config::document(path).map_err(|e| e.to_string())
}

fn keys(doc: &DocumentMut) -> Result<Option<Vec<KeyChord>>, String> {
    let Some(value) = doc.get("global_shortcuts") else {
        return Ok(None);
    };
    let table = value
        .as_table_like()
        .ok_or("Expected a global_shortcuts table")?;
    if table.iter().any(|(k, _)| k != QUICK.name) {
        return Err("Unknown global shortcut".into());
    }
    let Some(list) = table.get(QUICK.name) else {
        return Ok(None);
    };
    let keys = list
        .as_array()
        .ok_or("quick_capture must be a list")?
        .iter()
        .map(|v| {
            v.as_str()
                .ok_or_else(|| "Expected a shortcut string".to_owned())?
                .parse()
        })
        .collect::<Result<Vec<KeyChord>, _>>()?;
    settings::check(&[QUICK], &[(QUICK.name.to_owned(), keys.clone())].into())?;
    Ok(Some(keys))
}

pub(crate) fn resolve(dirs: &[PathBuf], enabled: bool) -> Result<Vec<KeyChord>, String> {
    Ok(read_current(dirs, enabled)?.keys)
}

pub struct Current {
    pub keys: Vec<KeyChord>,
    pub inherited: Vec<KeyChord>,
    /// Includes an explicit empty list masking an inherited shortcut.
    pub customized: bool,
}

fn read_current(dirs: &[PathBuf], enabled: bool) -> Result<Current, String> {
    let mut inherited = Vec::new();
    let mut user = None;
    if enabled {
        for (index, dir) in dirs.iter().enumerate() {
            for file in ["config.nix.toml", "config.toml"] {
                if let Some(value) = keys(&document(&dir.join(file))?)? {
                    if index + 1 == dirs.len() && file == "config.toml" {
                        user = Some(value);
                    } else {
                        inherited = value;
                    }
                }
            }
        }
    }
    Ok(Current {
        customized: user.is_some(),
        keys: user.unwrap_or_else(|| inherited.clone()),
        inherited,
    })
}

pub fn current() -> Result<Current, String> {
    read_current(&directories()?, supported())
}

fn update(path: &Path, overrides: Option<Vec<KeyChord>>) -> Result<(), String> {
    config::edit(path, |doc| {
        if let Some(chords) = overrides {
            let mut values = Overrides::new();
            values.insert(QUICK.name.into(), chords);
            settings::check(&[QUICK], &values).map_err(anyhow::Error::msg)?;
            doc.entry("global_shortcuts")
                .or_insert(Item::Table(Table::new()))
                .as_table_like_mut()
                .ok_or_else(|| anyhow::anyhow!("Expected a global_shortcuts table"))?
                .insert(
                    QUICK.name,
                    value(
                        values[QUICK.name]
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Array>(),
                    ),
                );
        } else if let Some(table) = doc
            .get_mut("global_shortcuts")
            .and_then(Item::as_table_like_mut)
        {
            table.remove(QUICK.name);
            if table.is_empty() {
                doc.remove("global_shortcuts");
            }
        }
        Ok(())
    })
    .map_err(|e| e.to_string())
}

pub fn save(overrides: Option<Vec<KeyChord>>) -> Result<Current, String> {
    if !supported() {
        return Err("Global shortcuts are unavailable".into());
    }
    let dirs = directories()?;
    update(
        &dirs.last().ok_or("No user directory")?.join("config.toml"),
        overrides,
    )?;
    current()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn global_quick_capture_resolves_layers_without_requiring_sync() {
        let root = tempfile::tempdir().unwrap();
        let dirs = [root.path().to_owned()];
        let user = root.path().join("config.toml");
        std::fs::write(
            root.path().join("config.nix.toml"),
            "[global_shortcuts]\nquick_capture = ['Ctrl+Alt+J']",
        )
        .unwrap();
        assert_eq!(
            resolve(&dirs, true).unwrap(),
            vec!["Ctrl+Alt+J".parse::<KeyChord>().unwrap()]
        );
        std::fs::write(&user, "[global_shortcuts]\nquick_capture = []").unwrap();
        assert!(resolve(&dirs, true).unwrap().is_empty());
        std::fs::write(&user, "[global_shortcuts]\nquick_capture = ['Q']").unwrap();
        assert!(resolve(&dirs, true).is_err());
        assert!(resolve(&dirs, false).unwrap().is_empty());
    }

    #[test]
    fn global_quick_capture_update_preserves_other_preferences_and_resets_cleanly() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        fs::write(&path, "# stay\n[example]\nvalue=5\n").unwrap();
        update(&path, Some(vec!["Ctrl+Alt+J".parse().unwrap()])).unwrap();
        assert_eq!(keys(&document(&path).unwrap()).unwrap().unwrap().len(), 1);
        update(&path, None).unwrap();
        assert!(keys(&document(&path).unwrap()).unwrap().is_none());
        assert!(fs::read_to_string(&path).unwrap().contains("# stay"));
    }
}
