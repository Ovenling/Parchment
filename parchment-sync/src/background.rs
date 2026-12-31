//! Ownership passes between the editor and a per-user helper. A short file
//! lock fences every background commit. The editor holds it for the entire
//! open session. A fresh generation at handoff invalidates in-flight requests.
use super::*;
use parchment_core::{security, storage::Store};
use protocol::{Relay, Request, Response};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    thread,
};
use tempfile::NamedTempFile;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

#[cfg(any(target_os = "linux", windows))]
pub mod quick;
#[cfg(any(target_os = "linux", windows))]
mod runtime;
#[cfg(any(target_os = "android", test))]
mod scheduled;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "linux", windows))]
pub(super) use runtime::run;
#[cfg(any(target_os = "linux", windows))]
pub use runtime::running;
#[cfg(windows)]
pub use runtime::stop;
#[cfg(target_os = "android")]
pub use scheduled::{has_registrations, initialize, run_peers};

const READY: &str = "handoff.json";
const ENABLED: &str = "enabled.json";
const HEAD: &str = "head";
const OUT: &str = "outgoing";
const ACK: &str = "acknowledged";
#[cfg(any(target_os = "android", test))]
const CHECK: &str = "check.json";

#[cfg(target_os = "android")]
use scheduled::root;

#[cfg(any(target_os = "linux", windows))]
fn root() -> Result<PathBuf> {
    crate::paths::state_dir()
        .map(|dir| dir.join("sync"))
        .context("No local state directory for background sync")
}

#[cfg(unix)]
fn ensure_private(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir()
            && meta.mode() & 0o077 == 0
            && meta.uid() == rustix::process::geteuid().as_raw(),
        "Background sync needs a private state directory owned by your account"
    );
    Ok(())
}

#[cfg(windows)]
fn ensure_private(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        fs::create_dir_all(path)?;
        parchment_core::storage::restrict_directory(path)?;
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Background sync needs a private state directory owned by your account"
    );
    Ok(())
}

fn lock_at(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    #[cfg(windows)]
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = options.open(path)?;
    #[cfg(windows)]
    ensure!(
        file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Invalid sync lock"
    );
    file.try_lock()
        .context("Another process is using background sync")?;
    Ok(file)
}

fn claim_slot(dir: &Path) -> Result<File> {
    // Windows cannot rename a directory with open children. Keep this
    // slot's lock beside it so the whole handoff can be moved to recovery
    // while still excluding both editor and helper from the original name.
    #[cfg(windows)]
    let path = dir.with_extension("lock");
    #[cfg(unix)]
    let path = dir.join("owner.lock");
    lock_at(&path)
}

fn atomic(dir: &Path, name: &str, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let mut temp = NamedTempFile::new_in(dir)?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(name))?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn remove(dir: &Path, name: &str) -> Result<()> {
    match fs::remove_file(dir.join(name)) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        value => Ok(value?),
    }
}

fn save_json(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    atomic(dir, name, |file| Ok(serde_json::to_writer(file, value)?))
}

fn load_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let file = File::open(path)?;
    let mut data = Zeroizing::new(Vec::new());
    file.take(1024 * 1024 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= 1024 * 1024,
        "Oversized background registration"
    );
    Ok(serde_json::from_slice(&data)?)
}

fn slot(root: &Path, path: &Path) -> PathBuf {
    root.join(format!(
        "{:x}",
        Sha256::digest(path.as_os_str().as_encoded_bytes())
    ))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Binding {
    path: PathBuf,
    device: u64,
    inode: u64,
    salt: Option<security::WorkspaceId>,
    workspace: Id,
}

impl Binding {
    fn new(path: &Path, workspace: Id) -> Result<Self> {
        let path = fs::canonicalize(path)?;
        let (device, inode) = parchment_core::storage::single_file_identity(&path)
            .context("Use the original file without hard links for background sync.")?;
        let salt = security::encrypted_id(&path)?;
        Ok(Self {
            path,
            device,
            inode,
            salt,
            workspace,
        })
    }

    fn check(&self) -> Result<()> {
        ensure!(
            &Self::new(&self.path, self.workspace)? == self,
            "The registered workspace file changed"
        );
        Ok(())
    }
}

/// Only the restricted transport grant and sealed payloads leave a protected
/// workspace. This file contains neither a database key nor a snapshot key.
#[derive(Serialize, Deserialize)]
struct Job {
    #[serde(skip)]
    dir: PathBuf,
    binding: Binding,
    peer: Id,
    addr: SocketAddr,
    generation: Id,
    #[serde(skip)]
    cache: std::sync::Mutex<Option<(Source, Round)>>,
}

// A job is scoped to one handoff generation. The editor and other workers
// must hold the same lease to replace the sealed file or edit the database.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Plain(i64),
    Sealed((u64, u64), u64, std::time::SystemTime),
}

impl Job {
    fn read(dir: &Path) -> Result<Self> {
        let mut job: Self = load_json(&dir.join(READY))?;
        job.dir = dir.to_owned();
        ensure!(
            slot(
                dir.parent().context("Missing sync directory")?,
                &job.binding.path
            ) == dir
                && job.binding == load_json::<Binding>(&dir.join(ENABLED))?,
            "Background sync registration changed"
        );
        job.binding.check()?;
        Ok(job)
    }

    fn claim(&self) -> Result<File> {
        let guard = claim_slot(&self.dir)?;
        ensure!(
            Self::read(&self.dir)?.generation == self.generation,
            "The editor took over synchronization"
        );
        Ok(guard)
    }

    fn protected(&self) -> bool {
        self.binding.salt.is_some()
    }
}

fn jobs(root: &Path) -> Result<BTreeMap<PathBuf, Job>> {
    let mut jobs = BTreeMap::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let dir = entry.path();
        if entry.file_name().len() != 64
            || !entry.file_type()?.is_dir()
            || !dir.join(READY).is_file()
        {
            continue;
        }
        if ensure_private(&dir).is_ok()
            && let Ok(job) = Job::read(&dir)
        {
            jobs.insert(dir, job);
        }
    }
    Ok(jobs)
}

pub struct Lease {
    dir: PathBuf,
    binding: Binding,
    _guard: File,
}

impl Lease {
    pub fn enable(store: &Store, profile: &Profile) -> Result<Self> {
        Self::enable_in(&root()?, store, profile)
    }
    fn enable_in(root: &Path, store: &Store, profile: &Profile) -> Result<Self> {
        store.check_lan_revision()?;
        ensure!(
            profile.ready(),
            "Pair these devices again before enabling background sync"
        );
        let binding = Binding::new(store.path(), profile.group())?;
        let dir = slot(root, &binding.path);
        ensure_private(root)?;
        ensure_private(&dir)?;
        let guard = claim_slot(&dir)?;
        #[cfg(unix)]
        let mut guard = guard;
        if dir.join(READY).try_exists()? {
            ensure!(
                Job::read(&dir).is_err(),
                "Reopen the workspace before enabling sync. Pending changes are available."
            );
            // A replacement at the same path must not consume or destroy a
            // previous notebook's queued edits, even with a broken manifest.
            preserve_dir(&dir)?;
            ensure_private(&dir)?;
            #[cfg(unix)]
            {
                // On Unix the original lock moved with the directory.
                guard = claim_slot(&dir)?;
            }
        }
        for name in [HEAD, OUT, ACK] {
            remove(&dir, name)?;
        }
        #[cfg(any(target_os = "android", test))]
        remove(&dir, CHECK)?;
        save_json(&dir, ENABLED, &binding)?;
        Ok(Self {
            dir,
            binding,
            _guard: guard,
        })
    }

    pub fn acquire(path: &Path) -> Result<Option<Self>> {
        let Ok(root) = root() else { return Ok(None) };
        Self::acquire_in(&root, path)
    }

    fn acquire_in(root: &Path, path: &Path) -> Result<Option<Self>> {
        let Ok(real) = fs::canonicalize(path) else {
            return Ok(None);
        };
        let dir = slot(root, &real);
        if !dir.join(ENABLED).try_exists()? {
            return Ok(None);
        }
        ensure_private(root)?;
        ensure_private(&dir)?;
        // A daemon only holds this lock for local IO, never across a network wait.
        let until = Instant::now() + Duration::from_secs(3);
        let guard = loop {
            match claim_slot(&dir) {
                Ok(guard) => break guard,
                Err(_) if Instant::now() < until => thread::sleep(Duration::from_millis(25)),
                Err(e) => return Err(e.context("Close the other editor and try again")),
            }
        };
        let Ok(binding) = load_json::<Binding>(&dir.join(ENABLED)) else {
            // Never process a malformed registration or block the user's
            // database on a damaged opt-in marker.
            preserve_dir(&dir)?;
            return Ok(None);
        };
        if binding.path != real || binding.check().is_err() {
            return Ok(None);
        }
        Ok(Some(Self {
            dir,
            binding,
            _guard: guard,
        }))
    }

    pub fn preserve(&self) -> Result<PathBuf> {
        preserve_dir(&self.dir)
    }

    /// A local password change replaces the file while the editor still
    /// holds the registration lock. Only renew that same open workspace.
    pub fn rebind_after_protection_change(
        &mut self,
        store: &Store,
        profile: &Profile,
    ) -> Result<()> {
        store.check_lan_revision()?;
        ensure!(
            profile.ready()
                && profile.group() == self.binding.workspace
                && !self.dir.join(READY).try_exists()?,
            "The background pairing changed."
        );
        let binding = Binding::new(store.path(), profile.group())?;
        ensure!(
            binding.path == self.binding.path
                && binding.salt == store.credentials().map(|(_, salt)| salt),
            "The registered workspace file changed"
        );
        save_json(&self.dir, ENABLED, &binding)?;
        self.binding = binding;
        Ok(())
    }

    pub fn disable(&self) -> Result<()> {
        for name in [READY, ENABLED, OUT, HEAD, ACK] {
            remove(&self.dir, name)?;
        }
        #[cfg(any(target_os = "android", test))]
        remove(&self.dir, CHECK)?;
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    pub fn handoff(&self, store: &Store, profile: &Profile, doc: &Workspace) -> Result<()> {
        self.handoff_cached(store, profile, doc, &Session::default())
    }

    pub fn handoff_cached(
        &self,
        store: &Store,
        profile: &Profile,
        doc: &Workspace,
        session: &Session,
    ) -> Result<()> {
        store.check_lan_revision()?;
        self.binding.check()?;

        ensure!(
            profile.ready() && self.binding.workspace == profile.group(),
            "Pairing changed"
        );
        ensure!(
            !self.dir.join(READY).try_exists()?,
            "There is already a pending handoff"
        );
        let job = Job {
            dir: self.dir.clone(),
            binding: self.binding.clone(),
            peer: profile.id(),
            addr: profile.addr,
            generation: new_id(),
            cache: Default::default(),
        };
        if job.protected() {
            let vault = session.sealed(profile, store, doc)?;
            job.put(&Round {
                route: profile.route.clone(),
                addr: profile.addr,
                protected: true,
                vault,
            })?;
        }
        save_json(&self.dir, READY, &job)
    }

    pub fn reclaim(
        &self,
        store: &mut Store,
        profile: &mut Profile,
        doc: &mut Workspace,
        last: &mut Option<Id>,
    ) -> Result<Option<Box<Review>>> {
        ensure!(
            profile.group() == self.binding.workspace,
            "The background pairing changed."
        );
        let mut review = None;
        if self.dir.join(READY).try_exists()? {
            let job = Job::read(&self.dir)?;
            job.check_profile(profile)?;
            let current = Arc::new(doc.clone());
            let applied = if job.protected() {
                exchange::reclaim(job.get()?, profile, store, &current, *last)?
            } else {
                apply(Report::default(), profile, store, &current, *last)?
            };
            if let Some(next) = applied.workspace {
                *last = last.filter(|id| next.pages.contains_key(id));
                *doc = Arc::unwrap_or_clone(next);
            }
            review = applied.review;
            remove(&self.dir, READY)?;
            #[cfg(unix)]
            File::open(&self.dir)?.sync_all()?;
        }
        for name in [OUT, HEAD, ACK] {
            remove(&self.dir, name)?;
        }
        Ok(review)
    }
}

// Keep unreadable packets for recovery without registering the directory
// as a live endpoint or blocking access to a healthy notebook.
fn preserve_dir(dir: &Path) -> Result<PathBuf> {
    let path = dir.with_file_name(format!("paused-{}", new_id()));
    fs::rename(dir, &path)?;
    Ok(path)
}

impl Job {
    fn check_profile(&self, profile: &Profile) -> Result<()> {
        ensure!(
            self.peer == profile.id() && self.binding.workspace == profile.group(),
            "Background pairing changed"
        );
        Ok(())
    }

    // The route and the operations it authorizes are renamed together.
    // No content key, journal plaintext or membership signing seed is here.
    fn put(&self, round: &Round) -> Result<()> {
        let grant = Zeroizing::new(serde_json::to_vec(&round.route)?);
        ensure!(grant.len() <= 4 * 1024 * 1024, "Oversized membership grant");
        atomic(&self.dir, HEAD, |f| {
            f.write_all(&(grant.len() as u32).to_le_bytes())?;
            f.write_all(&grant)?;
            f.write_all(&round.vault.bytes()?)?;
            Ok(())
        })
    }

    fn get(&self) -> Result<Round> {
        let mut file = File::open(self.dir.join(HEAD))?;
        let mut header = [0; 4];
        file.read_exact(&mut header)?;
        let size = u32::from_le_bytes(header) as usize;
        ensure!(size <= 4 * 1024 * 1024, "Oversized grant");
        let mut bytes = Zeroizing::new(vec![0u8; size]);
        file.read_exact(&mut bytes)?;
        let route: Route = serde_json::from_slice(&bytes)?;
        ensure!(
            route.me == self.peer && route.id() == self.binding.workspace,
            "Invalid background device"
        );
        route.check()?;
        let mut records = Vec::new();
        file.take(1024 * 1024 * 1024 + 1)
            .read_to_end(&mut records)?;
        ensure!(
            records.len() <= 1024 * 1024 * 1024,
            "Oversized sealed history"
        );
        let vault = Vault::read(&records, &route)?;
        Ok(Round {
            protected: self.protected(),
            route,
            vault,
            addr: self.addr,
        })
    }

    fn source(&self) -> Result<Source> {
        if !self.protected() {
            return Ok(Source::Plain(Store::plain_lan_revision(
                &self.binding.path,
            )?));
        }
        let path = self.dir.join(HEAD);
        let meta = fs::metadata(&path)?;
        Ok(Source::Sealed(
            parchment_core::storage::file_identity(&path)?,
            meta.len(),
            meta.modified()?,
        ))
    }

    fn load(&self) -> Result<(Round, Source)> {
        let mut cache = self.cache.lock().unwrap();
        let mut source = self.source()?;
        if let Some((key, round)) = &*cache
            && *key == source
        {
            return Ok((round.clone(), source));
        }
        *cache = None;
        let round = if self.protected() {
            self.get()?
        } else {
            let (mut store, doc, last) = Store::open_existing(&self.binding.path)?;
            let profile = Profile::read(store.lan_settings()?.context("Sync is disabled")?)?;
            self.check_profile(&profile)?;
            let round = prepare(&profile, &mut store, &Arc::new(doc), last)?;
            source = Source::Plain(store.lan_revision());
            round
        };
        // Retain only the restricted grant and sealed operations, never
        // a workspace, open database or content/signing key.
        if round.vault.small_enough_to_retain() {
            *cache = Some((source, round.clone()));
        }
        Ok((round, source))
    }

    fn commit(&self, round: Round, source: Source) -> Result<bool> {
        self.binding.check()?;
        if let Source::Plain(revision) = source {
            let (mut store, doc, last) = Store::open_existing(&self.binding.path)?;
            ensure!(
                store.lan_revision() == revision,
                "Workspace changed during background sync"
            );
            let mut profile = Profile::read(store.lan_settings()?.context("Sync is disabled")?)?;
            self.check_profile(&profile)?;
            let merged = exchange::reclaim(round, &mut profile, &mut store, &Arc::new(doc), last)?;
            Ok(merged.workspace.is_some())
        } else {
            ensure!(self.source()? == source, "Background handoff changed");
            self.put(&round)?;
            Ok(false)
        }
    }

    fn serve(&self, request: Request) -> Result<Response> {
        let _guard = self.claim()?;
        let (round, plain) = self.load()?;
        protocol::background_serve(request, round, |round| self.commit(round, plain).map(drop))
    }

    fn listen(self: &Arc<Self>) -> Result<Relay> {
        let round = {
            let _guard = self.claim()?;
            self.load()?.0
        };
        ensure!(round.route.active(), "Device removed");
        let owner = self.clone();
        Relay::background(&round, move |request| owner.serve(request))
    }

    fn exchange(&self, stop: &Stop, addr: Option<SocketAddr>) -> Result<bool> {
        let mut round = {
            let _guard = self.claim()?;
            self.load()?.0
        };
        if let Some(addr) = addr {
            round.addr = addr;
        }
        let report = round.exchange_checked(stop, || self.claim().map(drop))?;
        if report.parcels.is_empty() {
            return Ok(false);
        }
        let _guard = self.claim()?;
        let (mut current, plain) = self.load()?;
        let mut changed = false;
        for parcel in report.parcels {
            if current.route.active() {
                changed |= current.receive(&parcel)?;
            }
        }
        if changed {
            self.commit(current, plain)
        } else {
            Ok(false)
        }
    }
}
