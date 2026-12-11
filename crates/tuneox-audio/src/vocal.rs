//! Vocal detection without a model: a voice is pitched (periodic in the
//! 90–450 Hz pitch range) and its pitch keeps moving (vibrato, glides,
//! syllables), where synth notes hold one pitch and drums have none.
//!
//! Works on the signal key detection already keeps (mono, low-passed and
//! decimated to ~5.5 kHz), high-passed at 200 Hz: per ~46 ms frame (the
//! frame rekordbox's PVDI uses), the strongest normalised autocorrelation
//! peak over pitch lags and how far the pitch moved since the last frame.
//! Beats are vocal when enough of their frames are pitched and moving,
//! smoothed over a bar.
//!
//! ponytail: a heuristic; synth leads with vibrato or pitch bends read as
//! vocals, and spoken or heavily processed vocals can be missed. An ML
//! separator (or stems, S03) would do better.

use crate::analyze::Biquad;

/// Seconds per frame, as rekordbox's PVDI (1024 samples at 22 050 Hz).
const FRAME_SECS: f64 = 1024.0 / 22050.0;
/// Pitch range searched (Hz).
const MIN_F0: f64 = 90.0;
const MAX_F0: f64 = 450.0;
/// A frame is pitched above this autocorrelation peak …
const PITCHED: f32 = 0.6;
/// … and its pitch moved by this much (log ratio) since the last frame.
const MIN_MOVE: f64 = 0.004;
const MAX_MOVE: f64 = 0.09;
/// A beat is vocal when its mean frame score passes this.
const BEAT_THRESHOLD: f32 = 0.1;
/// Smoothing window over beats (odd), the longest gap bridged (a breath
/// between lines) and the shortest region kept.
const SMOOTH_BEATS: usize = 5;
const MAX_GAP_BEATS: usize = 4;
const MIN_REGION_BEATS: usize = 4;

/// A vocal score (0–1) per frame of `frame_secs`.
#[derive(Debug, Clone, PartialEq)]
pub struct VocalFrames {
    pub frame_secs: f64,
    pub scores: Vec<f32>,
}

/// Scores the decimated mono signal at `rate` Hz.
pub(crate) fn score(samples: &[f32], rate: f64) -> VocalFrames {
    let mut hp = [Biquad::highpass(rate, 200.0), Biquad::highpass(rate, 200.0)];
    let x: Vec<f32> = samples
        .iter()
        .map(|&s| hp.iter_mut().fold(s as f64, |y, f| f.process(y)) as f32)
        .collect();
    let n = (rate * FRAME_SECS).round().max(1.0) as usize;
    // Running sums of squares give every shifted window's energy at once.
    let mut energy = Vec::with_capacity(x.len() + 1);
    energy.push(0f64);
    for v in &x {
        energy.push(energy.last().unwrap() + (v * v) as f64);
    }
    let min_lag = (rate / MAX_F0).floor().max(1.0) as usize;
    let max_lag = (rate / MIN_F0).ceil() as usize;
    let mut scores = Vec::with_capacity(x.len() / n + 1);
    let mut last_f0: Option<f64> = None;
    let mut r = vec![0f32; max_lag + 2];
    for start in (0..x.len()).step_by(n) {
        let frame = &x[start..(start + n).min(x.len())];
        let ahead = &x[start..(start + n + max_lag + 1).min(x.len())];
        let e0: f32 = frame.iter().map(|v| v * v).sum();
        if e0 < 1e-6 || ahead.len() < n + max_lag + 1 {
            scores.push(0.0);
            last_f0 = None;
            continue;
        }
        for (lag, out) in r.iter_mut().enumerate().take(max_lag + 2).skip(min_lag - 1) {
            let shifted = &ahead[lag..lag + frame.len()];
            let dot: f32 = frame.iter().zip(shifted).map(|(a, b)| a * b).sum();
            let at = start + lag;
            let e1 = (energy[at + frame.len()] - energy[at]).max(0.0) as f32;
            *out = dot / (e0 * e1).sqrt().max(1e-12);
        }
        let (lag, &peak) = r[min_lag..=max_lag]
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, p)| (i + min_lag, p))
            .expect("lags");
        if peak < PITCHED {
            scores.push(0.0);
            last_f0 = None;
            continue;
        }
        // Parabolic interpolation for a finer lag.
        let (a, b, c) = (r[lag - 1] as f64, peak as f64, r[lag + 1] as f64);
        let d = a - 2.0 * b + c;
        let fine = if d.abs() > 1e-9 {
            lag as f64 + 0.5 * (a - c) / d
        } else {
            lag as f64
        };
        let f0 = rate / fine;
        let moving = last_f0.is_some_and(|p| {
            let m = (f0 / p).ln().abs();
            (MIN_MOVE..MAX_MOVE).contains(&m)
        });
        scores.push(if moving { peak } else { 0.0 });
        last_f0 = Some(f0);
    }
    VocalFrames {
        frame_secs: n as f64 / rate,
        scores,
    }
}

/// Which beats (between consecutive `beats_us`, the last to the end) are
/// vocal, from per-frame `levels` of `frame_secs` above `threshold`.
pub fn vocal_beats(frame_secs: f64, levels: &[f32], threshold: f32, beats_us: &[i64]) -> Vec<bool> {
    let frame = |us: i64| ((us as f64 / 1e6 / frame_secs).max(0.0) as usize).min(levels.len());
    (0..beats_us.len())
        .map(|i| {
            let from = frame(beats_us[i]);
            let to = beats_us.get(i + 1).map_or(levels.len(), |&b| frame(b));
            let span = &levels[from..to.max(from)];
            !span.is_empty() && span.iter().sum::<f32>() / span.len() as f32 > threshold
        })
        .collect()
}

/// TuneOx's vocal beats: scored beats, a median over [`SMOOTH_BEATS`],
/// gaps up to [`MAX_GAP_BEATS`] bridged, regions shorter than
/// [`MIN_REGION_BEATS`] dropped.
pub fn detect_vocal_beats(frames: &VocalFrames, beats_us: &[i64]) -> Vec<bool> {
    let raw = vocal_beats(frames.frame_secs, &frames.scores, BEAT_THRESHOLD, beats_us);
    let half = SMOOTH_BEATS / 2;
    let mut out: Vec<bool> = (0..raw.len())
        .map(|i| {
            let w = &raw[i.saturating_sub(half)..(i + half + 1).min(raw.len())];
            w.iter().filter(|&&v| v).count() * 2 > w.len()
        })
        .collect();
    let mut i = 0;
    while i < out.len() {
        let len = out[i..].iter().take_while(|&&v| v == out[i]).count();
        if !out[i] && i > 0 && i + len < out.len() && len <= MAX_GAP_BEATS {
            out[i..i + len].fill(true);
        }
        i += len;
    }
    let mut i = 0;
    while i < out.len() {
        let len = out[i..].iter().take_while(|&&v| v == out[i]).count();
        if out[i] && len < MIN_REGION_BEATS {
            out[i..i + len].fill(false);
        }
        i += len;
    }
    out
}

/// Runs of `true` beats as (first beat, end beat) index pairs, end exclusive.
pub fn runs(beats: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < beats.len() {
        let len = beats[i..].iter().take_while(|&&v| v == beats[i]).count();
        if beats[i] {
            out.push((i, i + len));
        }
        i += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 16 bars at 120 BPM, 5.5 kHz: kick, snare noise and a held synth
    /// chord throughout; a "voice" (a harmonic tone with vibrato and
    /// syllable-rate swells, gliding between notes) in bars 5–12.
    #[test]
    fn finds_the_sung_bars_over_drums_and_a_held_synth() {
        let rate = 5512.5;
        let secs = 32.0;
        let n = (secs * rate) as usize;
        let mut noise = 0x1234_5678u32;
        let tau = std::f64::consts::TAU;
        let (mut voice_phase, mut kick_phase) = (0.0f64, 0.0f64);
        let samples: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let beat_t = t % 0.5;
                kick_phase += tau * (50.0 + 100.0 * (-beat_t * 30.0).exp()) / rate;
                let kick = 0.6 * (-beat_t * 12.0).exp() * kick_phase.sin();
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                let snare_t = (t + 0.5) % 1.0;
                let snare = 0.3 * (-snare_t * 25.0).exp() * ((noise >> 8) as f64 / 8388608.0 - 1.0);
                let synth: f64 = [220.0, 277.18, 329.63]
                    .iter()
                    .map(|f| 0.08 * ((tau * f * t).sin() + 0.5 * (tau * 2.0 * f * t).sin()))
                    .sum();
                let mut voice = 0.0;
                if (8.0..24.0).contains(&t) {
                    let note = [196.0, 220.0, 247.0, 220.0][(t / 2.0) as usize % 4];
                    let f0 = note * (1.0 + 0.02 * (tau * 5.5 * t).sin());
                    voice_phase += tau * f0 / rate;
                    let swell = 0.6 + 0.4 * (tau * 4.0 * t).sin();
                    voice = 0.25
                        * swell
                        * (1..=6)
                            .map(|h| (h as f64 * voice_phase).sin() / h as f64)
                            .sum::<f64>();
                }
                (kick + snare + synth + voice) as f32
            })
            .collect();
        let frames = score(&samples, rate);
        let beats: Vec<i64> = (0..64).map(|b| b * 500_000).collect();
        let vocal = detect_vocal_beats(&frames, &beats);
        let truth: Vec<bool> = (0..64).map(|b| (16..48).contains(&b)).collect();
        let agree = vocal.iter().zip(&truth).filter(|(a, b)| a == b).count();
        assert!(agree >= 56, "{agree}/64 beats agree: {:?}", runs(&vocal));
        // No vocals found where there are none; the misses are the voice
        // on G against the held A chord (pitch is ambiguous there).
        assert!(
            vocal.iter().zip(&truth).all(|(v, t)| !v || *t),
            "{:?}",
            runs(&vocal)
        );
    }

    #[test]
    fn vocal_beats_average_frames_per_beat() {
        let levels = [0.0, 0.0, 1.0, 1.0, 0.0, 1.0];
        assert_eq!(
            vocal_beats(0.5, &levels, 0.5, &[0, 1_000_000, 2_000_000]),
            [false, true, false]
        );
        assert_eq!(runs(&[false, true, true, false, true]), [(1, 3), (4, 5)]);
    }
}
