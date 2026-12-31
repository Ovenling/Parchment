//! Per-user locations shared by the editor and the standalone background helper.
//! Resolving a path never creates directories or mutates the process environment.
use std::{env, path::PathBuf};

#[cfg(not(target_os = "android"))]
pub const APP_ID: &str = "ing.ovenl.parchment";
// Android owns a separate, sandboxed storage layout.
#[cfg(target_os = "android")]
const APP_ID: &str = "parchment";

fn absolute(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(unix)]
fn xdg(name: &str, fallback: &str) -> Option<PathBuf> {
    absolute(name)
        .or_else(|| absolute("HOME").map(|home| home.join(fallback)))
        .map(|root| root.join(APP_ID))
}

pub fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        absolute("APPDATA").map(|root| root.join(APP_ID))
    }
    #[cfg(unix)]
    {
        xdg("XDG_CONFIG_HOME", ".config")
    }
}

pub fn data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        absolute("LOCALAPPDATA").map(|root| root.join(APP_ID))
    }
    #[cfg(unix)]
    {
        xdg("XDG_DATA_HOME", ".local/share")
    }
}

pub fn state_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        data_dir()
    }
    #[cfg(target_os = "linux")]
    {
        xdg("XDG_STATE_HOME", ".local/state")
    }
    #[cfg(target_os = "android")]
    {
        config_dir()
    }
}

pub fn runtime_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        data_dir()
    }
    #[cfg(unix)]
    {
        absolute("XDG_RUNTIME_DIR").map(|root| root.join(APP_ID))
    }
}
