//! Sign in with ChatGPT for a personal local app. The registration belongs
//! to this installation. The device protects the account and tokens.
//! https://developers.openai.com/siwc/token-sharing-open-source/sign-in
use super::super::secrets;
use super::*;
use anyhow::anyhow;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
use zeroize::Zeroize;

mod oauth;
mod responses;
pub(in crate::app::ai) use responses::models;
pub(super) use responses::{complete, prepare};

const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const USAGE: &str = "chatgpt.tokens.use.direct";
const RECONNECT: &str = "Reconnect your ChatGPT account in AI settings.";

#[derive(Serialize, Deserialize)]
struct Registration {
    host: String,
    client: Option<String>,
    // Keep the binding on logout without storing the email or subject here.
    identity_hash: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Session {
    client: String,
    subject: String,
    email: Option<String>,
    scope: String,
    access: String,
    refresh: Option<String>,
    identity: String,
    expires_at: i64,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.access.zeroize();
        self.refresh.zeroize();
        self.identity.zeroize();
    }
}

impl Session {
    fn sharing(&self) -> bool {
        self.scope.split_ascii_whitespace().any(|s| s == USAGE)
    }

    fn save(&self) -> Result<()> {
        let encoded = Zeroizing::new(serde_json::to_string(self)?);
        secrets::set("chatgpt", Some(&encoded))
    }
}

struct Profile {
    registration: Registration,
    path: PathBuf,
    // A rotating refresh token must never be reused by a second workspace
    // window. Keep this lock for the exchange and replacement, not inference.
    _lock: File,
}

impl Profile {
    fn open() -> Result<Self> {
        let path = parchment_sync::paths::state_dir()
            .context("No local state directory")?
            .join("chatgpt-registration.json");
        let root = path.parent().context("Missing registration directory")?;
        fs::create_dir_all(root)?;
        let mut options = File::options();
        #[cfg(unix)]
        options.mode(0o600);
        let lock = options
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        const BUSY: &str = "ChatGPT sign-in is busy in another window. Try again shortly.";
        #[cfg(windows)]
        lock.try_lock().context(BUSY)?;
        #[cfg(unix)]
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context(BUSY)?;
        let registration = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("Invalid ChatGPT registration.")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Registration {
                host: uuid::Uuid::new_v4().urn().to_string(),
                client: None,
                identity_hash: None,
            },
            Err(e) => return Err(e.into()),
        };
        let profile = Self {
            registration,
            path,
            _lock: lock,
        };
        if !profile.path.exists() {
            profile.save()?;
        }
        Ok(profile)
    }

    fn save(&self) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        file.write_all(&serde_json::to_vec(&self.registration)?)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        Ok(())
    }

    fn load(&self) -> Result<Option<Session>> {
        let Some(client) = self.registration.client.as_ref() else {
            return Ok(None);
        };
        let Some(encoded) = secrets::get("chatgpt")? else {
            return Ok(None);
        };
        let session: Session = serde_json::from_str(&encoded).map_err(|_| anyhow!(RECONNECT))?;
        ensure!(
            &session.client == client
                && self.registration.identity_hash.as_ref()
                    == Some(&identity_hash(&session.subject)),
            RECONNECT
        );
        Ok(Some(session))
    }
}

fn identity_hash(sub: &str) -> String {
    B64.encode(Sha256::digest(sub.as_bytes()))
}

fn http(timeout: Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build(),
    )
}

pub(in crate::app::ai) fn account() -> Result<(Option<String>, bool)> {
    let Some(session) = Profile::open()?.load()? else {
        return Ok((None, false));
    };
    let sharing = session.sharing()
        && (session.refresh.is_some() || session.expires_at > Utc::now().timestamp());
    let label = session
        .email
        .clone()
        .unwrap_or_else(|| "ChatGPT account".into());
    Ok((Some(label), sharing))
}

pub(in crate::app::ai) fn check_connection() -> Result<()> {
    oauth::verification_keys().map(drop)
}

pub(in crate::app::ai) fn login(
    cancel: &AtomicBool,
    browser_returned: impl FnOnce() -> Result<()>,
) -> Result<()> {
    check(cancel)?;
    let mut profile = Profile::open()?;
    let old = profile.load()?;
    let callback = oauth::authorize(&profile.registration, old.as_ref(), cancel)?;
    // Registration succeeds independently of a possibly short-lived code.
    profile.registration.client = Some(callback.client.clone());
    profile.save()?;
    browser_returned()?;
    check(cancel)?;
    // Resolve and contact the issuer before spending the one-time code.
    // These are the same public keys required to verify this login.
    let keys = oauth::verification_keys()?;
    check(cancel)?;
    let tokens = oauth::request(&[
        ("grant_type", "authorization_code"),
        ("client_id", &callback.client),
        ("code", &callback.code),
        ("redirect_uri", &callback.redirect),
        ("code_verifier", &callback.verifier),
        ("resource", RESOURCE),
    ])?;
    let session = oauth::verify(
        tokens,
        oauth::Grant::Login {
            callback: &callback,
            keys,
        },
    )?;
    let hash = identity_hash(&session.subject);
    ensure!(
        profile
            .registration
            .identity_hash
            .as_ref()
            .is_none_or(|v| v == &hash),
        "This registration belongs to another ChatGPT account."
    );
    check(cancel)?;
    profile.registration.identity_hash = Some(hash);
    profile.save()?;
    session.save()
}

pub(in crate::app::ai) fn logout() -> Result<()> {
    let profile = Profile::open()?;
    let Some(session) = profile.load()? else {
        return Ok(());
    };
    let confirmed = session
        .refresh
        .as_ref()
        .is_none_or(|token| oauth::revoke(token, &session.client));
    secrets::set("chatgpt", None)?;
    ensure!(
        confirmed,
        "Signed out locally. Couldn’t confirm remote sign-out. Disconnect Parchment in ChatGPT settings."
    );
    Ok(())
}

fn session() -> Result<Session> {
    let profile = Profile::open()?;
    let current = profile.load()?.context(RECONNECT)?;
    ensure!(
        current.sharing(),
        "Enable ChatGPT plan usage when signing in."
    );
    if current.expires_at > Utc::now().timestamp() + 90 {
        return Ok(current);
    }
    let refresh = current.refresh.as_deref().context(RECONNECT)?;
    let tokens = oauth::request(&[
        ("grant_type", "refresh_token"),
        ("client_id", &current.client),
        ("refresh_token", refresh),
        ("resource", RESOURCE),
    ])?;
    let updated = oauth::verify(tokens, oauth::Grant::Refresh(&current))?;
    updated.save()?;
    ensure!(
        updated.sharing(),
        "ChatGPT plan use has been disabled. Reconnect from AI settings."
    );
    Ok(updated)
}
