//! One graphical owner per user. The shortcut-only mode never starts a LAN
//! worker or accesses notebook data. Ordinary daemon sessions can own keys too.
use super::*;
use crate::shortcuts;
use ovenling_hotkeys::{Activation, KeyChord, Session as Hotkeys, Shortcut};
use std::process::{Child, Command, Stdio};

const OWNER: &str = "quick-capture.lock";
const ERROR: &str = "quick-capture-error.json";

fn listening() -> bool {
    root()
        .ok()
        .and_then(|dir| File::open(dir.join(OWNER)).ok())
        .is_some_and(|file| matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

pub fn error() -> Option<String> {
    if !listening() {
        return None;
    }
    load_json(&root().ok()?.join(ERROR)).ok()
}

/// Start a user-session helper only for an explicitly configured shortcut.
pub fn ensure_listener() -> Result<()> {
    if !shortcuts::supported()
        || listening()
        || shortcuts::current()
            .map_err(anyhow::Error::msg)?
            .keys
            .is_empty()
    {
        return Ok(());
    }
    #[cfg(windows)]
    if runtime::running() {
        return Ok(());
    }
    let program = if cfg!(windows) {
        "parchmentd.exe"
    } else {
        "parchmentd"
    };
    let mut cmd = Command::new(std::env::current_exe()?.with_file_name(program));
    #[cfg(target_os = "linux")]
    cmd.arg("--shortcuts");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start the Parchment shortcut listener")?;
    thread::Builder::new()
        .name("capture-helper".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}

pub(super) struct Owner {
    _lock: File,
    root: PathBuf,
    config: Vec<PathBuf>,
    previous: Option<Result<Vec<KeyChord>, String>>,
    listener: Hotkeys<()>,
    children: Vec<Child>,
}

impl Owner {
    pub(super) fn start(dir: &Path) -> Result<Option<Self>> {
        if !shortcuts::supported() {
            return Ok(None);
        }
        let config = shortcuts::directories().map_err(anyhow::Error::msg)?;
        let lock = match lock_at(&dir.join(OWNER)) {
            Ok(lock) => lock,
            Err(err)
                if matches!(
                    err.downcast_ref::<fs::TryLockError>(),
                    Some(fs::TryLockError::WouldBlock)
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        remove(dir, ERROR)?;
        Ok(Some(Self {
            _lock: lock,
            root: dir.to_owned(),
            config,
            previous: None,
            listener: Hotkeys::default(),
            children: vec![],
        }))
    }

    fn report(&self, error: &str) {
        eprintln!("Parchment Quick capture: {error}");
        let _ = save_json(&self.root, ERROR, &error);
    }

    pub(super) fn tick(&mut self) -> bool {
        let next = shortcuts::resolve(&self.config, true);
        if self.previous.as_ref() != Some(&next) {
            let result = match &next {
                Ok(keys) => {
                    let owner = thread::current();
                    self.listener.set(
                        crate::paths::APP_ID,
                        keys.iter()
                            .map(|key| Shortcut {
                                action: (),
                                chord: key.clone(),
                                description: "Quick capture".into(),
                            })
                            .collect(),
                        move || owner.unpark(),
                    )
                }
                Err(e) => Err(e.clone()),
            };
            match result {
                Ok(()) => {
                    let _ = remove(&self.root, ERROR);
                }
                Err(e) => self.report(&e),
            }
            self.previous = Some(next);
        }
        self.children
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        while let Some(event) = self.listener.poll() {
            match event {
                Activation::Pressed(_, ()) => {
                    if self.children.len() >= 4 {
                        continue;
                    }
                    // Reuse the public entry point, including single-instance
                    // forwarding, compact windows and the normal unlock gate.
                    let name = if cfg!(windows) {
                        "parchment.exe"
                    } else {
                        "parchment"
                    };
                    match std::env::current_exe().and_then(|exe| {
                        Command::new(exe.with_file_name(name))
                            .arg("--capture")
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()
                    }) {
                        Ok(child) => self.children.push(child),
                        Err(e) => self.report(&e.to_string()),
                    }
                }
                Activation::Released(..) => {}
                Activation::Revoked(_, e) => self.report(&e),
                Activation::Disconnected(e) => {
                    self.report(&e);
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(target_os = "linux")]
pub fn run() -> Result<()> {
    let dir = root()?;
    ensure_private(&dir)?;
    if let Some(mut owner) = Owner::start(&dir)? {
        while owner.tick() {
            if matches!(owner.previous, Some(Ok(ref keys)) if keys.is_empty()) {
                break;
            }
            thread::park_timeout(Duration::from_secs(1));
        }
    }
    Ok(())
}
