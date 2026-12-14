//! Vocal detection: a small linear model over per-frame features, trained
//! on rekordbox's own vocal analysis of 24 tracks.
//!
//! Per ~46 ms frame (the frame rekordbox's PVDI uses): the spectrum's shape
//! from a 1024-point FFT of the mono signal at ~22 kHz (12 cepstral
//! coefficients over 24 log-spaced bands, five band levels, flatness and
//! flux over 1–5 kHz, loudness), and from the ~5.5 kHz signal key
//! detection keeps, the strongest pitch autocorrelation peak and how far
//! the pitch moved. Features are normalised per track; a beat's mean and
//! spread of each, and those over the bar around it, are weighed into a
//! vocal probability, then smoothed over a bar.
//!
//! Held out track by track it agrees with rekordbox on 72 % of beats
//! (F1 0.70); the rule it replaced, pitched frames whose pitch moves, on
//! 61 % (F1 0.33), missing most rap and chopped vocals.
//!
//! ponytail: trained on 24 tracks of house, garage and techno; refit
//! `WEIGHTS` on more of rekordbox's analysis if other genres read badly.
//! An ML separator (or stems, S03) would do better.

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
/// Smoothing window over beats (odd), the longest gap bridged (a breath
/// between lines) and the shortest region kept.
const SMOOTH_BEATS: usize = 5;
const MAX_GAP_BEATS: usize = 4;
const MIN_REGION_BEATS: usize = 4;

/// Spectral features per frame, then the pitch peak and pitch move.
const SPECTRAL: usize = 20;
pub const FEATURES: usize = SPECTRAL + 2;
const FFT: usize = 1024;
/// Rate the spectral features are taken at, roughly.
const SPECTRAL_RATE: f64 = 22050.0;

/// Features per frame of `frame_secs`.
#[derive(Debug, Clone, PartialEq)]
pub struct VocalFrames {
    pub frame_secs: f64,
    pub features: Vec<[f32; FEATURES]>,
}

impl VocalFrames {
    /// `spectral` frames from [`VocalInput`] with the pitch frames of
    /// [`pitch`] (the key signal) beside them.
    pub(crate) fn new(spectral: Vec<[f32; SPECTRAL]>, pitch: (Vec<[f32; 2]>, f64)) -> Self {
        let (pitch, frame_secs) = pitch;
        let features = spectral
            .iter()
            .zip(&pitch)
            .map(|(s, p)| {
                std::array::from_fn(|i| if i < SPECTRAL { s[i] } else { p[i - SPECTRAL] })
            })
            .collect();
        Self {
            frame_secs,
            features,
        }
    }
}

/// Collects spectral features from the full-rate mono signal as it's
/// analysed: low-passed, decimated to ~22 kHz, one FFT per frame.
pub(crate) struct VocalInput {
    filters: [Biquad; 2],
    step: usize,
    phase: usize,
    hop: usize,
    buf: Vec<f32>,
    window: Vec<f32>,
    fft: Fft,
    /// Per bin: its log band (0–23), its level band (0–4), or none.
    band: Vec<Option<u8>>,
    level: Vec<Option<u8>>,
    /// Bins 1–5 kHz.
    high: std::ops::Range<usize>,
    last_high: Option<Vec<f32>>,
    /// The cepstrum's cosines, [coefficient][band].
    dct: [[f64; 24]; 12],
    re: Vec<f32>,
    im: Vec<f32>,
    frames: Vec<[f32; SPECTRAL]>,
}

impl VocalInput {
    pub(crate) fn new(rate: f64) -> Self {
        let step = (rate / SPECTRAL_RATE).round().max(1.0) as usize;
        let r = rate / step as f64;
        let hz = |k: usize| k as f64 * r / FFT as f64;
        let edges: Vec<f64> = (0..=24)
            .map(|i| 150.0 * (10000.0f64 / 150.0).powf(i as f64 / 24.0))
            .collect();
        const LEVELS: [(f64, f64); 5] = [
            (200.0, 500.0),
            (500.0, 1000.0),
            (1000.0, 2000.0),
            (2000.0, 4000.0),
            (4000.0, 8000.0),
        ];
        let bins = FFT / 2 + 1;
        let first = (0..bins).find(|&k| hz(k) >= 1000.0).unwrap_or(bins);
        let end = (0..bins).find(|&k| hz(k) >= 5000.0).unwrap_or(bins);
        Self {
            filters: std::array::from_fn(|_| Biquad::lowpass(rate, r * 0.45)),
            step,
            phase: 0,
            hop: (r * FRAME_SECS).round() as usize,
            buf: Vec::new(),
            window: (0..FFT)
                .map(|i| {
                    (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (FFT - 1) as f64).cos()) as f32
                })
                .collect(),
            fft: Fft::new(FFT),
            band: (0..bins)
                .map(|k| {
                    edges
                        .windows(2)
                        .position(|e| (e[0]..e[1]).contains(&hz(k)))
                        .map(|b| b as u8)
                })
                .collect(),
            level: (0..bins)
                .map(|k| {
                    LEVELS
                        .iter()
                        .position(|(a, b)| (*a..*b).contains(&hz(k)))
                        .map(|b| b as u8)
                })
                .collect(),
            high: first..end,
            last_high: None,
            dct: std::array::from_fn(|c| {
                std::array::from_fn(|b| {
                    (std::f64::consts::PI / 24.0 * (b as f64 + 0.5) * (c + 1) as f64).cos()
                })
            }),
            re: vec![0.0; FFT],
            im: vec![0.0; FFT],
            frames: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, x: f32) {
        let y = self.filters.iter_mut().fold(x as f64, |y, f| f.process(y));
        if self.phase == 0 {
            self.buf.push(y as f32);
            if self.buf.len() == self.hop {
                self.frame();
                self.buf.clear();
            }
        }
        self.phase += 1;
        if self.phase == self.step {
            self.phase = 0;
        }
    }

    fn frame(&mut self) {
        let (re, im) = (&mut self.re, &mut self.im);
        re.fill(0.0);
        im.fill(0.0);
        for ((r, &x), &w) in re.iter_mut().zip(&self.buf).zip(&self.window) {
            *r = x * w;
        }
        self.fft.run(re, im);
        let power: Vec<f64> = (0..=FFT / 2)
            .map(|k| (re[k] as f64).powi(2) + (im[k] as f64).powi(2) + 1e-10)
            .collect();
        let mut bands = [0f64; 24];
        let mut levels = [0f64; 5];
        for (k, &p) in power.iter().enumerate() {
            if let Some(b) = self.band[k] {
                bands[b as usize] += p;
            }
            if let Some(b) = self.level[k] {
                levels[b as usize] += p;
            }
        }
        let total = power.iter().sum::<f64>().ln();
        let log_bands = bands.map(|e| (e + 1e-10).ln());
        let mean = log_bands.iter().sum::<f64>() / 24.0;
        let mut f = [0f32; SPECTRAL];
        for (c, out) in f.iter_mut().take(12).enumerate() {
            *out = log_bands
                .iter()
                .zip(&self.dct[c])
                .map(|(e, cos)| (e - mean) * cos)
                .sum::<f64>() as f32;
        }
        for (j, e) in levels.iter().enumerate() {
            f[12 + j] = (e.ln() - total) as f32;
        }
        let high = &power[self.high.clone()];
        let logs: Vec<f32> = high.iter().map(|p| p.ln() as f32).collect();
        let n = high.len().max(1) as f64;
        let log_mean = logs.iter().map(|&v| v as f64).sum::<f64>() / n;
        f[17] = (log_mean.exp() / (high.iter().sum::<f64>() / n)) as f32;
        f[18] = self.last_high.as_ref().map_or(0.0, |last| {
            logs.iter()
                .zip(last)
                .map(|(a, b)| (a - b).max(0.0))
                .sum::<f32>()
                / n as f32
        });
        f[19] = total as f32;
        self.last_high = Some(logs);
        self.frames.push(f);
    }

    pub(crate) fn frames(self) -> Vec<[f32; SPECTRAL]> {
        self.frames
    }
}

/// An in-place radix-2 complex FFT of a fixed power-of-two size.
struct Fft {
    twiddles: Vec<(f32, f32)>,
}

impl Fft {
    fn new(n: usize) -> Self {
        Self {
            twiddles: (0..n / 2)
                .map(|k| {
                    let a = -std::f64::consts::TAU * k as f64 / n as f64;
                    (a.cos() as f32, a.sin() as f32)
                })
                .collect(),
        }
    }

    fn run(&self, re: &mut [f32], im: &mut [f32]) {
        let n = re.len();
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let stride = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = self.twiddles[k * stride];
                    let (a, b) = (start + k, start + k + len / 2);
                    let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                    re[b] = re[a] - xr;
                    im[b] = im[a] - xi;
                    re[a] += xr;
                    im[a] += xi;
                }
            }
            len *= 2;
        }
    }
}

/// Per frame of the decimated mono key signal at `rate` Hz: the strongest
/// pitch autocorrelation peak and how far the pitch moved (log ratio) since
/// the last pitched frame; and the frame length in seconds.
pub(crate) fn pitch(samples: &[f32], rate: f64) -> (Vec<[f32; 2]>, f64) {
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
            scores.push([0.0; 2]);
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
            scores.push([peak, 0.0]);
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
        let moved = last_f0.map_or(0.0, |p| (f0 / p).ln().abs());
        scores.push([peak, moved as f32]);
        last_f0 = Some(f0);
    }
    (scores, n as f64 / rate)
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

/// Values per beat: the mean and spread of each feature (and of "pitched
/// and moving") over the beat, then the same averaged over the bar around it.
pub const ROW: usize = 4 * (FEATURES + 1);

/// Each beat's [`ROW`] (between consecutive `beats_us`, the last to the
/// end), from features normalised over the track.
pub fn beat_rows(frames: &VocalFrames, beats_us: &[i64]) -> Vec<[f32; ROW]> {
    let f = &frames.features;
    let n = f.len().max(1) as f64;
    let mut mean = [0f64; FEATURES];
    let mut sd = [0f64; FEATURES];
    for row in f {
        for (m, &v) in mean.iter_mut().zip(row) {
            *m += v as f64 / n;
        }
    }
    for row in f {
        for ((s, &v), m) in sd.iter_mut().zip(row).zip(&mean) {
            *s += (v as f64 - m).powi(2) / n;
        }
    }
    let sd = sd.map(|v| v.sqrt() + 1e-9);
    let z = |row: &[f32; FEATURES]| -> [f64; FEATURES + 1] {
        std::array::from_fn(|i| {
            if i < FEATURES {
                (row[i] as f64 - mean[i]) / sd[i]
            } else {
                let (peak, moved) = (row[SPECTRAL], row[SPECTRAL + 1] as f64);
                (peak > PITCHED && (MIN_MOVE..MAX_MOVE).contains(&moved)) as u8 as f64
            }
        })
    };
    // Frames whose centre falls in the beat.
    let frame = |us: i64| {
        ((us as f64 / 1e6 / frames.frame_secs - 0.5).ceil().max(0.0) as usize).min(f.len())
    };
    let own: Vec<[f64; 2 * (FEATURES + 1)]> = (0..beats_us.len())
        .map(|i| {
            let from = frame(beats_us[i]);
            let to = beats_us.get(i + 1).map_or(f.len(), |&b| frame(b)).max(from);
            let span: Vec<_> = f[from..to].iter().map(z).collect();
            let k = span.len().max(1) as f64;
            let mut out = [0f64; 2 * (FEATURES + 1)];
            for j in 0..=FEATURES {
                let m = span.iter().map(|r| r[j]).sum::<f64>() / k;
                let v = span.iter().map(|r| (r[j] - m).powi(2)).sum::<f64>() / k;
                out[2 * j] = m;
                out[2 * j + 1] = v.sqrt();
            }
            out
        })
        .collect();
    let half = SMOOTH_BEATS / 2;
    (0..own.len())
        .map(|i| {
            let around = &own[i.saturating_sub(half)..(i + half + 1).min(own.len())];
            std::array::from_fn(|j| {
                if j < 2 * (FEATURES + 1) {
                    own[i][j] as f32
                } else {
                    let j = j - 2 * (FEATURES + 1);
                    (around.iter().map(|r| r[j]).sum::<f64>() / around.len() as f64) as f32
                }
            })
        })
        .collect()
}

/// Weights and bias over a beat's [`ROW`], fitted (logistic regression,
/// features standardised then folded in) to rekordbox's vocal analysis.
#[allow(clippy::excessive_precision)]
const WEIGHTS: [f32; ROW] = [
    -2.169733e-02,
    -2.690872e-01,
    1.457926e-01,
    1.056635e-01,
    -4.874711e-02,
    -9.496800e-03,
    1.272589e-01,
    1.233564e-01,
    1.579565e-02,
    1.072913e-01,
    1.816239e-02,
    -5.824654e-02,
    -1.942060e-02,
    4.621445e-02,
    9.103689e-03,
    3.455492e-02,
    -7.213054e-02,
    5.634252e-02,
    4.761671e-02,
    -2.975681e-02,
    -2.177565e-02,
    1.044434e-01,
    1.002417e-02,
    1.500402e-01,
    7.225173e-02,
    -1.816868e-01,
    3.762394e-02,
    2.025813e-01,
    8.910856e-02,
    1.267315e-01,
    2.352125e-01,
    -1.172565e-01,
    4.957342e-02,
    1.656069e-01,
    -3.297084e-02,
    1.091043e-01,
    -1.325593e-01,
    -2.132941e-01,
    5.629614e-01,
    -5.196617e-02,
    -3.915742e-02,
    1.714533e-02,
    -1.342288e-01,
    1.107635e-01,
    -1.334068e-01,
    2.449591e-01,
    5.956389e-01,
    -1.958053e+00,
    8.166451e-01,
    2.389518e+00,
    -3.469599e-01,
    -3.240722e-01,
    -4.270670e-01,
    2.729936e+00,
    -3.162210e-02,
    -6.734506e-02,
    3.435039e-02,
    -3.946302e-01,
    1.436287e-01,
    1.198617e+00,
    -2.928274e-01,
    -2.881438e+00,
    -7.770421e-02,
    3.646370e-01,
    1.226373e-01,
    -1.239606e+00,
    -4.021398e-01,
    1.708544e+00,
    9.096878e-02,
    -5.663655e-02,
    -2.021089e-01,
    -1.327434e+00,
    3.405738e-01,
    8.649652e-01,
    1.844707e-01,
    3.459147e+00,
    1.162299e+00,
    -4.346914e+00,
    -4.197770e-01,
    2.288339e+00,
    -6.446347e-01,
    2.059667e+00,
    1.135686e+00,
    -2.439149e+00,
    3.397158e-01,
    8.544835e-02,
    -1.347479e+00,
    1.080014e+00,
    -6.465638e-01,
    9.300853e-01,
    1.893174e+00,
    5.042005e+00,
];
const BIAS: f32 = -3.83909;
/// A beat is vocal above this probability, before smoothing.
const THRESHOLD: f32 = 0.45;

/// TuneOx's vocal beats: the model per beat, a majority over
/// [`SMOOTH_BEATS`], gaps up to [`MAX_GAP_BEATS`] bridged, regions shorter
/// than [`MIN_REGION_BEATS`] dropped.
pub fn detect_vocal_beats(frames: &VocalFrames, beats_us: &[i64]) -> Vec<bool> {
    let cut = (THRESHOLD / (1.0 - THRESHOLD)).ln();
    let raw: Vec<bool> = beat_rows(frames, beats_us)
        .iter()
        .map(|row| row.iter().zip(&WEIGHTS).map(|(x, w)| x * w).sum::<f32>() + BIAS > cut)
        .collect();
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

    /// 16 bars at 120 BPM, 22 kHz: kick, snare noise and a held synth
    /// chord throughout; with `voice`, a harmonic tone with vibrato and
    /// syllable-rate swells, gliding between notes, in bars 5–12.
    fn synth_track(voice: bool) -> VocalFrames {
        let rate = 22050.0;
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
                let mut sung = 0.0;
                if voice && (8.0..24.0).contains(&t) {
                    let note = [196.0, 220.0, 247.0, 220.0][(t / 2.0) as usize % 4];
                    let f0 = note * (1.0 + 0.02 * (tau * 5.5 * t).sin());
                    voice_phase += tau * f0 / rate;
                    let swell = 0.6 + 0.4 * (tau * 4.0 * t).sin();
                    sung = 0.25
                        * swell
                        * (1..=6)
                            .map(|h| (h as f64 * voice_phase).sin() / h as f64)
                            .sum::<f64>();
                }
                (kick + snare + synth + sung) as f32
            })
            .collect();
        let mut key = crate::key_detect::KeyInput::new(rate);
        let mut input = VocalInput::new(rate);
        for &x in &samples {
            key.push(x);
            input.push(x);
        }
        let (signal, key_rate) = key.signal();
        VocalFrames::new(input.frames(), pitch(signal, key_rate))
    }

    /// The model was fitted to real vocals, which a synthetic tone doesn't
    /// sound like (rekordbox's analysis is the check: see A09). Drums and a
    /// held synth must not read as vocals, nor tip the track over.
    #[test]
    fn drums_and_a_held_synth_are_not_vocals() {
        let beats: Vec<i64> = (0..64).map(|b| b * 500_000).collect();
        let vocal = detect_vocal_beats(&synth_track(false), &beats);
        assert!(vocal.iter().all(|v| !v), "{:?}", runs(&vocal));
        let vocal = detect_vocal_beats(&synth_track(true), &beats);
        assert!(
            vocal
                .iter()
                .take(16)
                .chain(vocal.iter().skip(48))
                .all(|v| !v),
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
