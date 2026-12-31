//! Optional local key slots. A portable workspace never contains a PIN verifier
//! or a credential handle. The device protects a random secret for each PIN.
//! A security key supplies its credential-specific HMAC secret.
#[cfg(target_os = "linux")]
use super::fido;
#[cfg(windows)]
use super::secrets;
use super::{Key, WorkspaceId};
#[cfg(target_os = "android")]
use crate::android::secrets;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{
    aead::{self, AES_256_GCM, LessSafeKey, Nonce, UnboundKey},
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(target_os = "linux")]
use std::{
    io::Write,
    process::{Command, Stdio},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Pin,
    SecurityKey,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Self::Pin => "pin",
            Self::SecurityKey => "fido",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Status {
    pub pin: bool,
    pub security_key: bool,
    pub fido_pin: bool,
}

pub(crate) const PIN_DIGITS: usize = 6;
pub(crate) const BAD_PIN: &str = "Enter exactly 6 digits.";

pub(crate) fn valid_pin(pin: &str) -> bool {
    pin.len() == PIN_DIGITS && pin.bytes().all(|n| n.is_ascii_digit())
}

#[cfg(target_os = "linux")]
const UNAVAILABLE: &str = "Unlock your desktop keyring or use the workspace password.";
const INVALID: &str = "Quick unlock is unavailable. Use the workspace password.";
const STORAGE: &str = "Couldn’t save quick unlock settings. Check your local state directory.";

/// No passwords, PINs or cleartext key material are serializable.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    version: u8,
    handle: Vec<u8>,
    nonce: [u8; 12],
    sealed: Vec<u8>,
    failures: u8,
    retry_at: u64,
}

fn random(out: &mut [u8]) -> Result<()> {
    SystemRandom::new()
        .fill(out)
        .map_err(|_| anyhow::anyhow!("Couldn’t generate random bytes."))
}

fn pin_key(id: &WorkspaceId, pepper: &Key, pin: &str) -> Key {
    // The random prefix is unique per enrollment. Even a copied slot and
    // database together are insufficient to check a PIN guess.
    let mut input = Zeroizing::new([0u8; 32 + PIN_DIGITS]);
    input[..32].copy_from_slice(&pepper[..]);
    let used = 32 + pin.len();
    input[32..used].copy_from_slice(pin.as_bytes());
    let mut out = Key::default();
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        id,
        &input[..used],
        &mut out[..],
    );
    out
}

fn cipher(key: &Key) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key[..]).expect("32-byte AES key"))
}

fn aad(id: &WorkspaceId, method: Method, handle: &[u8]) -> aead::Aad<Vec<u8>> {
    aead::Aad::from(
        [
            b"Parchment/quick/v1/".as_slice(),
            method.name().as_bytes(),
            id,
            handle,
        ]
        .concat(),
    )
}

impl Slot {
    fn seal(
        id: &WorkspaceId,
        method: Method,
        handle: Vec<u8>,
        wrapping: &Key,
        key: &Key,
    ) -> Result<Self> {
        let mut nonce = [0; 12];
        random(&mut nonce)?;
        let mut sealed = Zeroizing::new(Vec::with_capacity(32 + AES_256_GCM.tag_len()));
        sealed.extend_from_slice(&key[..]);
        cipher(wrapping)
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                aad(id, method, &handle),
                &mut *sealed,
            )
            .map_err(|_| anyhow::anyhow!("Couldn’t protect the workspace key."))?;
        Ok(Self {
            version: 1,
            handle,
            nonce,
            sealed: std::mem::take(&mut *sealed),
            failures: 0,
            retry_at: 0,
        })
    }

    fn open(&self, id: &WorkspaceId, method: Method, wrapping: &Key) -> Option<Key> {
        let mut buf = Zeroizing::new(self.sealed.clone());
        let raw = cipher(wrapping)
            .open_in_place(
                Nonce::assume_unique_for_key(self.nonce),
                aad(id, method, &self.handle),
                &mut buf,
            )
            .ok()?;
        let mut key = Key::default();
        key.copy_from_slice(raw);
        Some(key)
    }

    fn read(path: &Path, method: Method) -> Result<Self> {
        let mut options = File::options();
        #[cfg(unix)]
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        #[cfg(windows)]
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = options.read(true).open(path).context(INVALID)?;
        const MAX_SLOT_BYTES: u64 = 16 * 1024;
        let info = file.metadata().context(INVALID)?;
        ensure!(info.is_file() && info.len() <= MAX_SLOT_BYTES, INVALID);
        let slot: Self = serde_json::from_reader(file.take(MAX_SLOT_BYTES)).context(INVALID)?;
        ensure!(
            slot.version == 1 && slot.sealed.len() == 32 + AES_256_GCM.tag_len(),
            INVALID
        );
        match method {
            Method::Pin => ensure!(slot.handle.len() == 16, INVALID),
            Method::SecurityKey => ensure!((1..=2048).contains(&slot.handle.len()), INVALID),
        }
        Ok(slot)
    }

    fn write(&self, path: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context(STORAGE)?)?;
        #[cfg(unix)]
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
}

fn location(dir: &Path, id: &WorkspaceId, method: Method) -> PathBuf {
    dir.join("quick-unlock")
        .join(B64.encode(id))
        .join(method.name())
}

// Serialize read/modify/write so parallel windows cannot reset the PIN
// cooldown. A directory on Unix or a sibling lock file on Windows survives
// atomic replacement of the slot.
struct SlotLock(File);

impl Drop for SlotLock {
    fn drop(&mut self) {
        // A concurrently spawned child may briefly hold a duplicate fd until
        // exec. Release the shared open-file-description lock explicitly.
        #[cfg(windows)]
        let _ = self.0.unlock();
        #[cfg(unix)]
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

fn lock(path: &Path, create: bool) -> Result<SlotLock> {
    ensure!(
        path.is_absolute(),
        "Quick unlock needs a local state directory."
    );
    let parent = path.parent().context(STORAGE)?;
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        builder.recursive(true).create(parent).context(STORAGE)?;
    }
    #[cfg(windows)]
    let dir = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(parent.join("slot.lock"))
        .context(STORAGE)?;
    #[cfg(windows)]
    dir.try_lock().context("Quick unlock is busy. Try again.")?;
    #[cfg(unix)]
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)
        .context(STORAGE)?;
    // std's File::try_lock returns Unsupported on Android.
    #[cfg(unix)]
    rustix::fs::flock(&dir, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .context("Quick unlock is busy. Try again.")?;
    Ok(SlotLock(dir))
}

pub(crate) fn status(dir: &Path, id: &WorkspaceId) -> Status {
    if !dir.is_absolute() {
        return Status::default();
    }
    #[cfg(target_os = "linux")]
    let fido = Slot::read(&location(dir, id, Method::SecurityKey), Method::SecurityKey).ok();
    Status {
        // Slots never store the PIN length. Keep existing six-digit PINs
        // usable and let password holders replace or remove any older slot.
        pin: Slot::read(&location(dir, id, Method::Pin), Method::Pin).is_ok(),
        #[cfg(target_os = "linux")]
        security_key: fido.is_some(),
        #[cfg(target_os = "linux")]
        fido_pin: fido.is_some_and(|s| fido::needs_pin(&s.handle)),
        #[cfg(not(target_os = "linux"))]
        security_key: false,
        #[cfg(not(target_os = "linux"))]
        fido_pin: false,
    }
}

// Separate machine-specific I/O from the slot format and retry policy.
trait Device {
    fn enroll(&self, id: &WorkspaceId, method: Method, pin: &str) -> Result<(Vec<u8>, Key)>;
    fn derive(&self, id: &WorkspaceId, method: Method, handle: &[u8], pin: &str) -> Result<Key>;
    fn clear_pin(&self, id: &WorkspaceId, handle: &[u8]) -> Result<()>;
}

struct Desktop;

#[cfg(target_os = "linux")]
fn secret_tool(action: &str, id: &WorkspaceId, handle: &[u8]) -> Command {
    let mut cmd = Command::new(option_env!("PARCHMENT_SECRET_TOOL").unwrap_or("secret-tool"));
    cmd.arg(action);
    if action == "store" {
        cmd.arg("--label=Parchment PIN unlock");
    }
    // Base64url can begin with a hyphen. Prefix attributes so they never
    // look like command-line flags to the option parser.
    cmd.args([
        "application",
        "ing.ovenl.parchment",
        "workspace",
        &format!("v1-{}", B64.encode(id)),
        "slot",
        &format!("v1-{}", B64.encode(handle)),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd
}

#[cfg(any(target_os = "android", windows))]
impl Device for Desktop {
    fn enroll(&self, id: &WorkspaceId, method: Method, pin: &str) -> Result<(Vec<u8>, Key)> {
        ensure!(method == Method::Pin, "Security keys require Linux");
        let mut handle = vec![0; 16];
        let mut pepper = Key::default();
        random(&mut handle)?;
        random(&mut pepper[..])?;
        let encoded = Zeroizing::new(B64.encode(&pepper[..]));
        secrets::set(&pin_slot(id, &handle), Some(&encoded))?;
        Ok((handle, pin_key(id, &pepper, pin)))
    }
    fn derive(&self, id: &WorkspaceId, method: Method, handle: &[u8], pin: &str) -> Result<Key> {
        ensure!(method == Method::Pin, "Security keys require Linux");
        let encoded = secrets::get(&pin_slot(id, handle))?
            .context("PIN unavailable. Use the workspace password.")?;
        let mut pepper = Key::default();
        ensure!(
            B64.decode_slice(encoded.as_bytes(), &mut pepper[..]) == Ok(32),
            "Invalid PIN slot"
        );
        Ok(pin_key(id, &pepper, pin))
    }
    fn clear_pin(&self, id: &WorkspaceId, handle: &[u8]) -> Result<()> {
        secrets::set(&pin_slot(id, handle), None)
    }
}

#[cfg(any(target_os = "android", windows))]
fn pin_slot(id: &WorkspaceId, handle: &[u8]) -> String {
    format!("pin-{}-{}", B64.encode(id), B64.encode(handle))
}

#[cfg(target_os = "linux")]
impl Device for Desktop {
    fn enroll(&self, id: &WorkspaceId, method: Method, pin: &str) -> Result<(Vec<u8>, Key)> {
        if method == Method::SecurityKey {
            return fido::enroll(pin);
        }
        let mut handle = vec![0; 16];
        let mut pepper = Key::default();
        random(&mut handle)?;
        random(&mut pepper[..])?;
        let encoded = Zeroizing::new(B64.encode(&pepper[..]));
        let mut child = secret_tool("store", id, &handle)
            .stdin(Stdio::piped())
            .spawn()
            .context("PIN unlock requires secret-tool and a desktop keyring.")?;
        // secret-tool reads until EOF. No key or PIN is included in argv,
        // the environment, the item label or the searchable attributes.
        let sent = child
            .stdin
            .take()
            .context(UNAVAILABLE)?
            .write_all(encoded.as_bytes());
        let status = child.wait().context(UNAVAILABLE)?;
        sent.context(UNAVAILABLE)?;
        ensure!(status.success(), UNAVAILABLE);
        Ok((handle, pin_key(id, &pepper, pin)))
    }

    fn derive(&self, id: &WorkspaceId, method: Method, handle: &[u8], pin: &str) -> Result<Key> {
        if method == Method::SecurityKey {
            return fido::unlock(handle, pin);
        }
        let output = secret_tool("lookup", id, handle)
            .stdout(Stdio::piped())
            .output()
            .context(UNAVAILABLE)?;
        let encoded = Zeroizing::new(output.stdout);
        ensure!(output.status.success(), UNAVAILABLE);
        let mut pepper = Key::default();
        ensure!(
            B64.decode_slice(encoded.trim_ascii_end(), &mut pepper[..]) == Ok(32),
            UNAVAILABLE
        );
        Ok(pin_key(id, &pepper, pin))
    }

    fn clear_pin(&self, id: &WorkspaceId, handle: &[u8]) -> Result<()> {
        let status = secret_tool("clear", id, handle)
            .status()
            .context(UNAVAILABLE)?;
        ensure!(status.success(), UNAVAILABLE);
        Ok(())
    }
}

pub(crate) fn enable(
    dir: &Path,
    id: &WorkspaceId,
    key: &Key,
    method: Method,
    pin: &str,
) -> Result<()> {
    install(&Desktop, dir, id, key, method, pin)
}

fn install(
    device: &impl Device,
    dir: &Path,
    id: &WorkspaceId,
    key: &Key,
    method: Method,
    pin: &str,
) -> Result<()> {
    ensure!(method != Method::Pin || valid_pin(pin), BAD_PIN);
    let path = location(dir, id, method);
    let folder = lock(&path, true)?;
    let previous = Slot::read(&path, method).ok();
    let (handle, wrapping) = device.enroll(id, method, pin)?;
    let result =
        Slot::seal(id, method, handle.clone(), &wrapping, key).and_then(|slot| slot.write(&path));
    if result.is_err() && method == Method::Pin {
        let _ = device.clear_pin(id, &handle);
    }
    result.context(STORAGE)?;
    folder.0.sync_all().context(STORAGE)?;
    if method == Method::Pin
        && let Some(old) = previous
    {
        device
            .clear_pin(id, &old.handle)
            .context("The new PIN is active, but the old device secret could not be cleared.")?;
    }
    Ok(())
}

pub(crate) fn unlock(dir: &Path, id: &WorkspaceId, method: Method, pin: &str) -> Result<Key> {
    attempt(
        &Desktop,
        dir,
        id,
        method,
        pin,
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )
}

fn attempt(
    device: &impl Device,
    dir: &Path,
    id: &WorkspaceId,
    method: Method,
    pin: &str,
    now: u64,
) -> Result<Key> {
    ensure!(method != Method::Pin || valid_pin(pin), BAD_PIN);
    let path = location(dir, id, method);
    let folder = lock(&path, false)?;
    let mut slot = Slot::read(&path, method)?;
    if method == Method::Pin && slot.retry_at > now {
        bail!(
            "Too many attempts. Retry in {} seconds or use the workspace password.",
            slot.retry_at - now
        );
    }
    let wrapping = device.derive(id, method, &slot.handle, pin)?;
    let key = slot.open(id, method, &wrapping);
    if method == Method::SecurityKey {
        return key.context("This security key could not unlock the workspace.");
    }
    if key.is_none() {
        slot.failures = slot.failures.saturating_add(1);
        if slot.failures >= 3 {
            let delay = (5u64 << (slot.failures - 3).min(6)).min(300);
            slot.retry_at = now.saturating_add(delay);
        }
    } else if slot.failures == 0 {
        return key.context(INVALID);
    } else {
        slot.failures = 0;
        slot.retry_at = 0;
    }
    slot.write(&path).context(STORAGE)?;
    folder.0.sync_all().context(STORAGE)?;
    key.context("Incorrect PIN or damaged quick unlock settings.")
}

pub(crate) fn remove(dir: &Path, id: &WorkspaceId, method: Method) -> Result<()> {
    forget(&Desktop, dir, id, method)
}

fn forget(device: &impl Device, dir: &Path, id: &WorkspaceId, method: Method) -> Result<()> {
    let path = location(dir, id, method);
    match path.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
        Ok(meta) => ensure!(meta.is_file(), INVALID),
    }
    let folder = lock(&path, false)?;
    let old = Slot::read(&path, method).ok();
    fs::remove_file(&path).context(STORAGE)?;
    folder.0.sync_all().context(STORAGE)?;
    if method == Method::Pin
        && let Some(slot) = old
    {
        device
            .clear_pin(id, &slot.handle)
            .context("PIN disabled, but the old device secret could not be cleared.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Method::{Pin, SecurityKey};
    use std::cell::Cell;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    // Synthetic wrapping keys keep the retry policy tests fast. The production
    // KDF and Secret Service encoding are tested independently below.
    #[derive(Default)]
    struct Mock {
        generation: Cell<u8>,
        missing: Cell<bool>,
        revoked: Cell<u8>,
        attempts: Cell<usize>,
    }
    impl Device for Mock {
        fn enroll(&self, id: &WorkspaceId, method: Method, pin: &str) -> Result<(Vec<u8>, Key)> {
            let n = self.generation.get() + 1;
            self.generation.set(n);
            let handle = vec![n; 16];
            let key = self.derive(id, method, &handle, pin)?;
            Ok((handle, key))
        }
        fn derive(&self, _: &WorkspaceId, method: Method, handle: &[u8], pin: &str) -> Result<Key> {
            self.attempts.set(self.attempts.get() + 1);
            ensure!(!self.missing.get(), "Missing device");
            let mut key = Key::default();
            key[0] = handle[0];
            key[1] = u8::from(method == Pin);
            key[2..2 + pin.len()].copy_from_slice(pin.as_bytes());
            Ok(key)
        }
        fn clear_pin(&self, _: &WorkspaceId, handle: &[u8]) -> Result<()> {
            self.revoked.set(handle[0]);
            Ok(())
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_pin_round_trip_requires_the_dpapi_secret() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let id = [9; 16];
        let key = Key::new([7; 32]);
        enable(dir, &id, &key, Pin, "012345")?;
        let slot = Slot::read(&location(dir, &id, Pin), Pin)?;
        let name = pin_slot(&id, &slot.handle);
        assert!(secrets::get(&name)?.is_some());
        assert!(unlock(dir, &id, Pin, "012346").is_err());
        assert_eq!(unlock(dir, &id, Pin, "012345")?, key);
        secrets::set(&name, None)?;
        assert!(unlock(dir, &id, Pin, "012345").is_err());
        remove(dir, &id, Pin)?;
        assert!(!status(dir, &id).pin);
        Ok(())
    }

    #[test]
    fn local_pin_uses_both_the_keyring_secret_and_ascii_digits() {
        for good in ["000000", "012345"] {
            assert!(valid_pin(good));
        }
        for bad in [
            "",
            "012",
            "0000",
            "12345",
            "1234567",
            "12a456",
            "12 456",
            "１２３４５６",
            "12345\n",
        ] {
            assert!(!valid_pin(bad));
        }
        let pepper = Zeroizing::new([252; 32]);
        let encoded = B64.encode(&pepper[..]);
        let mut decoded = Key::default();
        assert_eq!(
            B64.decode_slice(encoded.as_bytes(), &mut decoded[..]),
            Ok(32)
        );
        assert_eq!(decoded, pepper);
        let id = [5; 16];
        let key = pin_key(&id, &pepper, "012345");
        assert_ne!(key, pin_key(&id, &pepper, "012346"));
        assert_ne!(key, pin_key(&id, &Key::default(), "012345"));
    }

    #[test]
    fn lock_is_exclusive_and_releases_even_if_a_child_inherited_a_descriptor() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = location(tmp.path(), &[7; 16], Pin);
        let first = lock(&path, true)?;
        let inherited = first.0.try_clone()?;
        assert!(lock(&path, false).is_err());
        drop(first);
        let _second = lock(&path, false)?;
        drop(inherited);
        Ok(())
    }

    #[test]
    fn old_short_pin_requires_replacement_and_never_attempts_a_keyring_lookup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let id = [3; 16];
        let key = Key::new([5; 32]);
        let device = Mock::default();
        let path = location(dir.path(), &id, Pin);
        fs::create_dir_all(path.parent().unwrap())?;
        let (handle, wrapping) = device.enroll(&id, Pin, "0012")?;
        Slot::seal(&id, Pin, handle, &wrapping, &key)?.write(&path)?;
        let attempts = device.attempts.get();
        assert!(status(dir.path(), &id).pin);
        assert!(attempt(&device, dir.path(), &id, Pin, "0012", 0).is_err());
        assert!(install(&device, dir.path(), &id, &key, Pin, "0012").is_err());
        assert_eq!(device.attempts.get(), attempts);
        assert_eq!(Slot::read(&path, Pin)?.failures, 0);
        install(&device, dir.path(), &id, &key, Pin, "001234")?;
        assert_eq!(device.revoked.get(), 1);
        assert_eq!(attempt(&device, dir.path(), &id, Pin, "001234", 0)?, key);
        Ok(())
    }

    #[test]
    fn slots_coexist_rotate_and_can_be_disabled_independently() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let id = [12; 16];
        let key = Zeroizing::new([12; 32]);
        let device = Mock::default();
        assert_eq!(status(dir, &id), Status::default());
        assert!(install(&device, dir, &id, &key, Pin, "12345").is_err());
        assert_eq!(device.generation.get(), 0);
        install(&device, dir, &id, &key, Pin, "000000")?;
        install(&device, dir, &id, &key, SecurityKey, "")?;
        assert!(status(dir, &id).pin);
        assert_eq!(status(dir, &id).security_key, cfg!(target_os = "linux"));
        #[cfg(unix)]
        assert_eq!(
            location(dir, &id, Pin).metadata()?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(attempt(&device, dir, &id, Pin, "000000", 0)?, key);
        assert_eq!(attempt(&device, dir, &id, SecurityKey, "", 0)?, key);
        device.missing.set(true);
        assert!(attempt(&device, dir, &id, Pin, "000000", 0).is_err());
        assert!(attempt(&device, dir, &id, SecurityKey, "", 0).is_err());
        assert!(install(&device, dir, &id, &key, Pin, "012345").is_err());
        device.missing.set(false);
        assert_eq!(attempt(&device, dir, &id, Pin, "000000", 0)?, key);
        install(&device, dir, &id, &key, Pin, "012345")?;
        assert_eq!(device.revoked.get(), 1);
        assert!(attempt(&device, dir, &id, Pin, "000000", 0).is_err());
        assert_eq!(attempt(&device, dir, &id, Pin, "012345", 0)?, key);
        forget(&device, dir, &id, Pin)?;
        forget(&device, dir, &id, Pin)?;
        assert!(!status(dir, &id).pin);
        assert_eq!(attempt(&device, dir, &id, SecurityKey, "", 0)?, key);
        forget(&device, dir, &id, SecurityKey)?;
        assert_eq!(status(dir, &id), Status::default());
        Ok(())
    }

    #[test]
    fn retry_delay_survives_reopen_does_not_block_fido_and_resets_on_success() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let id = [9; 16];
        let key = Zeroizing::new([67; 32]);
        let device = Mock::default();
        install(&device, dir, &id, &key, Pin, "111111")?;
        install(&device, dir, &id, &key, SecurityKey, "")?;
        for _ in 0..3 {
            assert!(attempt(&device, dir, &id, Pin, "112233", 50).is_err());
        }
        let count = device.attempts.get();
        assert!(attempt(&device, dir, &id, Pin, "111111", 54).is_err());
        assert_eq!(device.attempts.get(), count);
        assert_eq!(attempt(&device, dir, &id, SecurityKey, "", 54)?, key);
        assert_eq!(attempt(&device, dir, &id, Pin, "111111", 55)?, key);
        let slot = Slot::read(&location(dir, &id, Pin), Pin)?;
        assert_eq!((slot.failures, slot.retry_at), (0, 0));
        Ok(())
    }

    #[test]
    fn ciphertext_is_bound_to_the_workspace_method_and_credential() -> Result<()> {
        let key = Zeroizing::new([73; 32]);
        let wrap = Zeroizing::new([67; 32]);
        let mut slot = Slot::seal(&[4; 16], SecurityKey, vec![34; 42], &wrap, &key)?;
        assert_ne!(slot.sealed[..32], key[..]);
        assert!(slot.open(&[4; 16], Pin, &wrap).is_none());
        assert!(slot.open(&[5; 16], SecurityKey, &wrap).is_none());
        assert!(slot.open(&[4; 16], SecurityKey, &Key::default()).is_none());
        slot.handle[0] ^= 1;
        assert!(slot.open(&[4; 16], SecurityKey, &wrap).is_none());
        slot.handle[0] ^= 1;
        slot.sealed[1] ^= 1;
        assert!(slot.open(&[4; 16], SecurityKey, &wrap).is_none());
        Ok(())
    }

    #[test]
    fn invalid_configuration_never_launches_a_lookup() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let id = [1; 16];
        let device = Mock::default();
        let path = location(dir, &id, Pin);
        fs::create_dir_all(path.parent().unwrap())?;
        let other = dir.join("other");
        fs::write(&other, "unrelated")?;
        #[cfg(unix)]
        symlink(&other, &path)?;
        // Making a symlink may require Windows Developer Mode.
        #[cfg(windows)]
        fs::create_dir(&path)?;
        assert!(attempt(&device, dir, &id, Pin, "123456", 0).is_err());
        assert!(forget(&device, dir, &id, Pin).is_err());
        assert!(install(&device, &other, &id, &Key::default(), Pin, "123456").is_err());
        assert_eq!(fs::read_to_string(other)?, "unrelated");
        assert_eq!(device.attempts.get(), 0);
        Ok(())
    }
}
