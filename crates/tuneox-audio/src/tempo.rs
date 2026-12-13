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
    /// Per band: sum and sum of squares of the log energy over hops.
    level_sum: [f64; 8],
    level_squares: [f64; 8],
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
            level_sum: [0.0; 8],
            level_squares: [0.0; 8],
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
                self.level_sum[i] += e;
                self.level_squares[i] += e * e;
                self.last[i] = e;
                self.energy[i] = 0.0;
            }
            self.onsets.push(rise.iter().sum());
            self.bands.push(rise);
        }
    }
}

/// A track's sound as 24 numbers, for finding similar tracks: per onset
/// band, its level relative to the others (timbre), how much it varies
/// (dynamics) and its share of the onsets (rhythm). Compare after
/// standardising each dimension over the library.
pub(crate) fn embedding(envelope: &Envelope) -> Option<Vec<f32>> {
    let hops = envelope.onsets.len();
    if hops < (ENVELOPE_RATE * 8.0) as usize {
        return None;
    }
    let n = hops as f64;
    let mean = envelope.level_sum.map(|s| s / n);
    let overall = mean.iter().sum::<f64>() / 8.0;
    let spread: Vec<f64> = (0..8)
        .map(|b| {
            (envelope.level_squares[b] / n - mean[b] * mean[b])
                .max(0.0)
                .sqrt()
        })
        .collect();
    let mut onsets = [0f64; 8];
    for hop in &envelope.bands {
        for (o, &v) in onsets.iter_mut().zip(hop) {
            *o += v as f64;
        }
    }
    let total = onsets.iter().sum::<f64>().max(1e-9);
    let mut out: Vec<f32> = mean.iter().map(|m| (m - overall) as f32).collect();
    out.extend(spread.iter().map(|&s| s as f32));
    out.extend(onsets.iter().map(|&o| (o / total) as f32));
    Some(out)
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

    // Coarse: autocorrelation over the fold range. Each beat lag is helped
    // by its half, double, bar and two bars, so the pulse wins over its
    // off-beats and over a dotted-eighth (4/3) pulse. On GiantSteps tempo:
    // within 4 % of the labels on 92 % of 539 clips (80 % counting only the
    // beat and its half and double).
    let lag = |bpm: f64| ENVELOPE_RATE * 60.0 / bpm;
    let ac = |l: f64| -> f64 {
        let l = (l.round() as usize).min(env.len());
        env.iter().zip(&env[l..]).map(|(a, b)| (a * b) as f64).sum()
    };
    let (mut best, mut best_score) = (0.0, f64::MIN);
    let mut bpm = MIN_BPM;
    while bpm < MIN_BPM * 2.0 {
        let l = lag(bpm);
        let score = ac(l) + 0.5 * (ac(2.0 * l) + ac(l / 2.0)) + ac(4.0 * l) + 0.5 * ac(8.0 * l);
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
    if let Some(grid) = variable_grid(&env, period, phase, duration_secs) {
        return Some(Tempo { bpm: fine, grid });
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

/// Window for local tempo, in hops (30 s), and its step (15 s).
const WINDOW: usize = (ENVELOPE_RATE * 30.0) as usize;
const WINDOW_STEP: usize = WINDOW / 2;

/// A grid that follows the tempo, when it really changes: in 30 s windows
/// the local tempo (±8 % of `period`'s) must fit the onsets clearly better
/// (×1.25) than the track's and differ from it by over 2 %, in two windows
/// running. Beats then step at each window's tempo from `phase`. `None`
/// for a steady track, which keeps its constant grid.
fn variable_grid(env: &[f32], period: f64, phase: f64, duration_secs: f64) -> Option<BeatGrid> {
    let global = ENVELOPE_RATE * 60.0 / period;
    let lag = |bpm: f64| ENVELOPE_RATE * 60.0 / bpm;
    // (centre hop, local BPM) per window.
    let mut local = Vec::new();
    let mut moved = 0;
    let mut start = 0;
    while start + WINDOW <= env.len() {
        let slice = &env[start..start + WINDOW];
        let at_global = comb(slice, period).0.max(1e-9);
        let (mut best, mut best_score) = (global, at_global);
        let mut bpm = global * 0.92;
        while bpm <= global * 1.08 {
            let score = comb(slice, lag(bpm)).0;
            if score > best_score {
                (best, best_score) = (bpm, score);
            }
            bpm += 0.05;
        }
        let off = best_score > 1.25 * at_global && (best / global - 1.0).abs() > 0.02;
        moved = if off {
            moved + 1
        } else {
            moved.max(1) - 1 + (moved > 1) as usize
        };
        if off && moved >= 2 {
            moved = 99;
        }
        local.push(((start + WINDOW / 2) as f64, if off { best } else { global }));
        start += WINDOW_STEP;
    }
    if moved < 99 {
        return None;
    }
    let tempo_at = |hop: f64| {
        local
            .iter()
            .min_by(|a, b| (a.0 - hop).abs().total_cmp(&(b.0 - hop).abs()))
            .map_or(global, |w| w.1)
    };
    let mut t = phase - (phase / period).floor() * period;
    let mut beats = Vec::new();
    let end = duration_secs * ENVELOPE_RATE;
    while t <= end {
        let bpm = tempo_at(t);
        beats.push(Beat {
            time_us: (t / ENVELOPE_RATE * 1e6).round() as i64,
            bar_position: (beats.len() % 4) as u8 + 1,
            bpm_centi: (bpm * 100.0).round() as u16,
        });
        t += lag(bpm);
    }
    Some(BeatGrid { beats })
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

    #[test]
    fn detects_tempo_changes_into_a_variable_grid() {
        // A minute at 120 BPM, then a minute at 128.
        let mut audio = groove(120.0, 0.0, 60.0);
        audio.extend(groove(128.0, 0.0, 60.0));
        let tempo = analyze(audio.into_iter(), 44_100.0).tempo.unwrap();
        let beats = &tempo.grid.beats;
        let near = |at: f64| {
            beats
                .iter()
                .min_by_key(|b| (b.time_us - (at * 1e6) as i64).abs())
                .unwrap()
        };
        assert_eq!(near(20.0).bpm_centi, 12000, "first half");
        assert_eq!(near(100.0).bpm_centi, 12800, "second half");
        // The beats sit on the kicks in both halves (within 15 ms).
        for kick in [
            10.0,
            40.0,
            60.0 + 30.0 * 60.0 / 128.0,
            60.0 + 100.0 * 60.0 / 128.0,
        ] {
            let off = (near(kick).time_us - (kick * 1e6) as i64).abs();
            assert!(off < 15_000, "beat {off} µs from the kick at {kick} s");
        }
        // A steady track keeps a constant grid.
        let steady = analyze(groove(124.0, 0.3, 120.0).into_iter(), 44_100.0)
            .tempo
            .unwrap();
        assert!(steady.grid.beats.iter().all(|b| b.bpm_centi == 12400));
    }

    /// Bright hats on the off-beats louder than the kick: the beat stays on
    /// the kick. (Real tracks that fooled the old phase choice need the
    /// corpus test, `grid_phase_on_the_corpus`.)
    #[test]
    fn a_dotted_eighth_riff_doesnt_take_the_tempo() {
        // A loud stab every three sixteenths over a 128 BPM four-on-the-floor:
        // its pulse is 4/3 of the beat (~171 BPM).
        let (bpm, rate) = (128.0, 44_100.0);
        let stab = 0.75 * 60.0 / bpm;
        let samples = groove(bpm, 0.0, 40.0)
            .into_iter()
            .enumerate()
            .map(|(i, (l, r))| {
                let since = (i as f64 / rate) % stab;
                let v = 1.2 * (-since * 40.0).exp() * (std::f64::consts::TAU * 220.0 * since).sin();
                (l + v as f32, r + v as f32)
            });
        let tempo = analyze(samples, rate).tempo.unwrap();
        assert!((tempo.bpm - bpm).abs() < 0.05, "{}", tempo.bpm);
    }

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
                                if tempo
                                    .grid
                                    .beats
                                    .windows(2)
                                    .any(|w| w[0].bpm_centi != w[1].bpm_centi)
                                {
                                    eprintln!("variable grid: {path}");
                                }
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
        // The checklist's bar: within 5 ms (0.01 beat is ~5 ms at 128 BPM).
        let tight = matched.iter().filter(|r| near(r.1, 0.0, 0.01)).count();
        eprintln!("within ~5 ms of the reference beat: {:.1}%", pct(tight));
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
