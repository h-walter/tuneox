//! Musical key detection: a chromagram of the whole track scored against
//! each of the 24 keys.
//!
//! The mono mix is low-passed and decimated to ~5.5 kHz. Each 0.75 s frame's
//! energy is measured (Goertzel, Hann window) at three points per semitone
//! from E1 (41 Hz) to C7 (2.1 kHz); the track's tuning picks which of the
//! three is the note. Per frame, energies are log-compressed, the local
//! average over an octave is subtracted (drums and noise are broadband,
//! notes stand out), and the result is folded into 12 pitch classes and
//! normalised, so breakdowns count as much as drops. The track's sum,
//! standardised, is weighed against the 24 rotations of a major and a minor
//! weight vector, plus a bias for each mode.
//!
//! The weights were trained (softmax regression, `learn_weights`) on the
//! GiantSteps key dataset: 604 EDM excerpts whose keys people corrected,
//! each also transposed into all 12 keys. Five-fold cross-validated: 64 %
//! exact, 70 % exact or relative, 79 % within a fifth. On the same excerpts
//! rekordbox 7 gets 59 %, 64 % and 74 %, and Beatport's own keys 30 %, 39 %
//! and 57 %. `detects_key_on_the_corpus` measures any labelled set.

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
/// Measurement points computed together.
const LANES: usize = 8;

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
        estimate(&chroma(&spectra(&self.samples, self.rate))?)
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
            // Goertzel, eight points at a time: independent recurrences side
            // by side keep the core busy (each point's arithmetic is as
            // before, so the result is the same).
            let mut out = Vec::with_capacity(coeffs.len());
            for c in coeffs.chunks(LANES) {
                let mut coeff = [0.0; LANES];
                coeff[..c.len()].copy_from_slice(c);
                let (mut s1, mut s2) = ([0.0; LANES], [0.0; LANES]);
                for &x in &frame {
                    for k in 0..LANES {
                        let s0 = x + coeff[k] * s1[k] - s2[k];
                        s2[k] = s1[k];
                        s1[k] = s0;
                    }
                }
                out.extend((0..c.len()).map(|k| {
                    (s1[k] * s1[k] + s2[k] * s2[k] - coeff[k] * s1[k] * s2[k])
                        .max(0.0)
                        .sqrt()
                }));
            }
            out
        })
        .collect()
}

/// The track's summed pitch-class profile, or `None` for silence.
pub(crate) fn chroma(spectra: &[Vec<f64>]) -> Option<[f64; 12]> {
    transposed_chroma(spectra, 0)
}

/// [`chroma`] with the notes moved `shift` semitones (for training).
fn transposed_chroma(spectra: &[Vec<f64>], shift: isize) -> Option<[f64; 12]> {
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
            let from = n as isize - shift;
            *x = if (0..NOTES as isize).contains(&from) {
                (1.0 + 1000.0 * f[from as usize * PER_NOTE + offset]).ln()
            } else {
                0.0
            };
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

/// Per mode (major, minor), the weight of each scale degree from the tonic.
type Weights = [[f64; 12]; 2];

/// Trained on GiantSteps (`learn_weights` prints them again).
#[rustfmt::skip]
const WEIGHTS: Weights = [
    [1.3435, -1.0859, 0.2906, -0.572, 0.8497, -0.1709, -0.8074, 1.1776, -0.4303, -0.2306, -0.3187, -0.0457],
    [1.2426, -0.6014, -0.2314, 0.4877, -0.068, -0.3933, -0.2393, 1.0405, -0.4901, -0.5638, 0.4033, -0.5867],
];
/// Per mode: minor is the likelier answer in electronic music.
const MODE_BIAS: [f64; 2] = [-1.2879, 1.2879];

/// Each key's score for a chroma: higher is likelier.
fn scores(chroma: &[f64; 12], weights: &Weights, bias: &[f64; 2]) -> Option<[f64; 24]> {
    let mean = chroma.iter().sum::<f64>() / 12.0;
    let sd = (chroma.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / 12.0).sqrt();
    (sd > 0.0).then(|| {
        std::array::from_fn(|k| {
            let (tonic, mode) = (k % 12, k / 12);
            let dot: f64 = (0..12)
                .map(|d| weights[mode][d] * (chroma[(d + tonic) % 12] - mean) / sd)
                .sum();
            dot + bias[mode]
        })
    })
}

fn key_of(k: usize) -> MusicalKey {
    MusicalKey::new(
        (k % 12) as u8,
        if k < 12 { Mode::Major } else { Mode::Minor },
    )
}

/// The best-scoring key, with confidence = its probability's lead over the
/// runner-up's (0 = a tie).
pub(crate) fn estimate(chroma: &[f64; 12]) -> Option<DetectedKey> {
    let s = scores(chroma, &WEIGHTS, &MODE_BIAS)?;
    let max = s.iter().cloned().fold(f64::MIN, f64::max);
    let mut p: Vec<(f64, usize)> = s
        .iter()
        .enumerate()
        .map(|(k, x)| ((x - max).exp(), k))
        .collect();
    let total: f64 = p.iter().map(|x| x.0).sum();
    p.sort_by(|a, b| b.0.total_cmp(&a.0));
    Some(DetectedKey {
        key: key_of(p[0].1),
        confidence: (p[0].0 - p[1].0) / total,
    })
}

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
            let Some(found) = chroma(spectra).and_then(|c| estimate(&c)) else {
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

    /// Trains `WEIGHTS` and `MODE_BIAS` on a labelled corpus (softmax
    /// regression; every track also transposed into all 12 keys) and prints them.
    #[test]
    #[ignore = "needs TUNEOX_KEY_CORPUS"]
    fn learn_weights() {
        let Some(tracks) = corpus() else {
            return;
        };
        // Every (transposed) track's chroma with its key's index (tonic + 12 × minor).
        let mut rows: Vec<([f64; 12], usize)> = Vec::new();
        for (key, spectra) in &tracks {
            for shift in -5..=6 {
                let Some(c) = transposed_chroma(spectra, shift) else {
                    continue;
                };
                let tonic = (key.tonic as isize + shift).rem_euclid(12) as usize;
                rows.push((c, tonic + 12 * (key.mode == Mode::Minor) as usize));
            }
        }
        let (mut w, mut b) = ([[0.0; 12]; 2], [0.0; 2]);
        let (rate, decay) = (0.5, 1e-3);
        for _ in 0..400 {
            let (mut gw, mut gb) = ([[0.0; 12]; 2], [0.0; 2]);
            for (c, label) in &rows {
                let Some(s) = scores(c, &w, &b) else { continue };
                let max = s.iter().cloned().fold(f64::MIN, f64::max);
                let e: Vec<f64> = s.iter().map(|x| (x - max).exp()).collect();
                let total: f64 = e.iter().sum();
                let mean = c.iter().sum::<f64>() / 12.0;
                let sd = (c.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / 12.0).sqrt();
                for (k, ek) in e.iter().enumerate() {
                    let g = ek / total - f64::from(u8::from(k == *label));
                    let (tonic, mode) = (k % 12, k / 12);
                    for d in 0..12 {
                        gw[mode][d] += g * (c[(d + tonic) % 12] - mean) / sd;
                    }
                    gb[mode] += g;
                }
            }
            let n = rows.len() as f64;
            for m in 0..2 {
                for d in 0..12 {
                    w[m][d] -= rate * (gw[m][d] / n + decay * w[m][d]);
                }
                b[m] -= rate * gb[m] / n;
            }
        }
        let round = |x: f64| (x * 1e4).round() / 1e4;
        eprintln!("WEIGHTS {:?}", w.map(|r| r.map(round)));
        eprintln!("MODE_BIAS {:?}", b.map(round));
    }
}
