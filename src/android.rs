//! NativeActivity owns the window. Keep JNI calls scoped to a live Activity
//! and attach worker threads only for the duration of each platform request.
use android_activity::AndroidApp;
use anyhow::{Context, Result};
use eframe::egui;
use jni::{
    EnvUnowned, JavaVM, jni_sig, jni_str,
    objects::{JClass, JIntArray, JObject, JString, JValue},
};
use std::{path::Path, sync::Mutex};

struct Activity {
    app: AndroidApp,
    ctx: Option<egui::Context>,
}

static ACTIVITY: Mutex<Option<Activity>> = Mutex::new(None);

pub(crate) fn init_paths(dir: &Path) {
    crate::android_sync::initialize(dir);
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    *ACTIVITY.lock().unwrap() = Some(Activity {
        app: app.clone(),
        ctx: None,
    });
    let start = || -> Result<()> {
        let dir = std::path::PathBuf::from(call("files", "")?);
        init_paths(&dir);
        crate::app::run_android(app, &dir)
    };
    if let Err(error) = start() {
        eprintln!("Parchment startup failed: {error:#}");
        let _ = call("error", &format!("Could not open Parchment. {error}"));
    }
    *ACTIVITY.lock().unwrap() = None;
}

pub(crate) fn connect(ctx: &egui::Context) {
    if let Some(live) = ACTIVITY.lock().unwrap().as_mut() {
        live.ctx = Some(ctx.clone());
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_ing_ovenl_parchment_ParchmentActivity_wake(
    _: EnvUnowned<'_>,
    _: JClass<'_>,
) {
    let context = ACTIVITY.lock().ok().and_then(|a| a.as_ref()?.ctx.clone());
    if let Some(ctx) = context {
        ctx.request_repaint();
    }
}

fn with_activity<T>(
    run: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Result<T> {
    let app = ACTIVITY
        .lock()
        .unwrap()
        .as_ref()
        .context("Activity unavailable")?
        .app
        .clone();
    // SAFETY: AndroidApp owns the activity global reference and VM for the
    // whole call. Neither the borrowed handle nor a local object escapes.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| -> jni::errors::Result<T> {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        run(env, &activity)
    })
    .context("Android activity request failed")
}

pub(crate) fn call(method: &str, payload: &str) -> Result<String> {
    with_activity(|env, activity| {
        let name = env.new_string(method)?;
        let input = env.new_string(payload)?;
        let result = env
            .call_method(
                activity,
                jni_str!("call"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&name), JValue::Object(&input)],
            )?
            .l()?;
        env.cast_local::<JString>(result)?.try_to_string(env)
    })
    .with_context(|| format!("Android {method} request failed"))
}

// Keep bitmap data off the Activity's JSON event queue. The worker copies
// Android's non-premultiplied ARGB integers directly through JNI.
pub(crate) fn read_image(key: &str, index: i32) -> Result<egui::ColorImage> {
    const MAX_SIDE: usize = 1536;
    let data = with_activity(|env, activity| {
        let key = env.new_string(key)?;
        let result = env
            .call_method(
                activity,
                jni_str!("readImage"),
                jni_sig!("(Ljava/lang/String;I)[I"),
                &[JValue::Object(&key), JValue::Int(index)],
            )?
            .l()?;
        let array = env.cast_local::<JIntArray>(result)?;
        let len = array.len(env)?;
        if !(3..=2 + MAX_SIDE * MAX_SIDE).contains(&len) {
            return Ok(Vec::new());
        }
        let mut values = vec![0; len];
        array.get_region(env, 0, &mut values)?;
        Ok(values)
    })?;
    let [w, h, pixels @ ..] = data.as_slice() else {
        anyhow::bail!("Couldn’t read this image. Choose a supported image up to 32 MiB.");
    };
    let (w, h) = (*w as usize, *h as usize);
    anyhow::ensure!(
        w.max(h) <= MAX_SIDE && w * h == pixels.len(),
        "Invalid image dimensions."
    );
    let colors = pixels
        .iter()
        .map(|p| {
            let [a, r, g, b] = p.to_be_bytes();
            egui::Color32::from_rgba_unmultiplied(r, g, b, a)
        })
        .collect();
    Ok(egui::ColorImage::new([w, h], colors))
}

pub(crate) mod secrets {
    use super::call;
    use anyhow::Result;
    use zeroize::Zeroizing;

    pub(crate) fn set(name: &str, value: Option<&str>) -> Result<()> {
        let data = Zeroizing::new(serde_json::to_string(&(name, value))?);
        call("secret.set", &data)?;
        Ok(())
    }

    pub(crate) fn get(name: &str) -> Result<Option<Zeroizing<String>>> {
        let data = Zeroizing::new(call("secret.get", name)?);
        Ok(serde_json::from_str::<Option<String>>(&data)?.map(Zeroizing::new))
    }
}
