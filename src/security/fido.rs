//! Parchment FIDO2 quick unlock. The credential ID is public. A fresh signed
//! assertion with the hmac-secret extension is required to recover the secret.
//! All device calls are blocking and belong on the security worker thread.
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr, slice,
};

use anyhow::{Result, bail, ensure};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

type Secret = Zeroizing<[u8; 32]>;

// Private, non-WebAuthn RP identifier. Version 1 fixes the RP and ES256
// algorithm. The random user handle used at creation is never needed again
// because unlock always provides the exact credential ID in the allow list.
const RP: &CStr = c"parchment:ing.ovenl.parchment";
const VERSION: u8 = 1;
const MAX_ID: usize = 1024;
const SALT: usize = 32;
const ES256_KEY: usize = 64; // libfido2's uncompressed X || Y, without 0x04
const PREFIX: usize = 2 + SALT + ES256_KEY;

struct Handle<'a> {
    pinned: bool,
    salt: &'a [u8],
    public_key: &'a [u8],
    id: &'a [u8],
}

impl<'a> Handle<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            (PREFIX + 1..=PREFIX + MAX_ID).contains(&bytes.len())
                && bytes[0] == VERSION
                && bytes[1] <= 1,
            "Invalid security key registration. Use the workspace password."
        );
        Ok(Self {
            pinned: bytes[1] == 1,
            salt: &bytes[2..2 + SALT],
            public_key: &bytes[2 + SALT..PREFIX],
            id: &bytes[PREFIX..],
        })
    }

    fn encode(&self) -> Vec<u8> {
        [
            &[VERSION, u8::from(self.pinned)][..],
            self.salt,
            self.public_key,
            self.id,
        ]
        .concat()
    }
}

pub(super) fn needs_pin(handle: &[u8]) -> bool {
    Handle::parse(handle).is_ok_and(|h| h.pinned)
}

fn random() -> Result<[u8; 32]> {
    let mut data = [0; 32];
    SystemRandom::new()
        .fill(&mut data)
        .map_err(|_| anyhow::anyhow!("Randomness unavailable"))?;
    Ok(data)
}

struct DevicePin(Zeroizing<Vec<u8>>);

impl DevicePin {
    fn new(pin: &str) -> Result<Self> {
        ensure!(
            pin.len() <= 63 && !pin.contains('\0'),
            "Invalid FIDO2 PIN format."
        );
        let mut bytes = Zeroizing::new(Vec::with_capacity(pin.len() + 1));
        bytes.extend_from_slice(pin.as_bytes());
        bytes.push(0);
        Ok(Self(bytes))
    }

    fn supplied(&self) -> bool {
        self.0.len() > 1
    }

    fn for_unlock(handle: &Handle<'_>, pin: &str) -> Result<Self> {
        // HMAC secrets differ depending on whether user verification occurred.
        let pin = Self::new(pin)?;
        ensure!(
            !handle.pinned || pin.supplied(),
            "Enter the FIDO2 PIN for your security key."
        );
        ensure!(
            handle.pinned || !pin.supplied(),
            "This security key was enrolled without a PIN."
        );
        Ok(pin)
    }

    fn ptr(&self) -> *const c_char {
        if self.supplied() {
            self.0.as_ptr().cast()
        } else {
            ptr::null()
        }
    }
}

pub(super) fn enroll(pin: &str) -> Result<(Vec<u8>, Secret)> {
    let pin = DevicePin::new(pin)?;
    let device = Device::connect()?;
    let handle = device.register(&pin)?;
    // Confirm that the device can actually derive this secret before
    // replacing an existing registration. This may need a second touch.
    let secret = device.derive(&Handle::parse(&handle)?, &pin)?;
    Ok((handle, secret))
}

pub(super) fn unlock(handle: &[u8], pin: &str) -> Result<Secret> {
    let handle = Handle::parse(handle)?;
    let pin = DevicePin::for_unlock(&handle, pin)?;
    Device::connect()?.derive(&handle, &pin)
}

fn check(code: c_int) -> Result<()> {
    // libfido2 fido/err.h. Never automatically retry a submitted PIN.
    let message = match code {
        0 => return Ok(()),
        0x2d | 0x27 => "Security key request cancelled.",
        0x05 | 0x2f | 0x3a | -2 => "The key timed out or disconnected. Touch it when it flashes.",
        0x31 => "Incorrect FIDO2 PIN. Repeated mistakes can block your security key.",
        0x32 | 0x3c => "Security key blocked. Use the workspace password.",
        0x34 => "Unplug and reconnect your security key before trying its PIN again.",
        0x36 => "Enter your security key’s FIDO2 PIN.",
        0x35 => "The security key has no FIDO2 PIN. Leave its PIN field blank.",
        0x22 | 0x2e | -6 => "This security key does not match the enrolled key.",
        0x16 | 0x26 | 0x2b => "This key must support FIDO2 with hmac-secret and ES256.",
        _ => {
            bail!("Security key operation failed (FIDO2 code {code}). Use the workspace password.")
        }
    };
    bail!(message)
}

// Keep ownership and all FFI here. The opaque object types are never
// dereferenced by Rust and each is released by its matching libfido2 routine.
const DEVICES: usize = 2; // enough to detect ambiguity
const TIMEOUT_MS: c_int = 30_000;
const FIDO_DISABLE_U2F_FALLBACK: c_int = 0x02;
const HMAC_SECRET: c_int = 0x01;
const ES256: c_int = -7;
const OPT_FALSE: c_int = 1;
const OPT_TRUE: c_int = 2;

struct Device(*mut Dev);
struct Devices(*mut Info);
struct Credential(*mut Cred);
struct Assertion(*mut Assert);
struct PublicKey(*mut Es256);

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: only constructed after successful open. The Drop guard
        // exclusively owns this open handle.
        unsafe {
            fido_dev_close(self.0);
            fido_dev_free(&mut self.0);
        }
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: this is the original pointer and allocation count.
        unsafe { fido_dev_info_free(&mut self.0, DEVICES) }
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        // SAFETY: uniquely owned result of fido_cred_new, possibly NULL.
        unsafe { fido_cred_free(&mut self.0) }
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        // SAFETY: uniquely owned result of fido_assert_new, possibly NULL.
        unsafe { fido_assert_free(&mut self.0) }
    }
}

impl Drop for PublicKey {
    fn drop(&mut self) {
        // SAFETY: uniquely owned result of es256_pk_new, possibly NULL.
        unsafe { es256_pk_free(&mut self.0) }
    }
}

impl Device {
    fn connect() -> Result<Self> {
        // SAFETY: manifest writes up to DEVICES entries. The constructor
        // copies the selected entry and the list remains live through open.
        unsafe {
            fido_init(FIDO_DISABLE_U2F_FALLBACK);
            let devices = Devices(fido_dev_info_new(DEVICES));
            ensure!(
                !devices.0.is_null(),
                "Cannot allocate the security key list."
            );
            let mut count = 0;
            check(fido_dev_info_manifest(devices.0, DEVICES, &mut count))?;
            ensure!(
                count != 0,
                "Connect a FIDO2 security key and check USB permissions."
            );
            ensure!(
                count == 1,
                "Please connect only the security key you want to use."
            );
            let mut raw = fido_dev_new_with_info(devices.0);
            ensure!(!raw.is_null(), "Cannot allocate the security key handle.");
            if let Err(err) = check(fido_dev_set_timeout(raw, TIMEOUT_MS))
                .and_then(|_| check(fido_dev_open_with_info(raw)))
            {
                fido_dev_free(&mut raw);
                return Err(err);
            }
            let device = Self(raw);
            ensure!(
                fido_dev_is_fido2(raw),
                "Use a FIDO2 key with hmac-secret support."
            );
            Ok(device)
        }
    }

    fn register(&self, pin: &DevicePin) -> Result<Vec<u8>> {
        let challenge = random()?;
        let user = random()?;
        let salt = random()?;
        // SAFETY: all inputs are live for the call and setters copy their
        // data. The returned ID and key are copied before dropping cred.
        unsafe {
            let cred = Credential(fido_cred_new());
            let c = cred.0;
            ensure!(!c.is_null(), "Cannot allocate the security key credential.");
            check(fido_cred_set_type(c, ES256))?;
            check(fido_cred_set_clientdata_hash(
                c,
                challenge.as_ptr(),
                challenge.len(),
            ))?;
            check(fido_cred_set_rp(c, RP.as_ptr(), c"Parchment".as_ptr()))?;
            check(fido_cred_set_user(
                c,
                user.as_ptr(),
                user.len(),
                c"Parchment".as_ptr(),
                c"Parchment".as_ptr(),
                ptr::null(),
            ))?;
            check(fido_cred_set_rk(c, OPT_FALSE))?;
            check(fido_cred_set_extensions(c, HMAC_SECRET))?;
            check(fido_dev_make_cred(self.0, c, pin.ptr()))?;
            let len = fido_cred_id_len(c);
            let id = fido_cred_id_ptr(c);
            let key = fido_cred_pubkey_ptr(c);
            ensure!(
                (1..=MAX_ID).contains(&len)
                    && !id.is_null()
                    && !key.is_null()
                    && fido_cred_pubkey_len(c) == ES256_KEY,
                "Invalid FIDO2 credential."
            );
            Ok(Handle {
                pinned: pin.supplied(),
                salt: &salt,
                public_key: slice::from_raw_parts(key, ES256_KEY),
                id: slice::from_raw_parts(id, len),
            }
            .encode())
        }
    }

    fn derive(&self, handle: &Handle<'_>, pin: &DevicePin) -> Result<Secret> {
        let (assertion, key) = Assertion::request(handle, &random()?)?;
        // SAFETY: the device, assertion, key and PIN are alive. The extension
        // pointer belongs to the assertion and is copied before we free it.
        unsafe {
            let a = assertion.0;
            check(fido_dev_get_assert(self.0, a, pin.ptr()))?;
            assertion.verify(&key)?;
            let bytes = fido_assert_hmac_secret_ptr(a, 0);
            ensure!(
                !bytes.is_null() && fido_assert_hmac_secret_len(a, 0) == 32,
                "Security key did not return a FIDO2 hmac-secret."
            );
            let mut secret = Zeroizing::new([0; 32]);
            secret.copy_from_slice(slice::from_raw_parts(bytes, 32));
            Ok(secret)
        }
    }
}

impl Assertion {
    fn request(handle: &Handle<'_>, challenge: &[u8; 32]) -> Result<(Self, PublicKey)> {
        // SAFETY: all buffers live through the calls. The library copies each
        // input into the corresponding owned assertion or public key.
        unsafe {
            let key = PublicKey(es256_pk_new());
            ensure!(!key.0.is_null(), "Cannot allocate the verification key.");
            check(es256_pk_from_ptr(
                key.0,
                handle.public_key.as_ptr().cast(),
                handle.public_key.len(),
            ))?;
            let assertion = Assertion(fido_assert_new());
            let a = assertion.0;
            ensure!(!a.is_null(), "Cannot allocate the security key request.");
            check(fido_assert_set_clientdata_hash(
                a,
                challenge.as_ptr(),
                challenge.len(),
            ))?;
            check(fido_assert_set_rp(a, RP.as_ptr()))?;
            check(fido_assert_set_up(a, OPT_TRUE))?;
            if handle.pinned {
                check(fido_assert_set_uv(a, OPT_TRUE))?;
            }
            check(fido_assert_allow_cred(
                a,
                handle.id.as_ptr(),
                handle.id.len(),
            ))?;
            check(fido_assert_set_extensions(a, HMAC_SECRET))?;
            check(fido_assert_set_hmac_salt(
                a,
                handle.salt.as_ptr(),
                handle.salt.len(),
            ))?;
            Ok((assertion, key))
        }
    }

    fn verify(&self, key: &PublicKey) -> Result<()> {
        // SAFETY: both objects are initialized and we check the count before
        // requesting index zero. Verify the signed challenge, RP hash,
        // extension and presence/verification flags against the enrolled key.
        unsafe {
            ensure!(
                fido_assert_count(self.0) == 1,
                "Unexpected number of FIDO2 responses."
            );
            check(fido_assert_verify(self.0, 0, ES256, key.0.cast()))
        }
    }
}

enum Info {}
enum Dev {}
enum Cred {}
enum Assert {}
enum Es256 {}

#[link(name = "fido2")]
unsafe extern "C" {
    fn fido_init(flags: c_int);
    fn fido_dev_info_new(size: usize) -> *mut Info;
    fn fido_dev_info_manifest(list: *mut Info, size: usize, count: *mut usize) -> c_int;
    fn fido_dev_info_free(list: *mut *mut Info, size: usize);
    fn fido_dev_new_with_info(info: *const Info) -> *mut Dev;
    fn fido_dev_set_timeout(device: *mut Dev, ms: c_int) -> c_int;
    fn fido_dev_open_with_info(device: *mut Dev) -> c_int;
    fn fido_dev_is_fido2(device: *const Dev) -> bool;
    fn fido_dev_close(device: *mut Dev) -> c_int;
    fn fido_dev_free(device: *mut *mut Dev);
    fn fido_cred_new() -> *mut Cred;
    fn fido_cred_free(cred: *mut *mut Cred);
    fn fido_cred_set_type(cred: *mut Cred, algorithm: c_int) -> c_int;
    fn fido_cred_set_clientdata_hash(cred: *mut Cred, hash: *const u8, len: usize) -> c_int;
    fn fido_cred_set_rp(cred: *mut Cred, id: *const c_char, name: *const c_char) -> c_int;
    fn fido_cred_set_user(
        cred: *mut Cred,
        user: *const u8,
        len: usize,
        name: *const c_char,
        display: *const c_char,
        icon: *const c_char,
    ) -> c_int;
    fn fido_cred_set_rk(cred: *mut Cred, rk: c_int) -> c_int;
    fn fido_cred_set_extensions(cred: *mut Cred, extensions: c_int) -> c_int;
    fn fido_dev_make_cred(device: *mut Dev, cred: *mut Cred, pin: *const c_char) -> c_int;
    fn fido_cred_id_len(cred: *const Cred) -> usize;
    fn fido_cred_id_ptr(cred: *const Cred) -> *const u8;
    fn fido_cred_pubkey_len(cred: *const Cred) -> usize;
    fn fido_cred_pubkey_ptr(cred: *const Cred) -> *const u8;
    fn fido_assert_new() -> *mut Assert;
    fn fido_assert_free(a: *mut *mut Assert);
    fn fido_assert_set_clientdata_hash(a: *mut Assert, hash: *const u8, len: usize) -> c_int;
    fn fido_assert_set_rp(a: *mut Assert, id: *const c_char) -> c_int;
    fn fido_assert_set_up(a: *mut Assert, up: c_int) -> c_int;
    fn fido_assert_set_uv(a: *mut Assert, uv: c_int) -> c_int;
    fn fido_assert_allow_cred(a: *mut Assert, id: *const u8, len: usize) -> c_int;
    fn fido_assert_set_extensions(a: *mut Assert, extensions: c_int) -> c_int;
    fn fido_assert_set_hmac_salt(a: *mut Assert, salt: *const u8, len: usize) -> c_int;
    fn fido_dev_get_assert(device: *mut Dev, a: *mut Assert, pin: *const c_char) -> c_int;
    fn fido_assert_count(a: *const Assert) -> usize;
    fn fido_assert_verify(
        a: *const Assert,
        index: usize,
        algorithm: c_int,
        key: *const c_void,
    ) -> c_int;
    fn fido_assert_hmac_secret_ptr(a: *const Assert, index: usize) -> *const u8;
    fn fido_assert_hmac_secret_len(a: *const Assert, index: usize) -> usize;
    fn es256_pk_new() -> *mut Es256;
    fn es256_pk_free(key: *mut *mut Es256);
    fn es256_pk_from_ptr(key: *mut Es256, bytes: *const c_void, len: usize) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    unsafe extern "C" {
        fn fido_assert_set_count(a: *mut Assert, count: usize) -> c_int;
        fn fido_assert_set_authdata_raw(
            a: *mut Assert,
            i: usize,
            data: *const u8,
            n: usize,
        ) -> c_int;
        fn fido_assert_set_sig(a: *mut Assert, i: usize, sig: *const u8, n: usize) -> c_int;
    }

    #[test]
    fn signed_assertion_rejects_replay_and_missing_verification() -> Result<()> {
        // Synthetic ES256 signature over authenticator data || [2; 32].
        // The fixture has UP and hmac-secret but no UV. No device discovery.
        let public_key = STANDARD.decode("QXa7seA3L3ZhaHxakmJm4MY0StUgxDc/Q+11vLe4Xns0B1VmWPBjKUHp9tPv4XpC32vQUitN4ck1Xrt+VU3eAQ==")?;
        let data = STANDARD.decode("DkLdv6TVn+Mxc5fwhyzlpoSdNVh023Csop4DXN4gLWiBAAAAAaFraG1hYy1zZWNyZXRYIFVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV")?;
        let sig = STANDARD.decode("MEUCIQDc9pvdl73fuo9BXvxoYEEnXK06oiox11Sjdeb+9FJ2vgIgIpwaA5d7jIImlCXFDZ4Dc6vE4A0ngyG75IaUj+MZhEs=")?;
        // SAFETY: initializes this thread's libfido2 state, without opening a device.
        unsafe { fido_init(FIDO_DISABLE_U2F_FALLBACK) };
        for (pinned, challenge, valid) in [(false, 2, true), (false, 3, false), (true, 2, false)] {
            let handle = Handle {
                pinned,
                salt: &[2; SALT],
                public_key: &public_key,
                id: b"0",
            };
            let (assertion, key) = Assertion::request(&handle, &[challenge; 32])?;
            // SAFETY: allocate one response slot before writing it. The
            // fixture buffers remain live throughout verification.
            unsafe {
                let a = assertion.0;
                check(fido_assert_set_count(a, 1))?;
                check(fido_assert_set_authdata_raw(
                    a,
                    0,
                    data.as_ptr(),
                    data.len(),
                ))?;
                check(fido_assert_set_sig(a, 0, sig.as_ptr(), sig.len()))?;
            }
            assert_eq!(assertion.verify(&key).is_ok(), valid);
        }
        Ok(())
    }

    #[test]
    fn registration_round_trip_and_pin_mode_are_stable() -> Result<()> {
        for pinned in [false, true] {
            let handle = Handle {
                pinned,
                salt: &[7; SALT],
                public_key: &[9; ES256_KEY],
                id: &[10, 0, 13],
            };
            let bytes = handle.encode();
            assert_eq!(needs_pin(&bytes), pinned);
            let parsed = Handle::parse(&bytes)?;
            assert_eq!(parsed.salt, handle.salt);
            assert_eq!(parsed.public_key, handle.public_key);
            assert_eq!(parsed.id, handle.id);
            // Invalid PIN modes must fail before device discovery.
            assert!(DevicePin::for_unlock(&parsed, if pinned { "" } else { "1234" }).is_err());
            assert!(DevicePin::for_unlock(&parsed, if pinned { "1234" } else { "" }).is_ok());
        }
        Ok(())
    }

    #[test]
    fn invalid_handles_and_pins_are_rejected_before_device_io() {
        let mut bytes = vec![0; PREFIX + MAX_ID + 1];
        bytes[0] = VERSION;
        for n in [0, 1, 2, 32, PREFIX, bytes.len()] {
            assert!(Handle::parse(&bytes[..n]).is_err());
        }
        bytes.pop();
        assert!(Handle::parse(&bytes).is_ok());
        bytes[0] = VERSION + 1;
        assert!(Handle::parse(&bytes).is_err());
        bytes[0] = VERSION;
        bytes[1] = 2;
        assert!(Handle::parse(&bytes).is_err());
        assert!(DevicePin::new("abc\0def").is_err());
        assert!(DevicePin::new(&"1".repeat(64)).is_err());
        assert!(DevicePin::new("").unwrap().ptr().is_null());
    }

    #[test]
    fn touch_timeout_and_pin_errors_are_distinct() {
        for (code, word) in [
            (0x2d, "cancelled"),
            (-2, "timed out"),
            (0x36, "FIDO2 PIN"),
            (0x31, "Incorrect"),
            (0x32, "blocked"),
            (0x2e, "match"),
        ] {
            assert!(check(code).unwrap_err().to_string().contains(word));
        }
    }
}
