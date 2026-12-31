//! Device-local notification cues. No audio file, workspace identifier or
//! message content is passed to the sound server.
use super::*;
use chrono::{NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::{sync::mpsc, thread};
mod controls;
#[cfg(test)]
mod tests;
mod tones;
use tones::Tone;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Settings {
    tone: Tone,
    volume: u8,
    muted: bool,
    reminders: bool,
    errors: bool,
    confirmations: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tone: Tone::Chime,
            volume: 55,
            muted: false,
            reminders: true,
            errors: true,
            confirmations: false,
        }
    }
}

impl Settings {
    #[cfg(target_os = "android")]
    pub(super) fn reminder_audible(self) -> bool {
        self.reminders && self.audible()
    }

    fn audible(self) -> bool {
        !self.muted && self.volume > 0
    }

    // Called by the background helper and the locked timer on their own
    // threads. A failed sound must never prevent delivery of a visual alert.
    #[cfg(not(target_os = "android"))]
    pub(super) fn reminder(self) {
        if self.reminders && self.audible() {
            play(self);
        }
    }
}

#[cfg(target_os = "android")]
fn play(settings: Settings) -> bool {
    use base64::{Engine, engine::general_purpose::STANDARD};
    crate::android::call(
        "sound",
        &STANDARD.encode(settings.tone.pcm(settings.volume)),
    )
    .is_ok()
}

#[cfg(windows)]
fn play(settings: Settings) -> bool {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
    let pcm = settings.tone.pcm(settings.volume);
    let rate = tones::SAMPLE_RATE as u32;
    let length = pcm.len() as u32;
    let mut wave = Vec::with_capacity(44 + pcm.len());
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(length + 36).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16u32.to_le_bytes());
    wave.extend_from_slice(&[1, 0, 1, 0]); // PCM, mono
    wave.extend_from_slice(&rate.to_le_bytes());
    wave.extend_from_slice(&(rate * 2).to_le_bytes());
    wave.extend_from_slice(&[2, 0, 16, 0]); // 16-bit samples
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&length.to_le_bytes());
    wave.extend_from_slice(&pcm);
    // Playback runs on a worker. The sample buffer lives until playback ends.
    unsafe {
        PlaySoundW(
            wave.as_ptr().cast(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_NODEFAULT | SND_SYNC,
        ) != 0
    }
}

#[cfg(target_os = "linux")]
fn play(settings: Settings) -> bool {
    let pcm = settings.tone.pcm(settings.volume);
    let rate = format!("--rate={}", tones::SAMPLE_RATE);
    let mut pulse = Command::new("paplay");
    pulse.args([
        "--raw",
        &rate,
        "--format=s16le",
        "--channels=1",
        "--client-name=Parchment",
        "--stream-name=Notification",
        "--property=media.role=event",
    ]);
    stream(&mut pulse, &pcm)
        || stream(
            Command::new("pw-play").args([
                "--raw",
                &rate,
                "--format=s16",
                "--channels=1",
                "--media-role=Notification",
                "-",
            ]),
            &pcm,
        )
}

#[cfg(target_os = "linux")]
fn stream(command: &mut Command, pcm: &[u8]) -> bool {
    let Ok(mut child) = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let mut input = child.stdin.take().expect("piped audio");
    // A stalled audio server can stop reading even before the pipe drains.
    // Bound both writing and waiting, and always reap the player.
    thread::scope(|scope| {
        let written = scope.spawn(move || input.write_all(pcm).is_ok());
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success() && written.join().unwrap_or(false),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    })
}

#[derive(Default)]
pub(super) struct Player {
    running: Option<mpsc::Receiver<bool>>,
    unavailable: bool,
    // A fresh session or unlock starts with the current backlog already
    // visible. Keep one observation across repaints, edits and minimize.
    checked_minute: Option<i64>,
    pending: BTreeSet<String>,
}

impl Player {
    fn busy(&mut self) -> bool {
        if let Some(rx) = &self.running {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return true,
                result => self.unavailable = !matches!(result, Ok(true)),
            }
            self.running = None;
        }
        false
    }

    fn start(&mut self, settings: Settings) {
        if !settings.audible() || self.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        match thread::Builder::new()
            .name("notification-audio".into())
            .spawn(move || {
                let _ = tx.send(play(settings));
            }) {
            Ok(_) => self.running = Some(rx),
            Err(_) => self.unavailable = true,
        }
    }

    pub(super) fn notice(&mut self, settings: Settings, success: bool) {
        let enabled = if success {
            settings.confirmations
        } else {
            settings.errors
        };
        if enabled {
            self.start(settings);
        }
    }

    fn observe(&mut self, alerts: &[reminders::Alert], now: NaiveDateTime) -> bool {
        let pending = alerts
            .iter()
            .map(|alert| alert.key())
            .collect::<BTreeSet<_>>();
        let new = self.checked_minute.is_some() && !pending.is_subset(&self.pending);
        self.checked_minute = Some(now.and_utc().timestamp().div_euclid(60));
        self.pending = pending;
        new
    }
}

impl Notebook {
    pub(super) fn play_reminders(&mut self, alerts: &[reminders::Alert], now: NaiveDateTime) {
        // An enabled helper runs even when this window is open. Only one
        // process should own the sound for the same batch of reminders.
        if self.audio.observe(alerts, now)
            && self.preferences.sound.reminders
            && !self.helper_active()
        {
            self.audio.start(self.preferences.sound);
        }
    }

    pub(super) fn poll_hidden_reminders(&mut self, ctx: &egui::Context) {
        let now = chrono::Local::now().naive_local();
        if self.audio.checked_minute != Some(now.and_utc().timestamp().div_euclid(60)) {
            self.play_reminders(&reminders::due(&self.workspace, now), now);
        }
        ctx.request_repaint_after(Duration::from_secs(u64::from(60 - now.second())));
    }
}
