//! The periodic job and optional extended session share a separate process.
//! The editor never sends a workspace key or an open Store.
use crate::sync::{Stop, background};
use anyhow::{Context, Result};
use jni::{
    EnvUnowned,
    errors::ThrowRuntimeExAndDefault,
    objects::{JClass, JString},
};
use std::{path::Path, sync::Mutex};

pub(crate) use background::initialize;

pub(crate) fn schedule() -> Result<()> {
    crate::android::call("sync.schedule", "").context("Android could not schedule LAN sync")?;
    Ok(())
}

pub(crate) fn cancel_if_unused() -> Result<()> {
    if !background::has_registrations()? {
        crate::android::call("sync.cancel", "")?;
    }
    Ok(())
}

pub(crate) fn scheduled() -> bool {
    crate::android::call("sync.status", "").is_ok_and(|s| s == "scheduled")
}

pub(crate) fn extended() -> bool {
    crate::android::call("sync.extended", "").is_ok_and(|s| s == "active")
}

pub(crate) fn set_extended(enabled: bool) -> Result<()> {
    let result = crate::android::call("sync.extend", if enabled { "on" } else { "off" })
        .context("Could not change the extended sync session.")?;
    anyhow::ensure!(
        result != "blocked",
        "Allow LAN sync notifications in Android settings to use extended sync."
    );
    Ok(())
}

pub(crate) struct Multicast;

impl Multicast {
    pub(crate) fn acquire() -> Option<Self> {
        // Already paired devices can still connect directly if Wi-Fi
        // multicast is unavailable on this device.
        crate::android::call("sync.multicast", "on")
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Multicast {
    fn drop(&mut self) {
        let _ = crate::android::call("sync.multicast", "off");
    }
}

// Java serializes passes, but onStopJob must be able to cancel even between
// prepare() and runPeers(). Never hold this mutex over network or disk I/O.
static PASS: Mutex<Option<Stop>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "system" fn Java_ing_ovenl_parchment_SyncJob_prepare<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        *PASS.lock().unwrap() = Some(Stop::new());
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ing_ovenl_parchment_SyncJob_cancel<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
) {
    env.with_env(|_| -> jni::errors::Result<()> {
        if let Some(stop) = PASS.lock().unwrap().take() {
            stop.cancel();
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ing_ovenl_parchment_SyncJob_runPeers<'a>(
    mut env: EnvUnowned<'a>,
    _: JClass<'a>,
    files_dir: JString<'a>,
    extended: jni::sys::jboolean,
) -> jni::sys::jboolean {
    env.with_env(|env| -> jni::errors::Result<bool> {
        let stop = PASS.lock().unwrap().clone();
        if let Some(stop) = stop {
            let path = files_dir.try_to_string(env)?;
            crate::android::init_paths(Path::new(&path));
            return background::run_peers(&stop, extended)
                .map_err(|_| jni::errors::Error::ParseFailed("background sync".into()));
        }
        Ok(false)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
