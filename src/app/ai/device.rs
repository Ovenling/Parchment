//! These grants refer to particular files or OS keyring slots on this device.
//! A shared preferences file must never grant access to a workspace.
use super::Device;
use anyhow::Result;
use std::{collections::BTreeSet, fs, io::ErrorKind, path::Path};

impl Device {
    pub(in crate::app) fn read(dir: &Path) -> Result<Self> {
        match fs::read(dir.join("ai.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub(in crate::app) fn save_changes(&self, before: &Self, dir: &Path) -> Result<()> {
        // Another open workspace may have changed its own grants in the meantime.
        fn merge(current: &mut BTreeSet<String>, old: &BTreeSet<String>, new: &BTreeSet<String>) {
            for removed in old.difference(new) {
                current.remove(removed);
            }
            current.extend(new.difference(old).cloned());
        }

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
            .open(dir.join("ai.lock"))?;
        lock.try_lock()?;
        let mut current = Self::read(dir)?;
        merge(&mut current.enabled, &before.enabled, &self.enabled);
        merge(&mut current.local, &before.local, &self.local);
        merge(&mut current.keys, &before.keys, &self.keys);
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, &current)?;
        file.as_file().sync_all()?;
        file.persist(dir.join("ai.json"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::preferences::Preferences;

    #[test]
    fn copied_preferences_cannot_grant_access_and_stale_windows_cannot_restore_revocations()
    -> Result<()> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("state");
        let config = root.path().join("config.toml");
        let mut first = Device::default();
        first.enabled.insert("first".into());
        first.keys.insert("slot".into());
        first.save_changes(&Device::default(), &state)?;
        let mut prefs = Preferences::default();
        prefs.ai.device = Device::read(&state)?;
        assert_eq!(prefs.ai.device, first);
        parchment_sync::config::write_preferences(&config, &prefs)?;
        let text = fs::read_to_string(&config)?;
        assert!(!text.contains("first") && !text.contains("slot"));
        assert_eq!(Preferences::read(&config)?.ai.device, Device::default());
        fs::write(
            &config,
            "[preferences.ai]\nenabled = ['fake']\nlocal = ['fake']\nkeys = ['fake']\n",
        )?;
        assert_eq!(Preferences::read(&config)?.ai.device, Device::default());

        Device::default().save_changes(&first, &state)?;
        let mut second = first.clone();
        second.local.insert("second".into());
        second.save_changes(&first, &state)?;
        let saved = Device::read(&state)?;
        assert!(saved.enabled.is_empty() && saved.keys.is_empty());
        assert!(saved.local.contains("second"));
        Ok(())
    }
}
