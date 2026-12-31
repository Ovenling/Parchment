//! Short local cues, synthesized only when played. Times are in seconds.
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub(super) const SAMPLE_RATE: usize = 48_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app) enum Tone {
    #[default]
    Chime,
    Droplet,
    Marimba,
    Glass,
    Knock,
}

impl Tone {
    pub const ALL: [Self; 5] = [
        Self::Chime,
        Self::Droplet,
        Self::Marimba,
        Self::Glass,
        Self::Knock,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Chime => "Chime",
            Self::Droplet => "Droplet",
            Self::Marimba => "Marimba",
            Self::Glass => "Glass",
            Self::Knock => "Knock",
        }
    }

    /// Mono signed 16-bit little-endian PCM. Trim each cue for similar
    /// energy before applying the user's linear gain.
    pub(super) fn pcm(self, volume: u8) -> Vec<u8> {
        let (millis, trim) = match self {
            Self::Chime => (930, 0.315),
            Self::Droplet => (440, 0.63),
            Self::Marimba => (720, 0.35),
            Self::Glass => (990, 0.30),
            Self::Knock => (390, 0.59),
        };
        let frames = millis * SAMPLE_RATE / 1000;
        let gain = trim * f64::from(volume.min(100)) / 100. * f64::from(i16::MAX);
        let mut bytes = Vec::with_capacity(frames * 2);
        for frame in 0..frames {
            let t = frame as f64 / SAMPLE_RATE as f64;
            let remaining = (frames - 1 - frame) as f64 / SAMPLE_RATE as f64;
            let sample = self.sample(t) * gain * smooth(remaining / 0.028);
            bytes.extend_from_slice(&(sample.round() as i16).to_le_bytes());
        }
        bytes
    }

    fn sample(self, t: f64) -> f64 {
        match self {
            Self::Chime => {
                let bell = |t, hz| {
                    envelope(t, 0.013, 0.166)
                        * (wave(t, hz) + 0.25 * wave(t, 2.003 * hz) + 0.12 * wave(t, 3.012 * hz))
                };
                bell(t, 587.) + 0.82 * bell(t - 0.136, 880.)
            }
            Self::Droplet => {
                // Integrate a rising pitch so the waveform stays continuous.
                let phase = TAU * (878. * t - 443. * 0.029 * (1. - (-t / 0.029).exp()));
                envelope(t, 0.005, 0.065) * (phase.sin() + 0.18 * (phase * 2.).sin())
            }
            Self::Marimba => {
                let bar = |t: f64, hz| {
                    envelope(t, 0.005, 0.100)
                        * (wave(t, hz)
                            + 0.16 * wave(t, 2. * hz)
                            + 0.35 * (-t / 0.034).exp() * wave(t, 4. * hz))
                };
                bar(t, 659.) + 0.93 * bar(t - 0.107, 523.) + 0.9 * bar(t - 0.210, 392.)
            }
            Self::Glass => {
                // Two nearby resonances give the decay a slight shimmer.
                envelope(t, 0.010, 0.204)
                    * (0.65 * wave(t, 1175.)
                        + 0.48 * wave(t, 1177.5)
                        + 0.30 * wave(t, 587.5)
                        + 0.18 * wave(t, 2984.5))
            }
            Self::Knock => {
                let tap = |t: f64| {
                    envelope(t, 0.003, 0.039)
                        * (wave(t, 338.)
                            + 0.61 * wave(t, 513.)
                            + 0.51 * (-t / 0.012).exp() * wave(t, 1010.))
                };
                tap(t) + 0.77 * tap(t - 0.124)
            }
        }
    }
}

fn wave(t: f64, hz: f64) -> f64 {
    (TAU * hz * t).sin()
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn envelope(t: f64, attack: f64, decay: f64) -> f64 {
    smooth(t / attack) * (-t / decay).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(tone: Tone, volume: u8) -> Vec<i16> {
        tone.pcm(volume)
            .chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect()
    }

    #[test]
    fn sounds_are_distinct_and_end_cleanly_with_headroom() {
        let mut starts = std::collections::BTreeSet::new();
        for tone in Tone::ALL {
            let full = samples(tone, 100);
            assert!((SAMPLE_RATE / 4..=SAMPLE_RATE).contains(&full.len()));
            assert_eq!(full.first(), Some(&0));
            assert_eq!(full.last(), Some(&0));
            assert!(
                full[full.len() - 48..]
                    .iter()
                    .all(|s| s.unsigned_abs() <= 1)
            );
            assert!(starts.insert(full[..SAMPLE_RATE / 10].to_vec()));
            let peak = full.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!((10_000..28_000).contains(&peak), "{tone:?} peak {peak}");
            assert!(full.windows(2).all(|s| s[0].abs_diff(s[1]) < 3000));
        }
    }

    #[test]
    fn gain_is_linear_and_bounded() {
        for tone in Tone::ALL {
            assert!(tone.pcm(0).iter().all(|&v| v == 0));
            let full = samples(tone, 100);
            assert_eq!(samples(tone, 255), full);
            let half = samples(tone, 50);
            assert_eq!(full.len(), half.len());
            for (a, b) in full.into_iter().zip(half) {
                assert!((i32::from(a) - 2 * i32::from(b)).abs() <= 1);
            }
        }
    }
}
