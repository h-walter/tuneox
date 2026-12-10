//! Sound Colour FX: one effect per channel, played with one knob, as on a
//! DJM mixer. The knob runs −1…1; 0 is off (the effect is bypassed), and
//! each side does its own thing: the filter is a low-pass to the left and a
//! high-pass to the right, the others mix in more of themselves the further
//! the knob goes, darker to the left and brighter to the right.

use std::f32::consts::PI;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The effects a channel's colour knob can play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ColorFx {
    /// Low-pass left, high-pass right, with a little resonance.
    #[default]
    Filter,
    /// A reverb that swells as the knob turns.
    Space,
    /// A dark (left) or bright (right) echo, three quarters of a beat.
    DubEcho,
    /// White noise through the filter.
    Noise,
    /// Fewer bits and a lower sample rate.
    Crush,
}

/// Below this the knob counts as centred and the channel is dry.
const DEAD_ZONE: f32 = 0.02;
/// Samples over which the effect fades in and out, so the knob doesn't click.
const FADE: f32 = 256.0;
/// The dub echo's delay when the tempo isn't known.
const ECHO_FALLBACK_S: f32 = 0.375;
/// Longest echo the buffer holds.
const ECHO_MAX_S: f32 = 2.0;

/// A state-variable filter (Chamberlin, oversampled ×2 for stability).
#[derive(Debug, Clone, Copy, Default)]
struct Svf {
    low: f32,
    band: f32,
}

impl Svf {
    /// Returns (low-pass, high-pass) of `x`.
    #[inline]
    fn run(&mut self, x: f32, freq: f32, q: f32, sample_rate: f32) -> (f32, f32) {
        let f = 2.0 * (PI * (freq / (2.0 * sample_rate)).min(0.24)).sin();
        let damp = 1.0 / q;
        let mut high = 0.0;
        for _ in 0..2 {
            self.low += f * self.band;
            high = x - self.low - damp * self.band;
            self.band += f * high;
        }
        (self.low, high)
    }
}

/// Filter cutoff for a knob position: left sweeps a low-pass from 20 kHz
/// down to 100 Hz, right a high-pass from 20 Hz up to 8 kHz (exponential).
fn cutoff(knob: f32) -> f32 {
    let a = knob.abs();
    if knob < 0.0 {
        20_000.0 * (100.0f32 / 20_000.0).powf(a)
    } else {
        20.0 * (8_000.0f32 / 20.0).powf(a)
    }
}

/// A small Schroeder reverb: four combs into two all-passes, per side.
#[derive(Debug, Clone)]
struct Reverb {
    combs: Vec<(Vec<f32>, usize, f32)>,
    allpasses: Vec<(Vec<f32>, usize)>,
}

impl Reverb {
    fn new(sample_rate: f32, spread: usize) -> Self {
        let scale = sample_rate / 44_100.0;
        let len = |n: usize| (((n + spread) as f32) * scale) as usize + 1;
        Self {
            combs: [1116, 1188, 1277, 1356]
                .into_iter()
                .map(|n| (vec![0.0; len(n)], 0, 0.0))
                .collect(),
            allpasses: [556, 441]
                .into_iter()
                .map(|n| (vec![0.0; len(n)], 0))
                .collect(),
        }
    }

    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let mut out = 0.0;
        for (buf, i, damped) in &mut self.combs {
            let y = buf[*i];
            *damped = y * 0.8 + *damped * 0.2;
            buf[*i] = x + *damped * 0.84;
            *i = (*i + 1) % buf.len();
            out += y;
        }
        out *= 0.25;
        for (buf, i) in &mut self.allpasses {
            let b = buf[*i];
            buf[*i] = out + b * 0.5;
            out = b - out;
            *i = (*i + 1) % buf.len();
        }
        out
    }
}

/// One channel's colour effect.
pub(crate) struct ColorUnit {
    pub kind: ColorFx,
    /// −1…1, 0 = off.
    pub knob: f32,
    sample_rate: f32,
    /// How much of the effect is in, ramping to follow the knob in and out of centre.
    mix: f32,
    filters: [Svf; 2],
    tone: [Svf; 2],
    reverbs: [Reverb; 2],
    echo: [Vec<f32>; 2],
    echo_at: usize,
    /// Crush: the held sample and how far through holding it.
    held: [f32; 2],
    hold: f32,
    noise: u32,
}

impl ColorUnit {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let echo_len = (ECHO_MAX_S * sample_rate) as usize + 1;
        Self {
            kind: ColorFx::default(),
            knob: 0.0,
            sample_rate,
            mix: 0.0,
            filters: Default::default(),
            tone: Default::default(),
            reverbs: [Reverb::new(sample_rate, 0), Reverb::new(sample_rate, 23)],
            echo: [vec![0.0; echo_len], vec![0.0; echo_len]],
            echo_at: 0,
            held: [0.0; 2],
            hold: 0.0,
            noise: 0x1234_5678,
        }
    }

    /// Whether the unit would leave the signal untouched (and can be skipped).
    pub(crate) fn idle(&self) -> bool {
        self.knob.abs() < DEAD_ZONE && self.mix == 0.0
    }

    /// Changing the effect starts the new one clean.
    pub(crate) fn set_kind(&mut self, kind: ColorFx) {
        if kind != self.kind {
            let knob = self.knob;
            *self = Self::new(self.sample_rate);
            self.kind = kind;
            self.knob = knob;
        }
    }

    /// Processes one block in place. `bpm`, the channel's tempo, times the dub echo.
    pub(crate) fn process(&mut self, left: &mut [f32], right: &mut [f32], bpm: Option<f64>) {
        if self.idle() {
            return;
        }
        let sr = self.sample_rate;
        let knob = self.knob.clamp(-1.0, 1.0);
        let on = knob.abs() >= DEAD_ZONE;
        let amount = knob.abs();
        let freq = cutoff(knob);
        let echo_samples = {
            let s = bpm
                .filter(|b| *b > 0.0)
                .map_or(ECHO_FALLBACK_S, |b| (0.75 * 60.0 / b) as f32);
            ((s.min(ECHO_MAX_S) * sr) as usize).clamp(1, self.echo[0].len() - 1)
        };
        for i in 0..left.len() {
            self.mix = if on {
                (self.mix + 1.0 / FADE).min(1.0)
            } else {
                (self.mix - 1.0 / FADE).max(0.0)
            };
            let dry = [left[i], right[i]];
            let mut wet = dry;
            match self.kind {
                ColorFx::Filter => {
                    for c in 0..2 {
                        let (low, high) = self.filters[c].run(dry[c], freq, 1.2, sr);
                        wet[c] = if knob < 0.0 { low } else { high };
                    }
                }
                ColorFx::Space => {
                    for c in 0..2 {
                        let (low, high) = self.tone[c].run(
                            dry[c],
                            if knob < 0.0 { 1_500.0 } else { 400.0 },
                            0.7,
                            sr,
                        );
                        let send = if knob < 0.0 { low } else { high };
                        wet[c] = dry[c] + self.reverbs[c].run(send) * amount * 1.5;
                    }
                }
                ColorFx::DubEcho => {
                    let read =
                        (self.echo_at + self.echo[0].len() - echo_samples) % self.echo[0].len();
                    for c in 0..2 {
                        let delayed = self.echo[c][read];
                        let (low, high) = self.tone[c].run(
                            delayed,
                            if knob < 0.0 { 1_200.0 } else { 600.0 },
                            0.7,
                            sr,
                        );
                        let coloured = if knob < 0.0 { low } else { high };
                        self.echo[c][self.echo_at] =
                            dry[c] * amount + coloured * (0.4 + 0.45 * amount);
                        wet[c] = dry[c] + coloured;
                    }
                    self.echo_at = (self.echo_at + 1) % self.echo[0].len();
                }
                ColorFx::Noise => {
                    // xorshift: cheap white noise.
                    self.noise ^= self.noise << 13;
                    self.noise ^= self.noise >> 17;
                    self.noise ^= self.noise << 5;
                    let white = (self.noise as f32 / u32::MAX as f32) * 2.0 - 1.0;
                    for c in 0..2 {
                        let (low, high) = self.filters[c].run(white, freq, 1.0, sr);
                        let n = if knob < 0.0 { low } else { high };
                        wet[c] = dry[c] + n * amount * 0.25;
                    }
                }
                ColorFx::Crush => {
                    // Up to 8× sample-rate reduction and down to 4 bits.
                    let step = 1.0 + amount * 7.0;
                    self.hold += 1.0;
                    if self.hold >= step {
                        self.hold -= step;
                        self.held = dry;
                    }
                    let levels = 2f32.powf(16.0 - amount * 12.0);
                    for c in 0..2 {
                        let crushed = (self.held[c] * levels).round() / levels;
                        let (low, high) = self.filters[c].run(
                            crushed,
                            if knob < 0.0 { 3_000.0 } else { 20.0 },
                            0.7,
                            sr,
                        );
                        wet[c] = if knob < 0.0 { low } else { high };
                    }
                }
            }
            left[i] = dry[0] + (wet[0] - dry[0]) * self.mix;
            right[i] = dry[1] + (wet[1] - dry[1]) * self.mix;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * PI * freq * i as f32 / 48_000.0).sin() * 0.5)
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Runs `kind` at `knob` over a tone and returns the RMS of the second half.
    fn through(kind: ColorFx, knob: f32, freq: f32) -> f32 {
        let mut unit = ColorUnit::new(48_000.0);
        unit.set_kind(kind);
        unit.knob = knob;
        let (mut l, mut r) = (tone(freq, 24_000), tone(freq, 24_000));
        unit.process(&mut l, &mut r, Some(120.0));
        rms(&l[12_000..])
    }

    #[test]
    fn centred_knob_leaves_the_signal_alone() {
        for kind in [
            ColorFx::Filter,
            ColorFx::Space,
            ColorFx::DubEcho,
            ColorFx::Noise,
            ColorFx::Crush,
        ] {
            let mut unit = ColorUnit::new(48_000.0);
            unit.set_kind(kind);
            let (mut l, mut r) = (tone(440.0, 4800), tone(440.0, 4800));
            unit.process(&mut l, &mut r, None);
            assert_eq!(l, tone(440.0, 4800), "{kind:?}");
        }
    }

    #[test]
    fn the_filter_cuts_lows_to_the_right_and_highs_to_the_left() {
        let dry = rms(&tone(100.0, 24_000)[12_000..]);
        assert!(
            through(ColorFx::Filter, 0.8, 100.0) < dry * 0.1,
            "high-pass cuts 100 Hz"
        );
        assert!(
            through(ColorFx::Filter, -0.8, 100.0) > dry * 0.7,
            "low-pass keeps 100 Hz"
        );
        assert!(
            through(ColorFx::Filter, -0.8, 8_000.0) < dry * 0.1,
            "low-pass cuts 8 kHz"
        );
    }

    #[test]
    fn effects_add_to_or_change_the_sound() {
        let dry = tone(440.0, 24_000);
        for kind in [
            ColorFx::Space,
            ColorFx::DubEcho,
            ColorFx::Noise,
            ColorFx::Crush,
        ] {
            let mut unit = ColorUnit::new(48_000.0);
            unit.set_kind(kind);
            unit.knob = 0.9;
            let (mut l, mut r) = (dry.clone(), dry.clone());
            unit.process(&mut l, &mut r, Some(120.0));
            let diff: Vec<f32> = l.iter().zip(&dry).map(|(w, d)| w - d).collect();
            let (wet, change) = (rms(&l[12_000..]), rms(&diff[12_000..]));
            assert!(wet.is_finite() && wet < 2.0, "{kind:?}: {wet}");
            assert!(change > 0.01, "{kind:?} changes the sound: {change}");
        }
    }

    #[test]
    fn the_dub_echo_repeats_three_quarters_of_a_beat_later() {
        let mut unit = ColorUnit::new(48_000.0);
        unit.set_kind(ColorFx::DubEcho);
        unit.knob = 1.0;
        // Let the fade-in finish on silence, then a click.
        let (mut l, mut r) = (vec![0.0; 1000], vec![0.0; 1000]);
        unit.process(&mut l, &mut r, Some(120.0));
        let mut l = vec![0.0; 48_000];
        l[0] = 1.0;
        let mut r = l.clone();
        unit.process(&mut l, &mut r, Some(120.0));
        // 0.75 beat at 120 BPM = 0.375 s = 18 000 samples.
        let peak = (1000..48_000)
            .max_by(|&a, &b| l[a].abs().total_cmp(&l[b].abs()))
            .unwrap();
        assert!((peak as i64 - 18_000).abs() < 50, "{peak}");
    }
}
