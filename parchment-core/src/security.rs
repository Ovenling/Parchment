//! Standard SQLCipher 4 password derivation. Quick unlock wraps the derived
//! key for this particular salt, never the user's original password.
use anyhow::{Context, Result, ensure};
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OpenFlags, ffi};
use std::{
    fmt::Write,
    fs::File,
    io::{ErrorKind, Read},
    num::NonZeroU32,
    path::Path,
    sync::OnceLock,
};
use zeroize::Zeroizing;

pub type Key = Zeroizing<[u8; 32]>;
pub type WorkspaceId = [u8; 16];
pub type Credentials = (Key, WorkspaceId);
const ITERATIONS: NonZeroU32 = NonZeroU32::new(256_000).unwrap();

pub fn initialize() -> Result<()> {
    // Wait for the codec's extra init hook before another thread opens a
    // connection (including in-memory FTS databases).
    static INIT: OnceLock<i32> = OnceLock::new();
    // SAFETY: SQLite initialization takes no arguments or borrowed state.
    let rc = INIT.get_or_init(|| unsafe { ffi::sqlite3_initialize() });
    ensure!(
        *rc == ffi::SQLITE_OK,
        "SQLCipher initialization failed ({rc})"
    );
    Ok(())
}

/// A new, empty file has no salt. Never create or alter a file to probe it.
pub fn encrypted_id(path: &Path) -> Result<Option<WorkspaceId>> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Choose a workspace file.");
    if meta.len() == 0 {
        return Ok(None);
    }
    let mut id = [0; 16];
    file.read_exact(&mut id)
        .context("Incomplete workspace header")?;
    if &id == b"SQLite format 3\0" {
        return Ok(None);
    }
    ensure!(
        meta.len() >= 4096 && meta.len() % 4096 == 0,
        "This file is not a complete Parchment workspace."
    );
    Ok(Some(id))
}

pub fn derive(password: &str, id: &WorkspaceId) -> Result<Key> {
    ensure!(!password.is_empty(), "Enter the workspace password.");
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA512,
        ITERATIONS,
        id,
        password.as_bytes(),
        key.as_mut(),
    );
    Ok(key)
}

pub fn credentials(password: &str) -> Result<Credentials> {
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| anyhow::anyhow!("Could not generate a workspace salt."))?;
    Ok((derive(password, &id)?, id))
}

pub fn verify(password: &str, key: &Key, id: &WorkspaceId) -> Result<()> {
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA512,
        ITERATIONS,
        id,
        password.as_bytes(),
        key.as_ref(),
    )
    .map_err(|_| anyhow::anyhow!("Incorrect workspace password."))
}

pub(crate) fn raw_key(key: &Key, id: &WorkspaceId) -> Zeroizing<String> {
    let mut raw = Zeroizing::new(String::with_capacity(99));
    raw.push_str("x'");
    for byte in key.iter().chain(id) {
        write!(&mut *raw, "{byte:02x}").unwrap();
    }
    raw.push('\'');
    raw
}

pub(crate) fn apply_key(db: &Connection, key: &Key, id: &WorkspaceId) -> Result<()> {
    let raw = raw_key(key, id);
    // SAFETY: the connection is live and exclusively used by this thread.
    // sqlite3_key copies the explicit-length buffer during this call.
    let rc = unsafe { ffi::sqlite3_key(db.handle(), raw.as_ptr().cast(), raw.len() as i32) };
    ensure!(rc == ffi::SQLITE_OK, "Unable to set the workspace key.");
    db.execute_batch("PRAGMA temp_store=MEMORY;")?;
    Ok(())
}

/// Authenticate against the actual file in read-only mode before opening a
/// writable store. An incorrect password must never initialize a new file.
pub fn authenticate(path: &Path, key: &Key, id: &WorkspaceId) -> Result<()> {
    initialize()?;
    ensure!(
        encrypted_id(path)? == Some(*id),
        "This workspace changed. Reopen it and try again."
    );
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    apply_key(&db, key, id)?;
    let _: i64 = db
        .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
        .map_err(|_| {
            anyhow::anyhow!("Couldn’t unlock this workspace. Check your credentials and the file.")
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_opens_standard_sqlcipher_and_incorrect_key_leaves_file_unchanged() -> Result<()> {
        initialize()?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("key test.sqlite3");
        assert_eq!(encrypted_id(&path)?, None);
        assert!(!path.exists());
        let password = "🔐 don’t trim this phrase  ";
        let db = Connection::open(&path)?;
        // Independent compatibility check using SQLCipher's own password KDF.
        db.pragma_update(None, "key", password)?;
        db.execute_batch("CREATE TABLE secret(x); INSERT INTO secret VALUES (1);")?;
        drop(db);
        let contents = std::fs::read(&path)?;
        let id = encrypted_id(&path)?.unwrap();
        let key = derive(password, &id)?;
        authenticate(&path, &key, &id)?;
        assert!(authenticate(&path, &Zeroizing::new([0; 32]), &id).is_err());
        assert_eq!(std::fs::read(&path)?, contents);
        assert!(verify(password.trim(), &key, &id).is_err());
        verify(password, &key, &id)?;
        Ok(())
    }
}
