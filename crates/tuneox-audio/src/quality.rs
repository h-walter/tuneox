//! How high a track's sound goes. Lossy encoders cut the top off: a file whose
//! sound stops at 16 kHz was made from a 128 kbps MP3 or stream, whatever its
//! format and bitrate say.

use std::path::Path;

use crate::pcm::TrackPcm;

/// Seconds measured, from the middle of the track (intros are often thin).
const SECONDS: f64 = 60.0;
/// Samples per measurement frame.
const FRAME: usize = 4096;
/// Bands are measured every kHz from here; this one is the reference.
const FIRST_BAND_HZ: u32 = 11_000;
/// A band this far below the reference has nothing in it.
const EMPTY_DB: f64 = 30.0;
/// A drop this steep from one band to the next is an encoder's cut-off.
const CLIFF_DB: f64 = 12.0;
/// The reference band is quieter than this: nothing to judge by.
const SILENT_DBFS: f64 = -110.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Bandwidth {
    /// The highest band (Hz) that still has sound in it, or `None` when the
    /// track has nothing above 11 kHz to judge by.
    pub cutoff_hz: Option<u32>,
    pub sample_rate: u32,
}

/// Decodes the middle of `path` and measures where its sound stops.
pub fn bandwidth(path: &Path) -> Result<Bandwidth, String> {
    let (rate, mono) = match crate::decode::decode_middle(path, SECONDS)? {
        Some(middle) => middle,
        // The file doesn't say how long it is: decode it all to find out.
        None => whole_middle(path)?,
    };
    if mono.is_empty() {
        return Err("the file contains no audio".into());
    }
    Ok(Bandwidth {
        cutoff_hz: cutoff(&mono, rate as f64),
        sample_rate: rate,
    })
}

fn whole_middle(path: &Path) -> Result<(u32, Vec<f32>), String> {
    let pcm = TrackPcm::default();
    crate::decode::decode(path, &pcm, None)?;
    let rate = pcm.sample_rate();
    let n = pcm.decoded_frames();
    let len = ((SECONDS * rate as f64) as usize).min(n);
    let start = (n - len) / 2;
    let mono = (start..start + len)
        .map(|i| {
            let (l, r) = pcm.frame(i as i64, n);
            (l + r) * 0.5
        })
        .collect();
    Ok((rate, mono))
}

/// The highest 1 kHz band with sound in it, walking up from 11 kHz until a
/// band is empty or falls off a cliff.
pub(crate) fn cutoff(samples: &[f32], rate: f64) -> Option<u32> {
    let bands: Vec<u32> = (FIRST_BAND_HZ..)
        .step_by(1000)
        .take_while(|&f| f as f64 + 1000.0 < rate / 2.0)
        .collect();
    let levels: Vec<f64> = bands.iter().map(|&f| level_db(samples, rate, f)).collect();
    if levels.first().is_none_or(|&l| l < SILENT_DBFS) {
        return None;
    }
    for i in 1..levels.len() {
        if levels[i] < levels[0] - EMPTY_DB || levels[i] < levels[i - 1] - CLIFF_DB {
            return Some(bands[i - 1]);
        }
    }
    bands.last().copied()
}

/// Mean power (dBFS) at three points across the band around `hz`.
fn level_db(samples: &[f32], rate: f64, hz: u32) -> f64 {
    let window: Vec<f64> = (0..FRAME)
        .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FRAME as f64).cos())
        .collect();
    // A full-scale sine reads 1.0 through the Hann window.
    let scale = FRAME as f64 / 4.0;
    let (mut power, mut count) = (0.0, 0usize);
    for chunk in samples.as_chunks::<FRAME>().0 {
        for offset in [-300.0, 0.0, 300.0] {
            let coeff = 2.0 * (std::f64::consts::TAU * (hz as f64 + offset) / rate).cos();
            let (mut s1, mut s2) = (0.0, 0.0);
            for (&x, w) in chunk.iter().zip(&window) {
                let s0 = x as f64 * w + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            power += (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0) / (scale * scale);
            count += 1;
        }
    }
    if count == 0 || power <= 0.0 {
        return -200.0;
    }
    10.0 * (power / count as f64).log10()
}

#[cfg(test)]
mod tests {
    use super::cutoff;

    /// Noise made of sines every 7 Hz from 1 kHz up to `top`.
    fn noise(top: f64, rate: f64) -> Vec<f32> {
        let mut out = vec![0f32; rate as usize];
        let mut seed = 1u32;
        let mut f = 1000.0;
        while f < top {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let phase = seed as f64 / u32::MAX as f64 * std::f64::consts::TAU;
            let step = std::f64::consts::TAU * f / rate;
            let (mut re, mut im) = (phase.cos(), phase.sin());
            let (c, s) = (step.cos(), step.sin());
            for x in out.iter_mut() {
                *x += (im * 0.002) as f32;
                (re, im) = (re * c - im * s, re * s + im * c);
            }
            f += 7.0;
        }
        out
    }

    #[test]
    fn finds_where_the_sound_stops() {
        let rate = 44_100.0;
        assert_eq!(
            cutoff(&noise(16_400.0, rate), rate),
            Some(16_000),
            "128 kbps"
        );
        assert_eq!(
            cutoff(&noise(19_600.0, rate), rate),
            Some(19_000),
            "320 kbps"
        );
        assert_eq!(
            cutoff(&noise(22_050.0, rate), rate),
            Some(21_000),
            "lossless"
        );
        assert_eq!(
            cutoff(&noise(10_000.0, rate), rate),
            None,
            "nothing up there"
        );
        assert_eq!(cutoff(&[], rate), None);
    }
}
