//! Windows protects credentials for the current user. A slot's name is
//! authenticated as additional DPAPI entropy, so blobs cannot be swapped
//! between API endpoints, ChatGPT, and different PIN enrollments.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

const LIMIT: u64 = 2 * 1024 * 1024;

fn path(name: &str) -> Result<PathBuf> {
    #[cfg(not(test))]
    let root = parchment_sync::paths::state_dir().context("No local Windows state directory.")?;
    // Never read or replace the signed-in user's credentials in tests.
    #[cfg(test)]
    let root = {
        thread_local! {
            static TEMP: tempfile::TempDir = tempfile::tempdir().unwrap();
        }
        TEMP.with(|dir| dir.path().to_owned())
    };
    Ok(root
        .join("credentials")
        .join(format!("{:x}.dpapi", Sha256::digest(name.as_bytes()))))
}

fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

fn crypt(name: &str, data: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    let scope = format!("ing.ovenl.parchment/secret/v1/{name}");
    let entropy = blob(scope.as_bytes())?;
    let input = blob(data)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: Both borrowed input buffers outlive the synchronous operation.
    // DPAPI reads them only and allocates the output with LocalAlloc.
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if success == 0 {
        return Err(io::Error::last_os_error())
            .context("Windows could not access this credential.");
    }
    ensure!(!output.pbData.is_null(), "Windows returned no credential.");
    // SAFETY: On success the output is owned by this call, with cbData bytes.
    // Clear the OS allocation before releasing it, even on decryption.
    let bytes = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
    let result = Zeroizing::new(bytes.to_vec());
    bytes.zeroize();
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(result)
}

pub(crate) fn set(name: &str, value: Option<&str>) -> Result<()> {
    store(&path(name)?, name, value)
}

fn store(path: &Path, name: &str, value: Option<&str>) -> Result<()> {
    let Some(value) = value else {
        return match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result.map_err(Into::into),
        };
    };
    let encoded = crypt(name, value.as_bytes(), true)?;
    ensure!(encoded.len() as u64 <= LIMIT, "Credential is too large.");
    let dir = path.parent().context("Missing credential directory")?;
    fs::create_dir_all(dir)?;
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !meta.is_symlink(),
        "Invalid credential directory."
    );
    crate::storage::restrict_directory(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&encoded)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub(crate) fn get(name: &str) -> Result<Option<Zeroizing<String>>> {
    load(&path(name)?, name)
}

fn load(path: &Path, name: &str) -> Result<Option<Zeroizing<String>>> {
    let file = match fs::File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let mut encrypted = vec![];
    file.take(LIMIT + 1).read_to_end(&mut encrypted)?;
    ensure!(
        (1..=LIMIT).contains(&(encrypted.len() as u64)),
        "Invalid saved credential."
    );
    let clear = crypt(name, &encrypted, false)?;
    Ok(Some(Zeroizing::new(
        std::str::from_utf8(&clear)?.to_owned(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_credentials_are_bound_to_the_slot_and_can_be_replaced_and_removed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.dpapi");
        let name = "test-slot";
        let secret = "sensitive 🔑 input";
        store(&path, name, Some(secret))?;
        assert!(
            !fs::read(&path)?
                .windows(secret.len())
                .any(|b| b == secret.as_bytes())
        );
        assert_eq!(load(&path, name)?.unwrap().as_str(), secret);
        assert!(load(&path, "other-slot").is_err());
        store(&path, name, Some("replacement"))?;
        assert_eq!(load(&path, name)?.unwrap().as_str(), "replacement");
        store(&path, name, None)?;
        store(&path, name, None)?;
        assert!(load(&path, name)?.is_none());
        Ok(())
    }
}
