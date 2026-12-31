//! Constant-tempo BPM and beat grid detection from an onset envelope.

use tuneox_core::{Beat, BeatGrid};

use crate::analyze::Biquad;

/// Onset envelope frames per second.
pub(crate) const ENVELOPE_RATE: f64 = 400.0;
/// Frames per second of the low-band envelope that places the beat.
const FINE_RATE: f64 = 2000.0;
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
    /// Onset strength of the four low bands (30–600 Hz) summed, every
    /// 1/[`FINE_RATE`] s: places the beat to the millisecond.
    pub(crate) fine: Vec<f32>,
    /// Energy at 30–150 Hz per [`FINE_RATE`] hop: how loud the kick is, which
    /// the log onsets hide.
    low: Vec<f32>,
    /// Energy at 1.2–5 kHz per hop: with `low`, where the arrangement changes.
    high: Vec<f32>,
    fine_hop: f64,
    fine_next: f64,
    fine_energy: [f64; 4],
    fine_last: [f64; 4],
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
            fine: Vec::new(),
            low: Vec::new(),
            high: Vec::new(),
            fine_hop: rate / FINE_RATE,
            fine_next: rate / FINE_RATE,
            fine_energy: [0.0; 4],
            fine_last: [0.0; 4],
            level_sum: [0.0; 8],
            level_squares: [0.0; 8],
        }
    }

    fn samples_per_hop(&self, rate: f64) -> f64 {
        self.hop * ENVELOPE_RATE / rate
    }

    pub(crate) fn push(&mut self, x: f32) {
        for (i, (e, [hp, lp])) in self.energy.iter_mut().zip(&mut self.filters).enumerate() {
            let y = lp.process(hp.process(x as f64));
            *e += y * y;
            if i < 4 {
                self.fine_energy[i] += y * y;
            }
        }
        self.n += 1;
        if self.n as f64 >= self.fine_next {
            self.fine_next += self.fine_hop;
            self.low
                .push((self.fine_energy[0] + self.fine_energy[1]) as f32);
            let mut rise = 0f32;
            for i in 0..4 {
                let e = (1.0 + 1e4 * self.fine_energy[i]).ln();
                rise += (e - self.fine_last[i]).max(0.0) as f32;
                self.fine_last[i] = e;
                self.fine_energy[i] = 0.0;
            }
            self.fine.push(rise);
        }
        if self.n as f64 >= self.next {
            self.next += self.hop;
            self.high.push((self.energy[5] + self.energy[6]) as f32);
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
    // The envelope is mostly zero between onsets: the searches below add
    // up only its onsets (the same sums, in the same order).
    let hits = onsets_of(&env);

    // Coarse: autocorrelation over the fold range. Each beat lag is helped
    // by its half, double, bar and two bars, so the pulse wins over its
    // off-beats and over a dotted-eighth (4/3) pulse. On GiantSteps tempo:
    // within 4 % of the labels on 92 % of 539 clips (80 % counting only the
    // beat and its half and double).
    let lag = |bpm: f64| ENVELOPE_RATE * 60.0 / bpm;
    let ac = |l: f64| -> f64 {
        let l = l.round() as usize;
        hits.iter()
            .take_while(|&&(i, _)| (i as usize) + l < env.len())
            .map(|&(i, a)| (a * env[i as usize + l]) as f64)
            .sum()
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

    // A dotted riff's pulse is 2/3 of the beat, and can outscore it. Eight of
    // its pulses are three bars, eight beats are two: riffs repeat after two.
    // On 516 tracks with rekordbox's BPM the one real case scores 1.9 times
    // the pulse here, and no other track over 0.6.
    let two_bars = |bpm: f64| {
        (-4..=4)
            .map(|i| ac(8.0 * lag(bpm * (1.0 + i as f64 / 1000.0))))
            .fold(0.0, f64::max)
    };
    let dotted = best * 1.5;
    if dotted < MIN_BPM * 2.0 && two_bars(dotted) > 1.25 * two_bars(best) {
        best = dotted;
    }

    // Fine: the comb's sharpness (best phase bin) over ±1.5 %, 0.005 BPM steps.
    let (mut fine, mut fine_score) = (best, f64::MIN);
    let mut bpm = best * 0.985;
    while bpm <= best * 1.015 {
        let score = comb(&hits, 0, lag(bpm));
        if score > fine_score {
            (fine, fine_score) = (bpm, score);
        }
        bpm += 0.005;
    }
    // rekordbox's grids are mostly whole BPMs: snap when it fits as well.
    let whole = fine.round();
    if (whole - fine).abs() < 0.1 && comb(&hits, 0, lag(whole)) >= 0.9 * fine_score {
        fine = whole;
    }

    let period = lag(fine);
    let phase = place_beat(envelope, period / ENVELOPE_RATE * 1000.0) / 1000.0 * ENVELOPE_RATE;
    if let Some(mut grid) = variable_grid(&hits, env.len(), period, phase, duration_secs) {
        // `fine` was the best single tempo for a track without one: say what
        // the grid plays at.
        let bpm = grid
            .average_bpm()
            .map_or(fine, |b| (b * 100.0).round() / 100.0);
        number_bars(envelope, &mut grid);
        return Some(Tempo { bpm, grid });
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
        beats.push(Beat {
            time_us: time.round() as i64,
            bar_position: 1,
            bpm_centi,
        });
        i += 1;
    }
    let mut grid = BeatGrid { beats };
    number_bars(envelope, &mut grid);
    Some(Tempo { bpm: fine, grid })
}

/// Numbers the beats 1–4. Drops, breaks and the like start on a downbeat, so
/// the beat of the bar where the sound changes most is beat 1. The first beat
/// is beat 1 on 86 % of rekordbox's grids, and stays it unless another one has
/// clearly more of the change (see `bars_on_the_corpus`).
fn number_bars(envelope: &Envelope, grid: &mut BeatGrid) {
    /// How much more of the change (0–1) another beat needs.
    const CLEARLY: f64 = 0.37;
    let share = change_by_beat(envelope, &grid.beats);
    let best = (0..4).fold(0, |a, b| if share[b] > share[a] { b } else { a });
    let downbeat = if share[best] > share[0] + CLEARLY {
        best
    } else {
        0
    };
    for (i, beat) in grid.beats.iter_mut().enumerate() {
        beat.bar_position = ((i + 4 - downbeat) % 4) as u8 + 1;
    }
}

/// The track's 24 biggest changes in sound, by the beat (counted from the
/// first, modulo 4) they happen on: each one's share of the total. A change is
/// how far the lows and highs of the 8 beats from a beat differ from those of
/// the 8 before it.
fn change_by_beat(envelope: &Envelope, beats: &[Beat]) -> [f64; 4] {
    const SPAN: usize = 8;
    const CHANGES: usize = 24;
    /// Fewer than this say nothing: one stray change shouldn't move the bars.
    const ENOUGH: usize = 4;
    /// About 2 dB, in log energy: a steady loop has no changes to go by.
    const AUDIBLE: f64 = 0.5;
    let n = beats.len();
    if n < 4 * SPAN {
        return [0.0; 4];
    }
    let mut change = vec![0f64; n];
    for (energy, rate) in [(&envelope.low, FINE_RATE), (&envelope.high, ENVELOPE_RATE)] {
        // From 10 ms before the beat, for hits that land a little early.
        let at = |i: usize| {
            let us = beats.get(i).map_or(i64::MAX, |b| b.time_us - 10_000);
            ((us.max(0) as f64 / 1e6 * rate) as usize).min(energy.len())
        };
        let mut level: Vec<f64> = (0..n)
            .map(|i| {
                let hops = &energy[at(i)..at(i + 1)];
                let sum: f64 = hops.iter().map(|&v| v as f64).sum();
                // Per sample, or the floor below would depend on the hop.
                (1e-7 + sum / hops.len().max(1) as f64 / envelope.samples_per_hop(rate)).ln()
            })
            .collect();
        // Silence is only so far below the music, or it'd be the only change.
        let mut sorted = level.clone();
        sorted.sort_by(f64::total_cmp);
        let floor = sorted[n / 2] - 6.0;
        level.iter_mut().for_each(|v| *v = v.max(floor));
        let mean = level.iter().sum::<f64>() / n as f64;
        let spread = (level.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
        for i in SPAN..n - SPAN {
            let before: f64 = level[i - SPAN..i].iter().sum();
            let after: f64 = level[i..i + SPAN].iter().sum();
            let by = (after - before).abs() / SPAN as f64;
            if by > AUDIBLE {
                change[i] += by / (spread + 1e-9);
            }
        }
    }
    // Only the peak of each change: the biggest within 3 beats.
    let mut peaks: Vec<usize> = (0..n)
        .filter(|&i| {
            let near = &change[i.saturating_sub(3)..(i + 4).min(n)];
            change[i] > 0.0 && near.iter().all(|&c| c <= change[i])
        })
        .collect();
    peaks.sort_by(|&a, &b| change[b].total_cmp(&change[a]));
    peaks.truncate(CHANGES);
    if peaks.len() < ENOUGH {
        return [0.0; 4];
    }
    let mut share = [0f64; 4];
    for &i in &peaks {
        share[i % 4] += change[i];
    }
    let total = share.iter().sum::<f64>() + 1e-9;
    share.map(|s| s / total)
}

/// Window for local tempo, in hops (30 s), and its step (15 s).
const WINDOW: usize = (ENVELOPE_RATE * 30.0) as usize;
const WINDOW_STEP: usize = WINDOW / 2;

/// A grid that follows the tempo, when it really changes: in 30 s windows
/// the local tempo (±8 % of `period`'s) must fit the onsets clearly better
/// (×1.25) than the track's and differ from it by over 2 %, in two windows
/// running. Beats then step at each window's tempo from `phase`. `None`
/// for a steady track, which keeps its constant grid.
fn variable_grid(
    hits: &[(u32, f32)],
    len: usize,
    period: f64,
    phase: f64,
    duration_secs: f64,
) -> Option<BeatGrid> {
    let global = ENVELOPE_RATE * 60.0 / period;
    let lag = |bpm: f64| ENVELOPE_RATE * 60.0 / bpm;
    // (centre hop, local BPM) per window.
    let mut local = Vec::new();
    let mut moved = 0;
    let mut start = 0;
    while start + WINDOW <= len {
        let from = hits.partition_point(|&(i, _)| (i as usize) < start);
        let to = hits.partition_point(|&(i, _)| (i as usize) < start + WINDOW);
        let slice = &hits[from..to];
        let at_global = comb(slice, start as u32, period).max(1e-9);
        let (mut best, mut best_score) = (global, at_global);
        let mut bpm = global * 0.92;
        while bpm <= global * 1.08 {
            let score = comb(slice, start as u32, lag(bpm));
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

/// Where the beat falls within the beat period (ms from the start, at
/// [`ENVELOPE_RATE`]'s hop times): the peak, smoothed over 5 ms, of the
/// track's onsets folded at the beat period in 1 ms bins: the low bands
/// (30–600 Hz, at 0.5 ms) count four times, 600 Hz–1.2 kHz once, then less
/// up to the hi-hats, which count against (they mostly sit off the beat).
/// Fitted on 438 rekordbox grids: 81 % of beats within 5 ms of
/// rekordbox's (was 77 % with the summed-band comb and a band vote), 3 %
/// half a beat off (was 5 %).
///
/// When the off-beat scores nearly as high, the hit with clearly more low end
/// is the kick. On the same grids that moves two tracks, both onto
/// rekordbox's beat, for any `NEAR` from 0.7 to 0.85.
fn place_beat(envelope: &Envelope, period_ms: f64) -> f64 {
    const HIGH: [f64; 4] = [1.0, 0.5, 0.3, -0.3];
    /// How near the off-beat's score has to be to the best one's.
    const NEAR: f64 = 0.8;
    /// How much more low end the off-beat then needs.
    const LOUDER: f64 = 2.0;
    let bins = (period_ms.round() as usize).max(8);
    // `env` folded into `bins`, divided by its mean.
    let fold = |env: &[f32], rate: f64| {
        let mut hist = vec![0f64; bins];
        for (i, &v) in env.iter().enumerate() {
            let frac = (i as f64 / rate * 1000.0 / period_ms).fract();
            hist[(frac * bins as f64) as usize % bins] += v as f64;
        }
        let mean = hist.iter().sum::<f64>() / bins as f64 + 1e-9;
        hist.iter_mut().for_each(|h| *h /= mean);
        hist
    };
    let low = fold(
        &highpass(&envelope.fine, (FINE_RATE * 0.25) as usize),
        FINE_RATE,
    );
    let mut sum: Vec<f64> = low.iter().map(|v| 4.0 * v).collect();
    for (b, w) in (4..8).zip(HIGH) {
        let band: Vec<f32> = envelope.bands.iter().map(|x| x[b]).collect();
        let band = fold(
            &highpass(&band, (ENVELOPE_RATE * 0.25) as usize),
            ENVELOPE_RATE,
        );
        sum.iter_mut().zip(band).for_each(|(s, v)| *s += w * v);
    }
    let smoothed = |j: usize| (0..5).map(|k| sum[(j + bins + k - 2) % bins]).sum::<f64>();
    let strongest = |from: usize, len: usize| {
        (from..from + len)
            .map(|j| j % bins)
            .max_by(|&a, &b| smoothed(a).total_cmp(&smoothed(b)))
            .unwrap_or(0)
    };
    let mut best = strongest(0, bins);
    // The strongest hit within an eighth of a beat of the off-beat.
    let off_beat = strongest(best + bins / 2 - bins / 8, bins / 4 + 1);
    if smoothed(off_beat) >= NEAR * smoothed(best) {
        let low = fold(&envelope.low, FINE_RATE);
        // Over the 90 ms from the hit.
        let loudness = |j: usize| {
            let len = (90.0 / period_ms * bins as f64) as usize;
            (j..j + len).map(|k| low[k % bins]).sum::<f64>()
        };
        if loudness(off_beat) > LOUDER * loudness(best) {
            best = off_beat;
        }
    }
    ((best as f64 + 0.5) / bins as f64 * period_ms + 2.0).rem_euclid(period_ms)
}

/// The non-zero hops of `env`: (hop, value).
fn onsets_of(env: &[f32]) -> Vec<(u32, f32)> {
    env.iter()
        .enumerate()
        .filter(|&(_, &v)| v != 0.0)
        .map(|(i, &v)| (i as u32, v))
        .collect()
}

/// Weight of the best phase-histogram bin of the onsets `hits` (hops,
/// counted from `start`) folded at `period` (hops): how sharply the onsets
/// line up at that period.
fn comb(hits: &[(u32, f32)], start: u32, period: f64) -> f64 {
    const BINS: usize = 96;
    let mut hist = [0f64; BINS];
    for &(i, v) in hits {
        let frac = ((i - start) as f64 / period).fract();
        hist[(frac * BINS as f64) as usize % BINS] += v as f64;
    }
    let at = |i: isize| hist[i.rem_euclid(BINS as isize) as usize];
    // Smooth over three bins so a beat split between two still counts.
    (0..BINS as isize)
        .map(|i| at(i - 1) + at(i) + at(i + 1))
        .fold(f64::MIN, f64::max)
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
        // The BPM shown for the track is the grid's, not the first guess.
        assert!((tempo.bpm - tempo.grid.average_bpm().unwrap()).abs() < 0.01);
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
    fn a_riff_over_two_bars_doesnt_take_the_tempo() {
        // A stab every three sixteenths that starts over every two bars, over
        // a 150 BPM kick: every other stab is a pulse at 2/3 of it (100 BPM).
        let (bpm, rate) = (150.0, 44_100.0);
        let beat = 60.0 / bpm;
        let samples = groove_with(bpm, 0.0, 60.0, 0.0)
            .into_iter()
            .enumerate()
            .map(|(i, (l, r))| {
                let since = (i as f64 / rate) % (8.0 * beat) % (0.75 * beat);
                let stab = [220.0, 440.0, 900.0, 1800.0, 3500.0]
                    .iter()
                    .map(|f| 0.2 * (std::f64::consts::TAU * f * since).sin())
                    .sum::<f64>();
                let v = (stab * (-since * 40.0).exp()) as f32;
                (l + v, r + v)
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

    /// A bright stab on the off-beat, with a little low end, scores as high as
    /// the kick: the kick has the low end.
    #[test]
    fn a_loud_off_beat_stab_doesnt_take_the_beat_from_the_kick() {
        let (bpm, first, rate) = (130.0, 0.2, 44_100.0);
        let period = 60.0 / bpm;
        let stab = |since: f64| {
            if since < 0.0 {
                return 0.0;
            }
            [90.0, 220.0, 440.0, 900.0, 1800.0, 3500.0]
                .iter()
                .map(|f| 0.12 * (2.0 * std::f64::consts::PI * f * since).sin())
                .sum::<f64>()
                * (-since * 30.0).exp()
        };
        let track = groove_with(bpm, first, 40.0, 0.0)
            .into_iter()
            .enumerate()
            .map(|(i, (l, _))| {
                let t = i as f64 / rate - first;
                let v = l + stab(t.rem_euclid(period) - period / 2.0) as f32;
                (v, v)
            });
        let tempo = analyze(track, rate).tempo.unwrap();
        let period_us = 60e6 / bpm;
        let off = (tempo.grid.beats[0].time_us as f64 - first * 1e6).rem_euclid(period_us);
        let off = off.min(period_us - off);
        assert!(off < 10_000.0, "first beat {off:.0} µs off the kick");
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

    /// A one-beat pickup before the first bar: the bars start where the
    /// arrangement changes, not on the first beat.
    #[test]
    fn bars_start_where_the_arrangement_changes() {
        let (bpm, rate) = (128.0, 44_100.0);
        let period = 60.0 / bpm;
        // 16 beats loud, 16 quiet and so on, counting from `pickup`.
        let track = |pickup: f64| {
            let mix = groove(bpm, 0.0, 90.0)
                .into_iter()
                .enumerate()
                .map(move |(i, (l, r))| {
                    let beat = i as f64 / rate / period - pickup;
                    let loud = (beat / 16.0).floor() as i64 % 2 == 0;
                    let gain = if loud { 1.0 } else { 0.3 };
                    (l * gain, r * gain)
                });
            analyze(mix, rate).tempo.unwrap().grid.beats
        };
        // A loop that never changes keeps its first beat as beat 1.
        let steady = analyze(groove(bpm, 0.0, 90.0).into_iter(), rate);
        assert_eq!(steady.tempo.unwrap().grid.beats[0].bar_position, 1);
        for (pickup, first) in [(0.0, 1), (1.0, 4), (3.0, 2)] {
            let beats = track(pickup);
            assert_eq!(beats[0].bar_position, first, "{pickup} beats of pickup");
            assert_eq!(beats[pickup as usize].bar_position, 1);
        }
    }

    /// Bars against rekordbox's: like `grid_phase_on_the_corpus`, with the
    /// first beat's bar position as a fourth column (`TUNEOX_BAR_CORPUS`).
    /// Only tracks whose beats match count.
    /// On 416 of them: 26 fixed and 5 broken against calling the first beat
    /// beat 1 (12 and 0 on the 126 the numbers weren't chosen on).
    #[test]
    #[ignore = "needs TUNEOX_BAR_CORPUS"]
    fn bars_on_the_corpus() {
        let Ok(list) = std::env::var("TUNEOX_BAR_CORPUS") else {
            return;
        };
        let text = std::fs::read_to_string(list).unwrap();
        let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
        // (right with the first beat as beat 1, right now, path)
        let results: Vec<(bool, bool, &str)> = std::thread::scope(|scope| {
            let handles: Vec<_> = rows
                .chunks(rows.len().div_ceil(7).max(1))
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .filter_map(|r| {
                                let num = |i: usize| r[i].parse::<f64>().unwrap();
                                let pcm = crate::pcm::TrackPcm::default();
                                crate::decode::decode(std::path::Path::new(r[0]), &pcm, None)
                                    .ok()?;
                                let n = pcm.decoded_frames();
                                let rate = pcm.sample_rate() as f64;
                                let mut env = super::Envelope::new(rate);
                                for i in 0..n as i64 {
                                    let (l, r) = pcm.frame(i, n);
                                    env.push((l + r) * 0.5);
                                }
                                let tempo = super::detect(&env, n as f64 / rate)?;
                                let bpm = num(2) / 100.0;
                                let beats = &tempo.grid.beats;
                                // Beats from rekordbox's first to ours.
                                let gap = (beats[0].time_us as f64 - num(1)) * bpm / 60e6;
                                if (tempo.bpm - bpm).abs() >= 0.05
                                    || (gap - gap.round()).abs() > 0.1
                                {
                                    return None;
                                }
                                let theirs =
                                    (num(3) as i64 - 1 + gap.round() as i64).rem_euclid(4) + 1;
                                Some((theirs == 1, theirs == beats[0].bar_position as i64, r[0]))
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
        for r in results.iter().filter(|r| r.0 && !r.1) {
            eprintln!("newly wrong: {}", r.2);
        }
        let count = |f: fn(&(bool, bool, &str)) -> bool| results.iter().filter(|r| f(r)).count();
        let (before, after) = (count(|r| r.0), count(|r| r.1));
        eprintln!(
            "{} tracks: first beat is beat 1 on {before}, detected right on {after} ({} fixed, {} broken)",
            results.len(),
            count(|r| !r.0 && r.1),
            count(|r| r.0 && !r.1),
        );
        assert!(after >= before, "worse than calling the first beat beat 1");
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
        // (bpm matched, offset from the reference in beats, beat in ms, path)
        let results: Vec<(bool, f64, f64, String)> = std::thread::scope(|scope| {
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
                                Some((matched, off, period / 1e3, path.clone()))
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
            eprintln!("half a beat off: {}", r.3);
        }
        let pct = |n: usize| 100.0 * n as f64 / matched.len().max(1) as f64;
        // On the 444-track rekordbox corpus: 86.8 % on the beat, 3.0 % half
        // a beat off, 82.2 % within 5 ms (83.8 %, 5.5 % and 73.1 % within
        // 0.01 beat with the summed-band comb and band vote).
        assert!(pct(on) >= 80.0, "regressed: {:.1}% on the beat", pct(on));
        // The checklist's bar: within 5 ms.
        let tight = matched.iter().filter(|r| near(r.1, 0.0, 5.0 / r.2)).count();
        eprintln!("within 5 ms of the reference beat: {:.1}%", pct(tight));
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
