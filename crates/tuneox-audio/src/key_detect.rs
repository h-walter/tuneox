//! Musical key detection: a chromagram of the whole track matched against
//! key profiles.
//!
//! The mono mix is low-passed and decimated to ~5.5 kHz. Each 0.75 s frame's
//! energy is measured (Goertzel, Hann window) at three points per semitone
//! from E1 (41 Hz) to C7 (2.1 kHz); the track's tuning picks which of the
//! three is the note. Per frame, energies are log-compressed, the local
//! average over an octave is subtracted (drums and noise are broadband,
//! notes stand out), and the result is folded into 12 pitch classes and
//! normalised, so breakdowns count as much as drops. The track's sum is
//! correlated with the 24 rotations of a major and a minor profile.
//!
//! The profiles were learned from the GiantSteps key dataset (604 EDM
//! excerpts labelled by people). Trained on half and tested on the other
//! half it gets 56 % exact, 65 % exact or relative and 75 % within a fifth
//! (MIREX weighted score ≈ 66), on a par with published non-neural
//! detectors. `detects_key_on_the_corpus` measures any labelled set.

use tuneox_core::{Mode, MusicalKey};

use crate::analyze::Biquad;

/// Rate the chroma is measured at, roughly.
const TARGET_RATE: f64 = 5500.0;
/// Samples per frame at the decimated rate (~0.75 s).
const FRAME: usize = 4096;
/// MIDI notes measured: E1 … C7.
const LOWEST_NOTE: u8 = 28;
const HIGHEST_NOTE: u8 = 96;
const NOTES: usize = (HIGHEST_NOTE - LOWEST_NOTE) as usize + 1;
/// Measurement points per semitone, a third of a semitone apart.
const PER_NOTE: usize = 3;

/// Collects the decimated mono signal while the track is analysed.
pub(crate) struct KeyInput {
    filters: [Biquad; 4],
    step: usize,
    phase: usize,
    rate: f64,
    samples: Vec<f32>,
}

/// A detected key and how clearly it won (0 = a tie with the runner-up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetectedKey {
    pub key: MusicalKey,
    pub confidence: f64,
}

impl KeyInput {
    pub(crate) fn new(rate: f64) -> Self {
        let step = (rate / TARGET_RATE).floor().max(1.0) as usize;
        let cutoff = (rate / step as f64) * 0.4;
        Self {
            filters: std::array::from_fn(|_| Biquad::lowpass(rate, cutoff)),
            step,
            phase: 0,
            rate: rate / step as f64,
            samples: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, x: f32) {
        let y = self.filters.iter_mut().fold(x as f64, |y, f| f.process(y));
        self.phase += 1;
        if self.phase == self.step {
            self.phase = 0;
            self.samples.push(y as f32);
        }
    }

    /// The decimated mono signal and its rate.
    pub(crate) fn signal(&self) -> (&[f32], f64) {
        (&self.samples, self.rate)
    }

    pub(crate) fn detect(&self) -> Option<DetectedKey> {
        estimate(&chroma(&spectra(&self.samples, self.rate))?, &PROFILES)
    }
}

/// Per frame, the magnitude at each measurement point (`PER_NOTE` per
/// semitone, the middle one on A440 tuning).
pub(crate) fn spectra(samples: &[f32], rate: f64) -> Vec<Vec<f64>> {
    let window: Vec<f64> = (0..FRAME)
        .map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FRAME as f64).cos())
        .collect();
    let coeffs: Vec<f64> = (0..NOTES * PER_NOTE)
        .map(|b| {
            let note = LOWEST_NOTE as f64 + (b as f64 - 1.0) / PER_NOTE as f64;
            let freq = 440.0 * 2f64.powf((note - 69.0) / 12.0);
            2.0 * (std::f64::consts::TAU * freq / rate).cos()
        })
        .collect();
    let mut frame = vec![0.0; FRAME];
    samples
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|chunk| {
            for ((f, &x), w) in frame.iter_mut().zip(chunk).zip(&window) {
                *f = x as f64 * w;
            }
            coeffs
                .iter()
                .map(|&coeff| {
                    let (mut s1, mut s2) = (0.0, 0.0);
                    for &x in &frame {
                        let s0 = x + coeff * s1 - s2;
                        s2 = s1;
                        s1 = s0;
                    }
                    (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0).sqrt()
                })
                .collect()
        })
        .collect()
}

/// The track's summed pitch-class profile, or `None` for silence.
pub(crate) fn chroma(spectra: &[Vec<f64>]) -> Option<[f64; 12]> {
    // Tuning: the measurement point per semitone with the most energy.
    let energy = |o: usize| -> f64 {
        spectra
            .iter()
            .flat_map(|f| f.iter().skip(o).step_by(PER_NOTE))
            .sum()
    };
    let offset = (0..PER_NOTE).max_by(|&a, &b| energy(a).total_cmp(&energy(b)))?;
    let mut total = [0.0; 12];
    let mut frames = 0;
    let mut notes = [0.0; NOTES];
    for f in spectra {
        for (n, x) in notes.iter_mut().enumerate() {
            *x = (1.0 + 1000.0 * f[n * PER_NOTE + offset]).ln();
        }
        let mut pcs = [0.0; 12];
        for n in 0..NOTES {
            let (lo, hi) = (n.saturating_sub(6), (n + 7).min(NOTES));
            let mean = notes[lo..hi].iter().sum::<f64>() / (hi - lo) as f64;
            pcs[(LOWEST_NOTE as usize + n) % 12] += (notes[n] - mean).max(0.0);
        }
        let max = pcs.iter().cloned().fold(0.0, f64::max);
        if max > 1e-6 {
            for (t, p) in total.iter_mut().zip(pcs) {
                *t += p / max;
            }
            frames += 1;
        }
    }
    (frames > 0).then_some(total)
}

/// Key profiles: weight of each scale degree from the tonic, major then minor.
pub(crate) type Profiles = [[f64; 12]; 2];

/// Learned from GiantSteps (`learn_profiles` prints them again).
pub(crate) const PROFILES: Profiles = LEARNED;

/// The best-correlated key, with its lead over the runner-up as confidence.
pub(crate) fn estimate(chroma: &[f64; 12], profiles: &Profiles) -> Option<DetectedKey> {
    let mut scores: Vec<(f64, MusicalKey)> = Vec::with_capacity(24);
    for (profile, mode) in profiles.iter().zip([Mode::Major, Mode::Minor]) {
        for tonic in 0..12 {
            let rotated: [f64; 12] = std::array::from_fn(|pc| profile[(pc + 12 - tonic) % 12]);
            scores.push((
                pearson(chroma, &rotated)?,
                MusicalKey::new(tonic as u8, mode),
            ));
        }
    }
    scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    Some(DetectedKey {
        key: scores[0].1,
        confidence: ((scores[0].0 - scores[1].0) * 10.0).clamp(0.0, 1.0),
    })
}

fn pearson(a: &[f64; 12], b: &[f64; 12]) -> Option<f64> {
    let mean = |v: &[f64; 12]| v.iter().sum::<f64>() / 12.0;
    let (ma, mb) = (mean(a), mean(b));
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        num += (x - ma) * (y - mb);
        da += (x - ma).powi(2);
        db += (y - mb).powi(2);
    }
    (da > 0.0 && db > 0.0).then(|| num / (da * db).sqrt())
}

#[rustfmt::skip]
const LEARNED: Profiles = [
    [1.0, 0.284, 0.672, 0.344, 0.693, 0.55, 0.319, 0.945, 0.311, 0.557, 0.371, 0.522],
    [1.0, 0.397, 0.598, 0.659, 0.398, 0.546, 0.323, 0.857, 0.435, 0.367, 0.632, 0.41],
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Mono test signal: chords of `notes` (MIDI), `seconds_each` apiece.
    fn chords(rate: f64, chords: &[&[u8]], seconds_each: f64) -> Vec<f32> {
        let mut out = Vec::new();
        for notes in chords {
            for i in 0..(rate * seconds_each) as usize {
                let t = i as f64 / rate;
                let v: f64 = notes
                    .iter()
                    .map(|&n| {
                        (std::f64::consts::TAU * 440.0 * 2f64.powf((n as f64 - 69.0) / 12.0) * t)
                            .sin()
                    })
                    .sum();
                out.push((v * 0.2) as f32);
            }
        }
        out
    }

    fn detect(samples: &[f32], rate: f64) -> Option<DetectedKey> {
        let mut input = KeyInput::new(rate);
        samples.iter().for_each(|&x| input.push(x));
        input.detect()
    }

    #[test]
    fn detects_major_and_minor_cadences() {
        let rate = 44_100.0;
        // I–IV–V–I in G major: G B D, C E G, D F# A, G B D (with bass).
        let g = chords(
            rate,
            &[
                &[43, 55, 59, 62],
                &[36, 48, 52, 55],
                &[38, 50, 54, 57],
                &[43, 55, 59, 62],
            ],
            2.0,
        );
        let found = detect(&g, rate).unwrap();
        assert_eq!(found.key.to_string(), "G");
        assert!(found.confidence > 0.0);
        // i–iv–V–i in F minor: F Ab C, Bb Db F, C E G, F Ab C.
        let fm = chords(
            rate,
            &[
                &[41, 53, 56, 60],
                &[34, 46, 49, 53],
                &[36, 48, 52, 55],
                &[41, 53, 56, 60],
            ],
            2.0,
        );
        assert_eq!(detect(&fm, rate).unwrap().key.to_string(), "Fm");
    }

    #[test]
    fn silence_has_no_key() {
        assert_eq!(detect(&vec![0.0; 44_100 * 5], 44_100.0), None);
    }

    /// `path<TAB>key` rows from the TSV `TUNEOX_KEY_CORPUS` names, with each
    /// track's spectra.
    fn corpus() -> Option<Vec<(MusicalKey, Vec<Vec<f64>>)>> {
        let list = std::env::var("TUNEOX_KEY_CORPUS").ok()?;
        let rows: Vec<(String, MusicalKey)> = std::fs::read_to_string(list)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let (path, key) = l.split_once('\t')?;
                Some((path.to_string(), MusicalKey::parse(key)?))
            })
            .collect();
        let per_thread = rows.len().div_ceil(8).max(1);
        Some(std::thread::scope(|scope| {
            let handles: Vec<_> = rows
                .chunks(per_thread)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .filter_map(|(path, key)| {
                                let pcm = crate::pcm::TrackPcm::default();
                                crate::decode::decode(std::path::Path::new(path), &pcm, None)
                                    .ok()?;
                                let n = pcm.decoded_frames();
                                let mut input = KeyInput::new(pcm.sample_rate() as f64);
                                for i in 0..n as i64 {
                                    let (l, r) = pcm.frame(i, n);
                                    input.push((l + r) * 0.5);
                                }
                                Some((*key, spectra(&input.samples, input.rate)))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        }))
    }

    /// Accuracy on a labelled corpus (`TUNEOX_KEY_CORPUS`, a TSV of
    /// `path<TAB>key`): exact, exact or relative, within a fifth, and the
    /// MIREX weighted score. Skipped without it.
    #[test]
    #[ignore = "needs TUNEOX_KEY_CORPUS"]
    fn detects_key_on_the_corpus() {
        let Some(tracks) = corpus() else {
            return;
        };
        let (mut exact, mut relative, mut fifth, mut mirex) = (0, 0, 0, 0.0);
        // Tracks without a tonal centre (no chroma) count as misses.
        for (expected, spectra) in &tracks {
            let Some(found) = chroma(spectra).and_then(|c| estimate(&c, &PROFILES)) else {
                continue;
            };
            let found = found.key;
            let is_relative =
                found.mode != expected.mode && found.compatible_keys().contains(expected);
            let is_fifth =
                found.mode == expected.mode && found.compatible_keys().contains(expected);
            exact += (found == *expected) as usize;
            relative += (found == *expected || is_relative) as usize;
            fifth += (found.compatible_keys().contains(expected)) as usize;
            mirex += if found == *expected {
                1.0
            } else if is_fifth {
                0.5
            } else if is_relative {
                0.3
            } else if found.tonic == expected.tonic {
                0.2
            } else {
                0.0
            };
        }
        let pct = |n: usize| 100.0 * n as f64 / tracks.len() as f64;
        eprintln!(
            "{} tracks: exact {:.0}%, exact or relative {:.0}%, within a fifth {:.0}%, MIREX {:.1}",
            tracks.len(),
            pct(exact),
            pct(relative),
            pct(fifth),
            100.0 * mirex / tracks.len() as f64
        );
        assert!(
            pct(relative) >= 60.0,
            "regressed: {:.0}% exact or relative",
            pct(relative)
        );
    }

    /// Prints profiles learned from a labelled corpus, for `LEARNED`.
    #[test]
    #[ignore = "needs TUNEOX_KEY_CORPUS"]
    fn learn_profiles() {
        let Some(tracks) = corpus() else {
            return;
        };
        let mut learned = [[0.0; 12]; 2];
        for (key, spectra) in &tracks {
            let c = chroma(spectra).unwrap();
            let sum: f64 = c.iter().sum();
            let m = (key.mode == Mode::Minor) as usize;
            for (d, w) in learned[m].iter_mut().enumerate() {
                *w += c[(d + key.tonic as usize) % 12] / sum;
            }
        }
        for profile in &mut learned {
            let max = profile.iter().cloned().fold(0.0, f64::max);
            profile
                .iter_mut()
                .for_each(|w| *w = (*w / max * 1000.0).round() / 1000.0);
        }
        eprintln!("LEARNED {learned:?}");
    }
}
