//! Voice messages: the "hide my voice" filter and the WAV container.
//!
//! The filter is a small LPC vocoder, the "robot voice" of old speech
//! synthesisers. For every 10 ms of speech it keeps only the rough shape of
//! the mouth (the spectral envelope, which carries the words) and throws
//! the voice itself away:
//!
//! - the real pitch and its melody are replaced by one fixed, monotone
//!   pitch, so intonation does not survive;
//! - the vocal cords' own sound is replaced by a synthetic pulse train
//!   (and noise for "s", "f", "ş"...);
//! - the envelope is moved up or down by a random factor (a different
//!   throat length), different for every recording.
//!
//! What is said stays understandable; who said it is much harder to tell.
//! It is not a guarantee: word choice, accent and speaking rhythm remain.

use crate::error::{Error, Result};

/// Sample rate of voice messages.
pub const RATE: u32 = 16_000;
/// Longest voice message: five minutes.
pub const MAX_SECS: usize = 300;
pub const MAX_SAMPLES: usize = RATE as usize * MAX_SECS;

const ORDER: usize = 16;
const HOP: usize = 160; // 10 ms
const WIN: usize = 480; // 30 ms analysis window
const PRE: f32 = 0.97;

/// The random choices of one recording.
#[derive(Clone, Copy, Debug)]
pub struct MaskParams {
    /// The fixed pitch of the robot voice, in Hz.
    pub pitch: f32,
    /// How far the envelope moves (1.0 = not at all).
    pub formant: f32,
}

impl MaskParams {
    /// Fresh random choices: pitch 90–140 Hz, envelope 12–22 % up or
    /// 10–17 % down.
    pub fn random() -> Result<Self> {
        let mut b = [0u8; 3];
        getrandom::fill(&mut b).map_err(|_| Error::Rng)?;
        let u = |x: u8| x as f32 / 255.0;
        let pitch = 90.0 + 50.0 * u(b[0]);
        let formant = if b[1] & 1 == 0 {
            1.12 + 0.10 * u(b[2])
        } else {
            0.83 + 0.07 * u(b[2])
        };
        Ok(Self { pitch, formant })
    }
}

/// Turn 16 kHz mono speech into the robot voice. The result has the same
/// length (give or take a few milliseconds).
pub fn mask(input: &[i16], p: MaskParams) -> Vec<i16> {
    if input.len() < WIN {
        return vec![0; input.len()];
    }
    let x: Vec<f32> = input.iter().map(|&s| s as f32 / 32768.0).collect();
    // Pre-emphasis: flattens the spectrum so the envelope fits better.
    let mut e = vec![0.0f32; x.len()];
    for i in 0..x.len() {
        e[i] = x[i] - if i > 0 { PRE * x[i - 1] } else { 0.0 };
    }
    let window: Vec<f32> = (0..WIN)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (WIN - 1) as f32).cos())
        .collect();
    let wpow: f32 = window.iter().map(|w| w * w).sum();

    // Synthesis runs at rate RATE * formant and is resampled back to RATE:
    // the envelope's frequencies scale by `formant`, the duration and the
    // chosen pitch stay.
    let vrate = RATE as f32 * p.formant;
    let hop_v = HOP as f32 * p.formant;
    let period = vrate / p.pitch;
    let mut synth: Vec<f32> = Vec::with_capacity((x.len() as f32 * p.formant) as usize + HOP * 2);
    let mut mem = [0.0f32; ORDER];
    let mut phase = 0.0f32;
    let mut noise = 0x2545_f491u32;
    let mut last_gain = 0.0f32;
    let mut produced = 0.0f32;
    let frames = x.len() / HOP;
    for f in 0..frames {
        let center = f * HOP + HOP / 2;
        let start = center.saturating_sub(WIN / 2).min(x.len() - WIN);
        let seg: Vec<f32> = (0..WIN).map(|i| e[start + i] * window[i]).collect();
        let mut r = [0.0f32; ORDER + 1];
        for (k, rk) in r.iter_mut().enumerate() {
            *rk = (k..WIN).map(|i| seg[i] * seg[i - k]).sum();
        }
        // Slight lag window and noise floor keep the filter stable.
        for (k, rk) in r.iter_mut().enumerate().skip(1) {
            let g = 0.0012 * k as f32;
            *rk *= (-0.5 * g * g).exp();
        }
        r[0] *= 1.0001;
        let (a, err) = levinson(&r);
        let gain = if r[0] > 1e-9 {
            (err.max(0.0) / wpow).sqrt()
        } else {
            0.0
        };
        // Voiced or not: noisy sounds cross zero often.
        let raw = &x[start..start + WIN];
        let zc = raw
            .windows(2)
            .filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0))
            .count() as f32
            / WIN as f32;
        let voiced = (0.30 - zc).clamp(0.0, 0.12) / 0.12;

        let target = produced + hop_v;
        let n = (target.round() - synth.len() as f32).max(0.0) as usize;
        produced = target;
        for i in 0..n {
            let g = last_gain + (gain - last_gain) * (i as f32 / n.max(1) as f32);
            phase += 1.0;
            let pulse = if phase >= period {
                phase -= period;
                period.sqrt()
            } else {
                0.0
            };
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let white = ((noise as f32 / u32::MAX as f32) * 2.0 - 1.0) * 3f32.sqrt();
            let exc = voiced * pulse + (1.0 - voiced) * white;
            let mut s = g * exc;
            for k in 0..ORDER {
                s -= a[k + 1] * mem[k];
            }
            if !s.is_finite() {
                s = 0.0;
                mem = [0.0; ORDER];
            }
            mem.copy_within(0..ORDER - 1, 1);
            mem[0] = s;
            synth.push(s);
        }
        last_gain = gain;
    }
    // Back to RATE (linear interpolation), then undo the pre-emphasis.
    let out_len = frames * HOP;
    let mut y = vec![0.0f32; out_len];
    let mut prev = 0.0f32;
    for (i, yi) in y.iter_mut().enumerate() {
        let pos = i as f32 * p.formant;
        let j = pos.floor() as usize;
        let t = pos - j as f32;
        let a = synth.get(j).copied().unwrap_or(0.0);
        let b = synth.get(j + 1).copied().unwrap_or(a);
        let v = a + (b - a) * t + PRE * prev;
        prev = v;
        *yi = v;
    }
    let peak = y.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let scale = if peak > 1e-6 { 0.85 / peak } else { 0.0 };
    let mut out: Vec<i16> = y.iter().map(|v| (v * scale * 32767.0) as i16).collect();
    out.resize(input.len(), 0);
    out
}

/// Levinson–Durbin: prediction coefficients `a` (a[0] = 1) and the
/// remaining error energy.
fn levinson(r: &[f32; ORDER + 1]) -> ([f32; ORDER + 1], f32) {
    let mut a = [0.0f32; ORDER + 1];
    a[0] = 1.0;
    let mut err = r[0];
    if err <= 0.0 {
        return (a, 0.0);
    }
    for i in 1..=ORDER {
        let mut acc = r[i];
        for j in 1..i {
            acc += a[j] * r[i - j];
        }
        let k = -acc / err;
        if !k.is_finite() || k.abs() >= 1.0 {
            break;
        }
        let prev = a;
        for j in 1..i {
            a[j] = prev[j] + k * prev[i - j];
        }
        a[i] = k;
        err *= 1.0 - k * k;
    }
    (a, err)
}

/// 16-bit mono PCM in a WAV file, which every system can play.
pub fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buzzy "vowel" at `f0` Hz: harmonics shaped by two resonances.
    fn vowel(f0: f32, secs: f32) -> Vec<i16> {
        let n = (RATE as f32 * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let mut s = 0.0;
                let mut h = 1.0;
                while h * f0 < 4000.0 {
                    let f = h * f0;
                    let amp = 1.0 / (1.0 + ((f - 700.0) / 150.0).powi(2))
                        + 0.5 / (1.0 + ((f - 1200.0) / 200.0).powi(2));
                    s += amp * (2.0 * std::f32::consts::PI * f * t).sin();
                    h += 1.0;
                }
                (s * 6000.0) as i16
            })
            .collect()
    }

    /// Strongest repeat period between 2.5 and 15 ms, in Hz.
    fn pitch_of(x: &[i16]) -> f32 {
        let x: Vec<f32> = x[4000..12000].iter().map(|&s| s as f32).collect();
        let (lo, hi) = (RATE as usize / 400, RATE as usize / 66);
        let best = (lo..hi)
            .max_by(|&a, &b| {
                let c = |l: usize| -> f32 { (l..x.len()).map(|i| x[i] * x[i - l]).sum() };
                c(a).partial_cmp(&c(b)).unwrap()
            })
            .unwrap();
        RATE as f32 / best as f32
    }

    #[test]
    fn keeps_length_and_replaces_pitch() {
        let input = vowel(220.0, 1.0);
        assert!((pitch_of(&input) - 220.0).abs() < 10.0);
        let p = MaskParams {
            pitch: 100.0,
            formant: 1.15,
        };
        let out = mask(&input, p);
        assert_eq!(out.len(), input.len());
        assert!(out.iter().any(|&s| s.abs() > 1000), "not silent");
        let got = pitch_of(&out);
        assert!((got - 100.0).abs() < 8.0, "robot pitch {got}");
    }

    #[test]
    fn silence_stays_silent_and_short_input_is_safe() {
        assert!(
            mask(
                &vec![0i16; 16000],
                MaskParams {
                    pitch: 120.0,
                    formant: 0.85
                }
            )
            .iter()
            .all(|&s| s == 0)
        );
        assert_eq!(mask(&[1, 2, 3], MaskParams::random().unwrap()).len(), 3);
    }

    #[test]
    fn random_params_in_range() {
        for _ in 0..50 {
            let p = MaskParams::random().unwrap();
            assert!((90.0..=140.0).contains(&p.pitch));
            assert!((0.83..=0.90).contains(&p.formant) || (1.12..=1.22).contains(&p.formant));
        }
    }

    #[test]
    fn wav_header() {
        let w = wav(&[1, -1, 2], RATE);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..12], b"WAVE");
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), RATE);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
    }
}
