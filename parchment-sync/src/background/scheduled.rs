//! A scheduled job makes one pass over closed linked copies. Android owns
//! the schedule, so this worker never listens, parks, or waits for a LAN.
use super::*;
use std::time::SystemTime;

#[cfg(target_os = "android")]
static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn initialize(files_dir: &Path) {
    ROOT.get_or_init(|| files_dir.join("sync"));
}

#[cfg(target_os = "android")]
pub(super) fn root() -> Result<PathBuf> {
    ROOT.get()
        .cloned()
        .context("Missing Android sync directory")
}

#[cfg(target_os = "android")]
pub fn has_registrations() -> Result<bool> {
    registered_in(&root()?)
}

/// An open editor holds a lease without a handoff. Keep its schedule too.
pub(super) fn registered_in(root: &Path) -> Result<bool> {
    if !root.try_exists()? {
        return Ok(false);
    }
    ensure_private(root)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name().len() == 64
            && entry.file_type()?.is_dir()
            && entry.path().join(ENABLED).is_file()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "android")]
pub fn run_peers(stop: &Stop, extended: bool) -> Result<bool> {
    security::initialize()?;
    run_in(&root()?, stop, extended)
}

pub(super) fn run_in(root: &Path, stop: &Stop, extended: bool) -> Result<bool> {
    ensure_private(root)?;
    let mut refresh = false;
    let mut listeners = Vec::new();
    for job in jobs(root)?.into_values() {
        if !stop.active() {
            break;
        }
        let job = Arc::new(job);
        let listener = job.listen().ok();
        let result = job.exchange(stop, listener.as_ref().map(Relay::address));
        if let Some(listener) = listener {
            listeners.push(listener);
        }
        refresh |= matches!(result, Ok(true));
        if stop.active()
            && let Ok(_guard) = job.claim()
        {
            let _ = save_json(&job.dir, CHECK, &(SystemTime::now(), result.is_ok()));
        }
    }
    // Only a user-started session keeps listening after the outgoing pass.
    if extended {
        let until = Instant::now() + Duration::from_secs(24);
        while stop.active() && Instant::now() < until {
            thread::sleep(Duration::from_millis(200));
        }
        refresh |= !listeners.is_empty();
    }
    Ok(refresh)
}

impl Lease {
    pub fn last_check(&self) -> Option<(SystemTime, bool)> {
        load_json(&self.dir.join(CHECK)).ok()
    }
}
