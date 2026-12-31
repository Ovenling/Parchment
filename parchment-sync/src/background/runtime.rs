//! One process per login, one listener and periodic sender per registered
//! workspace. No runtime dependency on a display server or the editor.
use super::*;

const INTERVAL: Duration = Duration::from_secs(30);
const NETWORK_CHECK: Duration = Duration::from_secs(5);
const GUARD: &str = "daemon.lock";

pub fn running() -> bool {
    root()
        .ok()
        .and_then(|dir| File::open(dir.join(GUARD)).ok())
        .is_some_and(|file| matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

struct Client {
    stop: Stop,
    worker: Option<thread::JoinHandle<()>>,
}

impl Client {
    fn start(job: Arc<Job>, addr: SocketAddr) -> Result<Self> {
        let stop = Stop::new();
        let token = stop.clone();
        let worker = thread::Builder::new()
            .name("sync-client".into())
            .spawn(move || {
                let mut failed = false;
                while token.active() {
                    let result = job.exchange(&token,Some(addr));
                    if !token.active() {
                        break;
                    }
                    if result.is_err() && !failed {
                        eprintln!(
                            "Parchment: sync paused. Check connectivity and open LAN sync to review pending changes."
                        );
                    }
                    failed = result.is_err();
                    thread::park_timeout(INTERVAL);
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            // DNS-free connects are bounded. Other workspaces must never
            // wait for an unreachable host before releasing their sockets.
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

struct Worker {
    _sender: Client,
    listener: Relay,
    check_at: Instant,
}
impl Worker {
    fn start(job: Job) -> Result<Self> {
        let job = Arc::new(job);
        let listener = job.listen()?;
        let sender = Client::start(job, listener.address())?;
        Ok(Self {
            _sender: sender,
            listener,
            check_at: Instant::now() + NETWORK_CHECK,
        })
    }
    fn active(&mut self, job: &Job) -> bool {
        if Instant::now() < self.check_at {
            return self.listener.active();
        }
        self.check_at = Instant::now() + NETWORK_CHECK;
        discovery::device_address(Some(job.addr)).is_ok_and(|addr| self.listener.serving(addr))
    }
}
#[derive(Default)]
pub(super) struct Supervisor {
    workers: BTreeMap<PathBuf, (Id, Worker)>,
    retry: BTreeMap<PathBuf, Instant>,
}

impl Supervisor {
    pub(super) fn tick(&mut self, root: &Path) -> Result<()> {
        let jobs = jobs(root)?;
        self.workers.retain(|dir, (id, worker)| {
            jobs.get(dir)
                .is_some_and(|j| j.generation == *id && worker.active(j))
        });
        self.retry
            .retain(|dir, until| jobs.contains_key(dir) && Instant::now() < *until);
        for (dir, job) in jobs {
            if self.workers.contains_key(&dir) || self.retry.contains_key(&dir) {
                continue;
            }
            let generation = job.generation;
            match Worker::start(job) {
                Ok(worker) => {
                    self.workers.insert(dir, (generation, worker));
                }
                Err(error) => {
                    eprintln!("Parchment: could not start LAN sync: {error}. Retrying.");
                    self.retry
                        .insert(dir, Instant::now() + Duration::from_secs(10));
                }
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
const STOP: &str = "daemon.stop";

/// Used by the per-user Windows installer. Wait for all listeners to release
/// their file claims before reporting completion to the installer.
#[cfg(windows)]
pub fn stop() -> Result<()> {
    let root = root()?;
    if !running() {
        return Ok(());
    }
    ensure_private(&root)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while running() {
        // The process may still be clearing a previous shutdown marker
        // immediately after it acquired the single-instance lock.
        if !root.join(STOP).try_exists()? {
            atomic(&root, STOP, |_| Ok(()))?;
        }
        ensure!(
            Instant::now() < deadline,
            "Background sync is still shutting down"
        );
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

pub(crate) fn run() -> Result<()> {
    let root = root()?;
    ensure_private(&root)?;
    let _lock = match lock_at(&root.join(GUARD)) {
        Ok(lock) => lock,
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.downcast_ref::<fs::TryLockError>(),
                Some(fs::TryLockError::WouldBlock)
            ) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error.context("The Parchment sync daemon is already running")),
    };
    #[cfg(windows)]
    remove(&root, STOP)?;
    security::initialize()?;
    // Failure to register a desktop key must never disable headless sync.
    let mut shortcuts = quick::Owner::start(&root).unwrap_or_else(|error| {
        eprintln!("Parchment Quick capture: {error}");
        None
    });
    let mut supervisor = Supervisor::default();
    loop {
        #[cfg(windows)]
        if root.join(STOP).try_exists()? {
            // Finish outstanding writes before releasing the lifetime lock.
            for (_, worker) in supervisor.workers.values_mut() {
                worker._sender.stop.cancel();
                if let Some(client) = worker._sender.worker.take() {
                    client.thread().unpark();
                    let _ = client.join();
                }
            }
            drop(supervisor);
            remove(&root, STOP)?;
            return Ok(());
        }
        if let Some(owner) = &mut shortcuts
            && !owner.tick()
        {
            shortcuts = None;
        }
        supervisor.tick(&root)?;
        thread::park_timeout(Duration::from_millis(if supervisor.workers.is_empty() {
            1500
        } else {
            500
        }));
    }
}
