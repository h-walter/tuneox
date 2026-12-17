//! Merge FX: one control for a whole transition out of a track. On starts a
//! build (an effect on the deck plus a riser) that the knob drives; Off
//! plays a Release FX, which stops the deck, and then a drop. See
//! docs/specs/performance-extras.md.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::fx::{BeatFx, ReleaseFx};

/// The two units: MFX1 plays on deck 1 or 3, MFX2 on deck 2 or 4.
pub const MERGE_FX_UNITS: usize = 2;

/// The sound that rises with the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BuildSound {
    #[default]
    None,
    /// Noise opening up.
    Riser,
    /// A tone climbing two octaves.
    Uplifter,
    /// A wailing tone, faster as the knob turns.
    Siren,
    /// A sampler slot (1–16), started with the build and stopped at the drop.
    Sampler { slot: u8 },
}

/// The one-shot that lands after the release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DropSound {
    #[default]
    None,
    /// A falling boom with a burst of noise.
    Impact,
    /// A sampler slot (1–16).
    Sampler { slot: u8 },
}

/// What a Merge FX plays.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MergeFxPreset {
    /// The effect on the deck during the build; the knob sets its level.
    pub build_fx: BeatFx,
    /// Its time in beats, 1/16–16.
    pub build_beats: f32,
    pub build_sound: BuildSound,
    /// The Release FX at Off. Each ends with the deck paused.
    pub release_fx: ReleaseFx,
    /// How long the release takes, in beats (¼–16); the drop follows it.
    pub release_beats: f32,
    pub drop: DropSound,
}

/// Where a unit is in its transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MergeFxPhase {
    #[default]
    Idle,
    Building,
    /// Off was pressed; the release starts on the deck's next beat.
    Waiting,
    Releasing,
}

/// A unit, as the engine reports it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct MergeFxUnitState {
    /// 1 or 2.
    pub unit: u8,
    /// The deck it plays on, 1–4.
    pub deck: u8,
    /// The chosen preset slot, 1–4.
    pub slot: u8,
    /// 0–1.
    pub knob: f32,
    pub phase: MergeFxPhase,
    /// Its drop is still sounding.
    pub dropping: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct MergeFxState {
    pub units: [MergeFxUnitState; MERGE_FX_UNITS],
    /// Level of the generated build and drop sounds, 0–1.
    pub sample_volume: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MergeAction {
    On(MergeFxPreset),
    Off,
    Cancel,
}

#[derive(Clone, Copy, PartialEq)]
enum Sound {
    Off,
    Riser,
    Uplifter,
    Siren,
    Impact,
}

const IMPACT_S: f64 = 2.0;
/// Gain smoothing time: also the cancel's fade.
const FADE_S: f32 = 0.03;

/// A generated sound. Allocation-free.
#[derive(Clone, Copy)]
struct Voice {
    sound: Sound,
    /// Seconds since it started.
    t: f64,
    phase: [f64; 2],
    gain: f32,
    target: f32,
    lowpass: [f32; 2],
    seed: u32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            sound: Sound::Off,
            t: 0.0,
            phase: [0.0; 2],
            gain: 0.0,
            target: 0.0,
            lowpass: [0.0; 2],
            seed: 0x9e37_79b9,
        }
    }
}

impl Voice {
    fn start(&mut self, sound: Sound) {
        *self = Self {
            sound,
            target: 1.0,
            // Begin at full level only for the drop's hit.
            gain: if sound == Sound::Impact { 1.0 } else { 0.0 },
            ..Self::default()
        };
    }

    fn active(&self) -> bool {
        self.sound != Sound::Off
    }

    fn noise(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// Adds `volume` × the sound into `left`/`right`. `knob` drives the
    /// build sounds; `speed` (a release slowing the deck) bends their pitch.
    fn render(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        rate: f64,
        volume: f32,
        knob: f32,
        speed: f64,
    ) {
        let fade = 1.0 - (-1.0 / (FADE_S * rate as f32)).exp();
        let k = knob.clamp(0.0, 1.0) as f64;
        let tau = std::f64::consts::TAU;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if !self.active() {
                return;
            }
            self.gain += (self.target - self.gain) * fade;
            if self.target == 0.0 && self.gain < 1e-4 {
                self.sound = Sound::Off;
                return;
            }
            let t = self.t;
            let (yl, yr) = match self.sound {
                Sound::Riser => {
                    let cutoff = 400.0 * 2f64.powf(4.5 * k) * speed;
                    let a = (1.0 - (-tau * cutoff / rate).exp()) as f32;
                    let (nl, nr) = (self.noise(), self.noise());
                    self.lowpass[0] += (nl - self.lowpass[0]) * a;
                    self.lowpass[1] += (nr - self.lowpass[1]) * a;
                    let g = 0.15 + 0.35 * k as f32;
                    (self.lowpass[0] * g, self.lowpass[1] * g)
                }
                Sound::Uplifter => {
                    let f = 110.0 * 4f64.powf(k) * speed;
                    self.phase[0] += f / rate;
                    self.phase[1] += f * 1.503 / rate;
                    let y =
                        0.12 * ((tau * self.phase[0]).sin() + (tau * self.phase[1]).sin()) as f32;
                    (y, y)
                }
                Sound::Siren => {
                    let lfo = (tau * (0.5 + 6.0 * k) * t).sin();
                    self.phase[0] += (700.0 + 350.0 * lfo) * speed / rate;
                    let y = 0.18 * (tau * self.phase[0]).sin() as f32;
                    (y, y)
                }
                Sound::Impact => {
                    if t >= IMPACT_S {
                        self.sound = Sound::Off;
                        return;
                    }
                    self.phase[0] += (40.0 + 90.0 * (-t * 8.0).exp()) / rate;
                    let body = 0.7 * (tau * self.phase[0]).sin() * (-t * 2.5).exp();
                    let hit = 0.4 * (-t * 40.0).exp() as f32;
                    let (nl, nr) = (self.noise(), self.noise());
                    (body as f32 + nl * hit, body as f32 + nr * hit)
                }
                Sound::Off => (0.0, 0.0),
            };
            *l += yl * self.gain * volume;
            *r += yr * self.gain * volume;
            self.t += 1.0 / rate;
        }
    }
}

/// One Merge FX unit, on the audio thread.
#[derive(Clone, Copy)]
pub(crate) struct Unit {
    /// 0-based.
    pub deck: usize,
    pub slot: u8,
    pub knob: f32,
    pub phase: MergeFxPhase,
    pub preset: Option<MergeFxPreset>,
    /// The deck's beat when last seen, while waiting for the next one.
    pub last_beat: Option<f64>,
    /// Frames left of the release, and its length.
    pub release_left: u32,
    pub release_total: u32,
    build: Voice,
    drop: Voice,
}

impl Unit {
    pub(crate) fn new(index: usize) -> Self {
        Self {
            deck: index,
            slot: index as u8 + 1,
            knob: 0.0,
            phase: MergeFxPhase::Idle,
            preset: None,
            last_beat: None,
            release_left: 0,
            release_total: 0,
            build: Voice::default(),
            drop: Voice::default(),
        }
    }

    pub(crate) fn start_build(&mut self, sound: BuildSound) {
        self.build.start(match sound {
            BuildSound::Riser => Sound::Riser,
            BuildSound::Uplifter => Sound::Uplifter,
            BuildSound::Siren => Sound::Siren,
            BuildSound::None | BuildSound::Sampler { .. } => Sound::Off,
        });
    }

    pub(crate) fn stop_build(&mut self) {
        self.build.target = 0.0;
    }

    pub(crate) fn start_drop(&mut self, sound: DropSound) {
        if sound == DropSound::Impact {
            self.drop.start(Sound::Impact);
        }
    }

    /// Renders the unit's sounds into its deck's signal.
    pub(crate) fn render(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        rate: f64,
        volume: f32,
        speed: f64,
    ) {
        if self.phase == MergeFxPhase::Releasing && self.release_total > 0 {
            // The build fades out with the release.
            self.build.target = self
                .build
                .target
                .min(self.release_left as f32 / self.release_total as f32);
        }
        self.build
            .render(left, right, rate, volume, self.knob, speed);
        self.drop.render(left, right, rate, volume, 0.0, 1.0);
    }

    pub(crate) fn state(&self, index: usize) -> MergeFxUnitState {
        MergeFxUnitState {
            unit: index as u8 + 1,
            deck: self.deck as u8 + 1,
            slot: self.slot,
            knob: self.knob,
            phase: self.phase,
            dropping: self.drop.active(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(voice: &mut Voice, knob: f32, seconds: f64) -> f32 {
        let n = (48_000.0 * seconds) as usize;
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        voice.render(&mut l, &mut r, 48_000.0, 1.0, knob, 1.0);
        l.iter().chain(&r).fold(0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn every_sound_is_heard_bounded_and_fades_out() {
        for sound in [Sound::Riser, Sound::Uplifter, Sound::Siren, Sound::Impact] {
            let mut voice = Voice::default();
            voice.start(sound);
            let p = peak(&mut voice, 0.8, 0.2);
            assert!(p > 0.05 && p <= 1.2, "level {p}");
            voice.target = 0.0;
            peak(&mut voice, 0.8, 0.5);
            assert!(!voice.active(), "fades to off");
        }
        let mut impact = Voice::default();
        impact.start(Sound::Impact);
        peak(&mut impact, 0.0, IMPACT_S + 0.1);
        assert!(!impact.active(), "the drop ends by itself");
    }

    #[test]
    fn the_knob_opens_the_riser() {
        let mut quiet = Voice::default();
        quiet.start(Sound::Riser);
        let mut loud = quiet;
        assert!(peak(&mut loud, 1.0, 0.3) > 1.5 * peak(&mut quiet, 0.0, 0.3));
    }
}
