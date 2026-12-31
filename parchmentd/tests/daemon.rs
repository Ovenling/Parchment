use std::{
    fs::File,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn separate_headless_daemon_accepts_only_one_instance_per_user_state() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("state");
    let exe = std::path::PathBuf::from(env!("CARGO_BIN_EXE_parchmentd"));
    // A cross-compiled Windows test can be copied beside the staged helper.
    #[cfg(windows)]
    let exe = if exe.is_file() {
        exe
    } else {
        std::env::current_exe()
            .unwrap()
            .with_file_name("parchmentd.exe")
    };
    let daemon = || {
        let mut cmd = Command::new(&exe);
        cmd.env("HOME", home.path())
            .env(
                "XDG_STATE_HOME",
                if cfg!(windows) {
                    home.path().join("ignored")
                } else {
                    state.clone()
                },
            )
            .env("LOCALAPPDATA", &state)
            .env("APPDATA", home.path().join("roaming"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET");
        cmd
    };
    let help = daemon().arg("--help").output().unwrap();
    assert!(help.status.success());
    #[cfg(not(windows))]
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: parchmentd"));
    assert_eq!(
        daemon().arg("--example").output().unwrap().status.code(),
        Some(2)
    );
    assert!(!state.exists());

    let mut running = Daemon(daemon().spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    let guard = state.join("ing.ovenl.parchment/sync/daemon.lock");
    loop {
        assert!(
            running.0.try_wait().unwrap().is_none(),
            "daemon exited early"
        );
        if let Ok(file) = File::open(&guard)
            && matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
        {
            break;
        }
        assert!(Instant::now() < deadline, "daemon did not claim its lock");
        thread::sleep(Duration::from_millis(20));
    }

    let mut second = Daemon(
        daemon()
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while second.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "duplicate daemon kept running");
        thread::sleep(Duration::from_millis(20));
    }
    let expected = if cfg!(windows) { 0 } else { 1 };
    assert_eq!(second.0.wait().unwrap().code(), Some(expected));
    assert!(running.0.try_wait().unwrap().is_none());
    #[cfg(windows)]
    {
        for _ in 0..2 {
            assert!(daemon().arg("--stop").status().unwrap().success());
        }
        assert!(running.0.wait().unwrap().success());
    }
    assert!(!home.path().join("roaming").exists());
    assert!(!home.path().join("ignored").exists());
    drop(running);
    File::open(guard).unwrap().try_lock().unwrap();
}
