//! Use child processes so no test mutates a multithreaded process's environment.
use parchment_sync::paths::{config_dir, data_dir, runtime_dir, state_dir};
use std::{env, path::PathBuf, process::Command};

#[test]
fn desktop_directories() {
    if let Some(root) = env::var_os("PARCHMENT_TEST_ROOT") {
        let root = PathBuf::from(root);
        let expected = |dir: &str| Some(root.join(dir).join("ing.ovenl.parchment"));
        #[cfg(windows)]
        {
            assert_eq!(config_dir(), expected("roaming"));
            assert_eq!(data_dir(), expected("local"));
            assert_eq!(state_dir(), expected("local"));
            assert_eq!(runtime_dir(), expected("local"));
        }
        #[cfg(target_os = "linux")]
        if env::var_os("PARCHMENT_TEST_FALLBACK").is_some() {
            assert_eq!(config_dir(), expected(".config"));
            assert_eq!(data_dir(), expected(".local/share"));
            assert_eq!(state_dir(), expected(".local/state"));
            assert_eq!(runtime_dir(), None);
        } else {
            assert_eq!(config_dir(), expected("config"));
            assert_eq!(data_dir(), expected("data"));
            assert_eq!(state_dir(), expected("state"));
            assert_eq!(runtime_dir(), expected("run"));
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(["--exact", "desktop_directories"])
        .env("PARCHMENT_TEST_ROOT", root)
        .env_remove("PARCHMENT_TEST_FALLBACK")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("APPDATA", root.join("roaming"))
        .env("LOCALAPPDATA", root.join("local"));
    assert!(cmd.status().unwrap().success());
    #[cfg(target_os = "linux")]
    {
        cmd.env("PARCHMENT_TEST_FALLBACK", "1")
            .env("XDG_CONFIG_HOME", "relative")
            .env_remove("XDG_DATA_HOME")
            .env("XDG_STATE_HOME", "")
            .env_remove("XDG_RUNTIME_DIR");
        assert!(cmd.status().unwrap().success());
    }
    assert_eq!(root.read_dir().unwrap().count(), 0);
}
