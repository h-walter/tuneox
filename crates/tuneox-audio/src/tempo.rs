//! Constant-tempo BPM and beat grid detection from an onset envelope.

use tuneox_core::{Beat, BeatGrid};

use crate::analyze::Biquad;

/// Onset envelope frames per second.
pub(crate) const ENVELOPE_RATE: f64 = 400.0;
/// Detected tempos are folded into [MIN_BPM, 2 × MIN_BPM).
const MIN_BPM: f64 = 98.0;

/// Edges of the onset bands, Hz: eight bands, roughly an octave each.
const BAND_EDGES: [f64; 9] = [
    30.0, 80.0, 150.0, 300.0, 600.0, 1200.0, 2400.0, 5000.0, 11000.0,
];

/// Builds the onset envelope from mono samples: per hop and band, the rise
/// in log energy (spectral flux on a filter bank).
pub(crate) struct Envelope {
    hop: f64,
    next: f64,
    n: usize,
    filters: Vec<[Biquad; 2]>,
    energy: [f64; 8],
    last: [f64; 8],
    /// Onset strength per hop, summed over the bands.
    pub(crate) onsets: Vec<f32>,
    /// Onset strength per hop and band.
    pub(crate) bands: Vec<[f32; 8]>,
}

impl Envelope {
    pub(crate) fn new(rate: f64) -> Self {
        let top = rate * 0.45;
        let filters = BAND_EDGES
            .windows(2)
            .map(|e| {
                [
                    Biquad::highpass(rate, e[0]),
                    Biquad::lowpass(rate, e[1].min(top)),
                ]
            })
            .collect();
        Self {
            hop: rate / ENVELOPE_RATE,
            next: rate / ENVELOPE_RATE,
            n: 0,
            filters,
            energy: [0.0; 8],
            last: [0.0; 8],
            onsets: Vec::new(),
            bands: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, x: f32) {
        for (e, [hp, lp]) in self.energy.iter_mut().zip(&mut self.filters) {
            let y = lp.process(hp.process(x as f64));
            *e += y * y;
        }
        self.n += 1;
        if self.n as f64 >= self.next {
            self.next += self.hop;
            let mut rise = [0f32; 8];
            for i in 0..8 {
                let e = (1.0 + 1e4 * self.energy[i]).ln();
                rise[i] = (e - self.last[i]).max(0.0) as f32;
                self.last[i] = e;
                self.energy[i] = 0.0;
            }
            self.onsets.push(rise.iter().sum());
            self.bands.push(rise);
        }
    }
}

/// Detected tempo and grid.
#[derive(Debug, Clone)]
pub struct Tempo {
    pub bpm: f64,
    pub grid: BeatGrid,
}

/// Constant-tempo detection: the beat period whose comb best lines up with
/// the onsets, and its phase. `None` when there's
/// no clear pulse (too short, silent).
pub(crate) fn detect(envelope: &Envelope, duration_secs: f64) -> Option<Tempo> {
    let onsets = &envelope.onsets;
    if onsets.len() < (ENVELOPE_RATE * 8.0) as usize {
        return None;
    }
    let env = highpass(onsets, (ENVELOPE_RATE * 0.25) as usize);
    if env.iter().all(|&v| v <= 0.0) {
        return None;
    }

    // Coarse: autocorrelation over the fold range, each lag helped by its
    // double so the pulse wins over its off-beats.
    let lag = |bpm: f64| ENVELOPE_RATE * 60.0 / bpm;
    let ac = |l: usize| -> f64 {
        env.iter()
            .zip(&env[l.min(env.len())..])
            .map(|(a, b)| (a * b) as f64)
            .sum()
    };
    let (mut best, mut best_score) = (0.0, f64::MIN);
    let mut bpm = MIN_BPM;
    while bpm < MIN_BPM * 2.0 {
        let l = lag(bpm).round() as usize;
        let score = ac(l) + 0.5 * ac(2 * l) + 0.5 * ac(l / 2);
        if score > best_score {
            (best, best_score) = (bpm, score);
        }
        bpm += 0.5;
    }

    // Fine: the comb's sharpness (best phase bin) over ±1.5 %, 0.005 BPM steps.
    let (mut fine, mut fine_score) = (best, f64::MIN);
    let mut bpm = best * 0.985;
    while bpm <= best * 1.015 {
        let score = comb(&env, lag(bpm)).0;
        if score > fine_score {
            (fine, fine_score) = (bpm, score);
        }
        bpm += 0.005;
    }
    // rekordbox's grids are mostly whole BPMs: snap when it fits as well.
    let whole = fine.round();
    if (whole - fine).abs() < 0.1 && comb(&env, lag(whole)).0 >= 0.9 * fine_score {
        fine = whole;
    }

    let period = lag(fine);
    let (_, mut phase) = comb(&env, period);
    // Off-beat hi-hats can outweigh the beat summed over the bands. Weigh
    // each band's say on whether the beat is here or half a beat later.
    let off_beat = phase + period / 2.0;
    let vote: f64 = (0..8)
        .map(|b| {
            let band: Vec<f32> = envelope.bands.iter().map(|x| x[b]).collect();
            let band = highpass(&band, (ENVELOPE_RATE * 0.25) as usize);
            let (here, later) = (
                strength_at(&band, period, phase),
                strength_at(&band, period, off_beat),
            );
            BAND_VOTE[b] * ((later + 1e-3) / (here + 1e-3)).ln()
        })
        .sum();
    if vote > 0.0 {
        phase = off_beat;
    }
    let step_us = 60e6 / fine;
    let first_us = phase / ENVELOPE_RATE * 1e6;
    let first_us = first_us - (first_us / step_us).floor() * step_us;
    let bpm_centi = (fine * 100.0).round() as u16;
    let mut beats = Vec::new();
    let mut i = 0i64;
    loop {
        let time = first_us + i as f64 * step_us;
        if time > duration_secs * 1e6 {
            break;
        }
        // Like 86 % of rekordbox's grids: the first beat starts a bar.
        let position = (i % 4) as u8 + 1;
        beats.push(Beat {
            time_us: time.round() as i64,
            bar_position: position,
            bpm_centi,
        });
        i += 1;
    }
    Some(Tempo {
        bpm: fine,
        grid: BeatGrid { beats },
    })
}

/// How much each onset band's evidence counts when choosing between a
/// phase and half a beat later. Fitted (logistic, 88 % held out) on 449
/// rekordbox grids: snares, claps and kick attacks (300 Hz–2.4 kHz) mark
/// the beat best, the sub-bass less, and hi-hats (5–11 kHz) mostly sit on
/// the off-beat.
const BAND_VOTE: [f64; 8] = [0.3, 0.2, 0.4, 0.8, 1.0, 1.1, 0.4, -0.4];

/// Onset weight of `env` within ±2 % of a beat around `phase` (hops) when
/// folded at `period`.
fn strength_at(env: &[f32], period: f64, phase: f64) -> f64 {
    let center = (phase / period).rem_euclid(1.0);
    env.iter()
        .enumerate()
        .filter(|(i, _)| {
            let d = ((*i as f64 / period).fract() - center + 0.5).rem_euclid(1.0) - 0.5;
            d.abs() < 0.02
        })
        .map(|(_, &v)| v as f64)
        .sum()
}

/// Best phase-histogram bin of `env` folded at `period` (hops): its weight,
/// and its phase in hops (parabolic-interpolated).
fn comb(env: &[f32], period: f64) -> (f64, f64) {
    const BINS: usize = 96;
    let mut hist = [0f64; BINS];
    for (i, &v) in env.iter().enumerate() {
        let frac = (i as f64 / period).fract();
        hist[(frac * BINS as f64) as usize % BINS] += v as f64;
    }
    let at = |i: isize| hist[i.rem_euclid(BINS as isize) as usize];
    // Smooth over three bins so a beat split between two still counts.
    let (mut best, mut score) = (0isize, f64::MIN);
    for i in 0..BINS as isize {
        let s = at(i - 1) + at(i) + at(i + 1);
        if s > score {
            (best, score) = (i, s);
        }
    }
    // Phase: the onset-weighted circular mean of the times near that bin.
    let center = (best as f64 + 0.5) / BINS as f64;
    let (mut x, mut y) = (0f64, 0f64);
    for (i, &v) in env.iter().enumerate() {
        let frac = (i as f64 / period).fract();
        let d = (frac - center + 0.5).rem_euclid(1.0) - 0.5;
        if d.abs() < 2.0 / BINS as f64 {
            let angle = std::f64::consts::TAU * frac;
            x += v as f64 * angle.cos();
            y += v as f64 * angle.sin();
        }
    }
    let phase = (y.atan2(x) / std::f64::consts::TAU).rem_euclid(1.0) * period;
    (score, phase)
}

/// Subtracts a moving average over `width` hops and keeps what's above it.
fn highpass(v: &[f32], width: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(v.len());
    let mut sum = 0f64;
    for i in 0..v.len() {
        sum += v[i] as f64;
        if i >= width {
            sum -= v[i - width] as f64;
        }
        let mean = sum / width.min(i + 1) as f64;
        out.push((v[i] as f64 - mean).max(0.0) as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::analyze::analyze;

    /// `secs` of a kick (a 2 ms click, then a decaying 55 Hz thump) on every
    /// beat from `first` seconds, and a hat (noise burst, `hat` loud) on
    /// every off-beat.
    fn groove_with(bpm: f64, first: f64, secs: f64, hat_level: f64) -> Vec<(f32, f32)> {
        let rate = 44_100.0;
        let period = 60.0 / bpm;
        let mut seed = 1u32;
        // Hats are bright: noise high-passed by differencing it twice.
        let (mut n1, mut n2) = (0.0, 0.0);
        (0..(secs * rate) as usize)
            .map(|i| {
                let t = i as f64 / rate;
                let mut v = 0.0;
                if t >= first {
                    let since = (t - first) % period;
                    v += 0.8
                        * (-since * 25.0).exp()
                        * (2.0 * std::f64::consts::PI * 55.0 * since).sin();
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let noise = (seed >> 16) as f64 / 32_768.0 - 1.0;
                    if since < 0.002 {
                        v += 0.5 * noise;
                    }
                    let bright = (noise - 2.0 * n1 + n2) / 4.0;
                    (n2, n1) = (n1, noise);
                    let hat = since - period / 2.0;
                    if (0.0..0.03).contains(&hat) {
                        v += hat_level * bright * (1.0 - hat / 0.03);
                    }
                }
                (v as f32, v as f32)
            })
            .collect()
    }

    fn groove(bpm: f64, first: f64, secs: f64) -> Vec<(f32, f32)> {
        groove_with(bpm, first, secs, 0.2)
    }

    /// Bright hats on the off-beats louder than the kick: the beat stays on
    /// the kick. (Real tracks that fooled the old phase choice need the
    /// corpus test, `grid_phase_on_the_corpus`.)
    #[test]
    fn loud_off_beat_hats_dont_move_the_beat() {
        let (bpm, first) = (140.0, 0.01);
        let tempo = analyze(groove_with(bpm, first, 40.0, 1.5).into_iter(), 44_100.0)
            .tempo
            .unwrap();
        let period_us = 60e6 / bpm;
        let off = (tempo.grid.beats[0].time_us as f64 - first * 1e6).rem_euclid(period_us);
        let off = off.min(period_us - off);
        assert!(off < 5_000.0, "first beat {off:.0} µs off the kick");
    }

    #[test]
    fn detects_bpm_within_tolerance_on_the_corpus() {
        for (bpm, first) in [
            (100.0, 0.0),
            (124.0, 0.31),
            (128.0, 0.05),
            (140.0, 1.2),
            (150.0, 0.2),
            (174.0, 0.4),
        ] {
            let tempo = analyze(groove(bpm, first, 40.0).into_iter(), 44_100.0)
                .tempo
                .unwrap();
            assert!((tempo.bpm - bpm).abs() < 0.05, "{bpm}: {}", tempo.bpm);
            let period_us = 60e6 / bpm;
            let expected = (first * 1e6) % period_us;
            let beat = tempo.grid.beats[0];
            let off = ((beat.time_us as f64 - expected + period_us / 2.0).rem_euclid(period_us))
                - period_us / 2.0;
            assert!(off.abs() < 5_000.0, "{bpm}: first beat {off:.0} µs off");
            assert_eq!(beat.bar_position, 1);
            assert_eq!(tempo.grid.beats[5].bar_position, 2);
            assert_eq!(beat.bpm_centi, (bpm * 100.0) as u16);
        }
        assert!(
            analyze(groove(128.0, 0.0, 5.0).into_iter(), 44_100.0)
                .tempo
                .is_none(),
            "too short"
        );
    }

    /// Grids against reference grids (`TUNEOX_GRID_CORPUS`, a TSV of
    /// `path<TAB>first_beat_us<TAB>bpm_centi`, e.g. rekordbox's): of the
    /// tracks whose BPM matches, how many have their beats within 10 ms of
    /// the reference, and how many sit half a beat off. Skipped without it.
    #[test]
    #[ignore = "needs TUNEOX_GRID_CORPUS"]
    fn grid_phase_on_the_corpus() {
        let Ok(list) = std::env::var("TUNEOX_GRID_CORPUS") else {
            return;
        };
        let rows: Vec<(String, f64, f64)> = std::fs::read_to_string(list)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let path = f.next()?.to_string();
                let first: f64 = f.next()?.parse().ok()?;
                let bpm: f64 = f.next()?.parse::<f64>().ok()? / 100.0;
                Some((path, first, bpm))
            })
            .collect();
        let per_thread = rows.len().div_ceil(8).max(1);
        // (bpm matched, offset from the reference in beats, path)
        let results: Vec<(bool, f64, String)> = std::thread::scope(|scope| {
            let handles: Vec<_> = rows
                .chunks(per_thread)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .filter_map(|(path, first, bpm)| {
                                let pcm = crate::pcm::TrackPcm::default();
                                crate::decode::decode(std::path::Path::new(path), &pcm, None)
                                    .ok()?;
                                let n = pcm.decoded_frames();
                                let rate = pcm.sample_rate() as f64;
                                let mut env = super::Envelope::new(rate);
                                for i in 0..n as i64 {
                                    let (l, r) = pcm.frame(i, n);
                                    env.push((l + r) * 0.5);
                                }
                                let tempo = super::detect(&env, n as f64 / rate)?;
                                let matched = (tempo.bpm - bpm).abs() < 0.05;
                                let period = 60e6 / bpm;
                                let ours = tempo.grid.beats[0].time_us as f64;
                                let off = ((ours - first) / period).rem_euclid(1.0);
                                Some((matched, off, path.clone()))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        });
        let matched: Vec<_> = results.iter().filter(|r| r.0).collect();
        let near = |off: f64, at: f64, beats: f64| {
            (off - at + 0.5).rem_euclid(1.0) - 0.5 < beats
                && (off - at + 0.5).rem_euclid(1.0) - 0.5 > -beats
        };
        // 10 ms at 128 BPM is about 0.02 beats.
        let on = matched.iter().filter(|r| near(r.1, 0.0, 0.02)).count();
        let half = matched.iter().filter(|r| near(r.1, 0.5, 0.04)).count();
        for r in matched.iter().filter(|r| near(r.1, 0.5, 0.04)) {
            eprintln!("half a beat off: {}", r.2);
        }
        let pct = |n: usize| 100.0 * n as f64 / matched.len().max(1) as f64;
        // On the 449-track rekordbox corpus: 84.4 % on the beat, 5.1 % half
        // a beat off (82.3 % and 7.2 % before the band vote).
        assert!(pct(on) >= 80.0, "regressed: {:.1}% on the beat", pct(on));
        eprintln!(
            "{} decoded, {} with the BPM matching: on the beat {:.1}%, half a beat off {:.1}%, other {:.1}%",
            results.len(),
            matched.len(),
            pct(on),
            pct(half),
            pct(matched.len() - on - half)
        );
    }
}
