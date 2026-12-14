//! TuneOx's own analysis of a track: waveforms, loudness, tempo and key, for tracks
//! rekordbox never analysed. Layouts follow research/waveforms.md, so the
//! UI draws them exactly like rekordbox's.

use std::path::Path;

use tuneox_core::{Waveform, WaveformStyle};

use crate::key_detect::{DetectedKey, KeyInput};
use crate::pcm::TrackPcm;
use crate::tempo::{self, Envelope, Tempo};

/// Detail waveform columns per second, as rekordbox.
pub const COLUMNS_PER_SECOND: f64 = 150.0;
/// Columns of the 3-band overview, as rekordbox.
const PREVIEW_COLUMNS: usize = 1200;

#[derive(Debug, Clone)]
pub struct Analysis {
    /// Integrated loudness (ITU-R BS.1770 / EBU R128), or `None` for silence.
    pub loudness_lufs: Option<f64>,
    /// 3-band preview and detail, rgb detail and blue detail.
    pub waveforms: Vec<Waveform>,
    /// Constant-tempo BPM and beat grid, when the track has a clear pulse.
    pub tempo: Option<Tempo>,
    /// Musical key, when the track has a tonal centre.
    pub key: Option<DetectedKey>,
    /// The track's sound as numbers, for finding similar tracks.
    pub embedding: Option<Vec<f32>>,
    /// Vocal scores per ~46 ms frame (crate::vocal).
    pub vocal: crate::VocalFrames,
}

/// Decodes `path` on this thread and analyses it.
pub fn analyze_file(path: &Path) -> Result<Analysis, String> {
    let pcm = TrackPcm::default();
    crate::decode::decode(path, &pcm, None)?;
    let n = pcm.decoded_frames();
    let frames = (0..n as i64).map(|i| pcm.frame(i, n));
    Ok(analyze(frames, pcm.sample_rate() as f64))
}

/// Decodes `path` and scores it for vocals (what [`analyze_file`] also
/// gives, without the rest).
pub fn vocal_frames(path: &Path) -> Result<crate::VocalFrames, String> {
    let pcm = TrackPcm::default();
    crate::decode::decode(path, &pcm, None)?;
    let n = pcm.decoded_frames();
    let rate = pcm.sample_rate() as f64;
    let mut key = KeyInput::new(rate);
    let mut vocal = crate::vocal::VocalInput::new(rate);
    for i in 0..n as i64 {
        let (l, r) = pcm.frame(i, n);
        key.push((l + r) * 0.5);
        vocal.push((l + r) * 0.5);
    }
    let (signal, rate) = key.signal();
    Ok(crate::VocalFrames::new(
        vocal.frames(),
        crate::vocal::pitch(signal, rate),
    ))
}

/// Bass levels of a track's spans, and where its sound starts and ends.
pub struct BassLevels {
    /// RMS below 150 Hz, dB, of each span.
    pub levels: Vec<f32>,
    /// The first moment the mix is above −40 dBFS.
    pub first_sound_us: Option<i64>,
    /// The end of the decoded audio.
    pub end_us: i64,
}

/// Decodes `path` and gives the bass level (RMS below 150 Hz, dB) of each
/// span between consecutive `bounds_us`: where the kick and bass come and go.
pub fn bass_levels(path: &Path, bounds_us: &[i64]) -> Result<BassLevels, String> {
    let pcm = TrackPcm::default();
    crate::decode::decode(path, &pcm, None)?;
    let n = pcm.decoded_frames();
    let rate = pcm.sample_rate() as f64;
    let mut low = [Biquad::lowpass(rate, 150.0), Biquad::lowpass(rate, 150.0)];
    let mut sums = vec![(0f64, 0u64); bounds_us.len().saturating_sub(1)];
    let mut span = 0;
    let mut first_sound_us = None;
    for i in 0..n as i64 {
        let (l, r) = pcm.frame(i, n);
        let t = i as f64 * 1e6 / rate;
        if first_sound_us.is_none() && ((l + r) * 0.5).abs() > 0.01 {
            first_sound_us = Some(t as i64);
        }
        let y = run(&mut low, (l + r) * 0.5) as f64;
        while span < sums.len() && t >= bounds_us[span + 1] as f64 {
            span += 1;
        }
        if span == sums.len() {
            break;
        }
        if t >= bounds_us[span] as f64 {
            sums[span].0 += y * y;
            sums[span].1 += 1;
        }
    }
    Ok(BassLevels {
        levels: sums
            .iter()
            .map(|&(sum, count)| (10.0 * (sum / count.max(1) as f64 + 1e-10).log10()) as f32)
            .collect(),
        first_sound_us,
        end_us: (n as f64 * 1e6 / rate) as i64,
    })
}

/// Analyses stereo frames in −1…1 at `rate` Hz.
pub fn analyze(frames: impl Iterator<Item = (f32, f32)>, rate: f64) -> Analysis {
    let mut loudness = Loudness::new(rate);
    let mut low = [Biquad::lowpass(rate, 300.0)];
    let mut mid = [Biquad::highpass(rate, 300.0), Biquad::lowpass(rate, 2500.0)];
    let mut high = [Biquad::highpass(rate, 2500.0)];
    let per_column = rate / COLUMNS_PER_SECOND;
    let mut envelope = Envelope::new(rate);
    let mut key = KeyInput::new(rate);
    let mut vocal = crate::vocal::VocalInput::new(rate);
    let mut frames_seen = 0usize;
    // Per detail column: peak of full band, low, mid, high (0…1).
    let mut columns: Vec<[f32; 4]> = Vec::new();
    let mut peak = [0f32; 4];
    let mut in_column = 0usize;
    let mut next_edge = per_column;
    for (i, (l, r)) in frames.enumerate() {
        loudness.push(l as f64, r as f64);
        let x = (l + r) * 0.5;
        let bands = [x, run(&mut low, x), run(&mut mid, x), run(&mut high, x)];
        envelope.push(x);
        key.push(x);
        vocal.push(x);
        frames_seen += 1;
        for (p, v) in peak.iter_mut().zip(bands) {
            *p = p.max(v.abs());
        }
        in_column += 1;
        if (i + 1) as f64 >= next_edge {
            columns.push(peak);
            peak = [0.0; 4];
            in_column = 0;
            next_edge += per_column;
        }
    }
    if in_column > 0 {
        columns.push(peak);
    }
    Analysis {
        loudness_lufs: loudness.integrated(),
        tempo: tempo::detect(&envelope, frames_seen as f64 / rate),
        waveforms: waveforms(&columns),
        key: key.detect(),
        embedding: tempo::embedding(&envelope),
        vocal: {
            let (signal, rate) = key.signal();
            crate::VocalFrames::new(vocal.frames(), crate::vocal::pitch(signal, rate))
        },
    }
}

fn run(chain: &mut [Biquad], x: f32) -> f32 {
    chain.iter_mut().fold(x, |x, f| f.process(x as f64) as f32)
}

/// rekordbox-style records from per-column peaks (research/waveforms.md).
fn waveforms(columns: &[[f32; 4]]) -> Vec<Waveform> {
    // 3-band: each band follows its column peaks with an instant attack and
    // an exponential release, keeping 99 % (low), 98 % (mid) or 97 % (high)
    // per step like `create3BandsZoomWaveData`. rekordbox steps ten times
    // per column (1,500 a second), so per column that's the tenth power.
    let keep = [0.99f32, 0.98, 0.97].map(|k| k.powi(10));
    let mut smooth = [0f32; 3];
    let levels: Vec<[f32; 3]> = columns
        .iter()
        .map(|c| {
            for b in 0..3 {
                let v = c[b + 1];
                smooth[b] = if v > smooth[b] {
                    v
                } else {
                    v + (smooth[b] - v) * keep[b]
                };
            }
            smooth
        })
        .collect();
    // Per-track band gains, chosen like rekordbox's (its stored PWVC gains):
    // each band's average goes to a target, mid and high capped so their
    // peak stays in range, clamped to 0.8–3.0 (high 0.8–5.0). Then low and
    // mid are linear and high is curved. Fitted to 40 rekordbox-analysed
    // tracks: gains within 3–7 %, shapes correlate 0.996 / 0.944 / 0.972
    // (low / mid / high).
    // ponytail: band filters are plain biquads at 300 Hz / 2.5 kHz; mid
    // matches least. Reverse engineer rekordbox's filters to do better.
    let max = |b: usize| levels.iter().map(|l| l[b]).fold(0f32, f32::max).max(1e-6);
    let mean = |b: usize| {
        (levels.iter().map(|l| l[b]).sum::<f32>() / levels.len().max(1) as f32).max(1e-6)
    };
    let gains = [
        (0.298 / mean(0)).clamp(0.8, 3.0),
        (0.469 / mean(1)).min(1.12 / max(1)).clamp(0.8, 3.0),
        (0.345 / mean(2)).min(1.1 / max(2)).clamp(0.8, 5.0),
    ];
    // Stored level per unit of gain, on the 0…127 scale.
    const SCALE: [f32; 3] = [123.5, 105.6, 41.8];
    let three: Vec<[u8; 3]> = levels
        .iter()
        .map(|l| {
            let curve = [
                l[0],
                l[1],
                1.0 - (std::f32::consts::PI * l[2].min(1.0)).cos(),
            ];
            [0, 1, 2].map(|b| (gains[b] * SCALE[b] * curve[b]).min(127.0) as u8)
        })
        .collect();

    let widen = |v: u32, max: u32| ((v * 255 + max / 2) / max) as u8;
    let detail3: Vec<u8> = three
        .iter()
        .flat_map(|b| b.map(|v| widen(v as u32, 127)))
        .collect();

    // Overview: each column's average over its span, scaled per band (the
    // bands stack). Fitted to the same 40 tracks: shapes correlate 0.94 /
    // 0.87 / 0.86 with rekordbox's.
    const OVERVIEW_SCALE: [f32; 3] = [0.59, 0.78, 1.61];
    let mut preview3 = Vec::with_capacity(PREVIEW_COLUMNS * 3);
    for c in 0..PREVIEW_COLUMNS {
        let from = c * three.len() / PREVIEW_COLUMNS;
        let to = ((c + 1) * three.len() / PREVIEW_COLUMNS)
            .max(from + 1)
            .min(three.len());
        let span = three.get(from..to).unwrap_or(&[]);
        let mut sum = [0u32; 3];
        for b in span {
            for i in 0..3 {
                sum[i] += b[i] as u32;
            }
        }
        preview3.extend([0, 1, 2].map(|i| {
            let average = sum[i] as f32 / span.len().max(1) as f32;
            widen(((average * OVERVIEW_SCALE[i]) as u32).min(127), 127)
        }));
    }

    // RGB and blue detail: height from the full-band peak, color from the bands.
    let mut rgb = Vec::with_capacity(columns.len() * 4);
    let mut blue = Vec::with_capacity(columns.len() * 2);
    for (c, b) in columns.iter().zip(&three) {
        let height = (c[0].min(1.0) * 31.0).round() as u32;
        let [l, m, h] = b.map(|v| v as f32);
        let top = l.max(m).max(h).max(1.0);
        let tint = |v: f32| widen((v / top * 7.0).round() as u32, 7);
        rgb.extend([tint(l), tint(m), tint(h), widen(height, 31)]);
        let white = (h / (l + m + h).max(1.0) * 7.0).round() as u32;
        blue.extend([widen(height, 31), widen(white, 7)]);
    }

    let detail = Some(COLUMNS_PER_SECOND);
    [
        Waveform::new(WaveformStyle::ThreeBand, None, preview3),
        Waveform::new(WaveformStyle::ThreeBand, detail, detail3),
        Waveform::new(WaveformStyle::Rgb, detail, rgb),
        Waveform::new(WaveformStyle::Blue, detail, blue),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// A direct-form-I biquad (RBJ cookbook coefficients).
pub(crate) struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self {
            b,
            a,
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    fn rbj(rate: f64, freq: f64, high: bool) -> Self {
        let w = 2.0 * std::f64::consts::PI * freq / rate;
        let alpha = w.sin() / std::f64::consts::SQRT_2;
        let cos = w.cos();
        let a0 = 1.0 + alpha;
        let (b0, b1) = if high {
            ((1.0 + cos) / 2.0, -(1.0 + cos))
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos)
        };
        Self::new(
            [b0 / a0, b1 / a0, b0 / a0],
            [-2.0 * cos / a0, (1.0 - alpha) / a0],
        )
    }

    pub(crate) fn lowpass(rate: f64, freq: f64) -> Self {
        Self::rbj(rate, freq, false)
    }

    pub(crate) fn highpass(rate: f64, freq: f64) -> Self {
        Self::rbj(rate, freq, true)
    }

    pub(crate) fn process(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// BS.1770 integrated loudness: K-weighting, 400 ms blocks every 100 ms,
/// absolute gate −70 LUFS, relative gate −10 LU.
struct Loudness {
    filters: [[Biquad; 2]; 2],
    step: usize,
    in_step: usize,
    sum: f64,
    /// Mean square of each 100 ms step.
    steps: Vec<f64>,
}

impl Loudness {
    fn new(rate: f64) -> Self {
        let k_weighting = || {
            // Coefficients for any rate, as libebur128.
            let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
            let k = (std::f64::consts::PI * f0 / rate).tan();
            let vh = 10f64.powf(g / 20.0);
            let vb = vh.powf(0.4996667741545416);
            let a0 = 1.0 + k / q + k * k;
            let shelf = Biquad::new(
                [
                    (vh + vb * k / q + k * k) / a0,
                    2.0 * (k * k - vh) / a0,
                    (vh - vb * k / q + k * k) / a0,
                ],
                [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            );
            let (f0, q) = (38.13547087602444, 0.5003270373238773);
            let k = (std::f64::consts::PI * f0 / rate).tan();
            let a0 = 1.0 + k / q + k * k;
            let highpass = Biquad::new(
                [1.0, -2.0, 1.0],
                [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            );
            [shelf, highpass]
        };
        Self {
            filters: [k_weighting(), k_weighting()],
            step: (rate / 10.0).round() as usize,
            in_step: 0,
            sum: 0.0,
            steps: Vec::new(),
        }
    }

    fn push(&mut self, l: f64, r: f64) {
        for (filters, x) in self.filters.iter_mut().zip([l, r]) {
            let y = filters.iter_mut().fold(x, |x, f| f.process(x));
            self.sum += y * y;
        }
        self.in_step += 1;
        if self.in_step == self.step {
            self.steps.push(self.sum / self.step as f64);
            self.sum = 0.0;
            self.in_step = 0;
        }
    }

    fn integrated(&self) -> Option<f64> {
        let lufs = |ms: f64| -0.691 + 10.0 * ms.log10();
        let blocks: Vec<f64> = self
            .steps
            .windows(4)
            .map(|w| w.iter().sum::<f64>() / 4.0)
            .collect();
        let loud: Vec<f64> = blocks
            .into_iter()
            .filter(|&b| b > 0.0 && lufs(b) > -70.0)
            .collect();
        if loud.is_empty() {
            return None;
        }
        let gate = lufs(loud.iter().sum::<f64>() / loud.len() as f64) - 10.0;
        let kept: Vec<f64> = loud.into_iter().filter(|&b| lufs(b) > gate).collect();
        Some(lufs(kept.iter().sum::<f64>() / kept.len() as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, amplitude: f64, secs: f64) -> impl Iterator<Item = (f32, f32)> {
        let rate = 48_000.0;
        (0..(secs * rate) as usize).map(move |i| {
            let v =
                (amplitude * (2.0 * std::f64::consts::PI * freq * i as f64 / rate).sin()) as f32;
            (v, v)
        })
    }

    #[test]
    fn loudness_matches_the_ebu_reference() {
        // EBU Tech 3341: a 1 kHz stereo sine at −23 dBFS reads −23 LUFS.
        let amplitude = 10f64.powf(-23.0 / 20.0);
        let a = analyze(sine(1000.0, amplitude, 20.0), 48_000.0);
        let lufs = a.loudness_lufs.unwrap();
        assert!((lufs + 23.0).abs() < 0.1, "{lufs}");
        assert_eq!(
            analyze(sine(1000.0, 0.0, 5.0), 48_000.0).loudness_lufs,
            None
        );
    }

    #[test]
    fn a_hit_fades_within_a_beat_like_rekordbox() {
        // 50 ms of bass, then silence: rekordbox's level is gone a quarter
        // second later, not smeared across the beat.
        let hit = sine(60.0, 0.8, 0.05).chain(sine(60.0, 0.0, 2.0));
        let a = analyze(hit, 48_000.0);
        let detail = a
            .waveforms
            .iter()
            .find(|w| w.style == WaveformStyle::ThreeBand && w.columns_per_second.is_some())
            .unwrap();
        let low = |c: u32| detail.column(c).unwrap()[0];
        assert!(low(6) > 100, "the hit shows: {}", low(6));
        assert!(low(6 + 38) < low(6) / 10, "faded: {} → {}", low(6), low(44));
    }

    #[test]
    fn generated_waveforms_match_anlz_shape() {
        let a = analyze(sine(60.0, 0.8, 10.0), 48_000.0);
        let get = |style, detail: bool| {
            a.waveforms
                .iter()
                .find(|w| w.style == style && w.columns_per_second.is_some() == detail)
                .unwrap()
        };
        let preview = get(WaveformStyle::ThreeBand, false);
        assert_eq!(preview.columns, 1200);
        let detail = get(WaveformStyle::ThreeBand, true);
        assert_eq!(detail.columns, 1500, "150 per second");
        let mid = detail.column(750).unwrap();
        assert!(
            mid[0] > 120 && mid[1] < mid[0] && mid[2] < 20,
            "60 Hz is bass: {mid:?}"
        );
        let rgb = get(WaveformStyle::Rgb, true).column(750).unwrap();
        assert_eq!(rgb[0], 255, "red leads: {rgb:?}");
        assert!(rgb[3] > 180, "loud: {rgb:?}");
        assert_eq!(get(WaveformStyle::Blue, true).columns, 1500);
    }
}
