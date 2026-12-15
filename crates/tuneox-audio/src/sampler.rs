//! The sampler: 16 slots that each play a sample into the master bus,
//! one-shot or looped, at its own gain, optionally synced to the master
//! tempo (by speed: the pitch follows, like vinyl). Like the decks it never
//! allocates or frees on the audio thread: a replaced sample goes back to
//! the core to be freed.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::deck::{FADE, read};
use crate::key_lock::{self, KeyLock};
use crate::pcm::TrackPcm;

pub const SAMPLER_SLOTS: usize = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SamplerMode {
    /// Plays once to the end; pressing again restarts it.
    #[default]
    OneShot,
    /// Repeats until stopped.
    Loop,
}

/// A slot as the engine reports it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SlotSettings {
    pub mode: SamplerMode,
    /// 0–1.
    pub gain: f32,
    /// Play at the master tempo (needs the sample's BPM).
    pub sync: bool,
    /// Start on the next beat of the master deck (at the decks' quantize
    /// value), not at once.
    #[serde(default)]
    pub quantize: bool,
    /// Keep the pitch when sync changes the tempo (master tempo).
    #[serde(default)]
    pub key_lock: bool,
}

/// Changes to a slot's settings; what's left out stays.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SlotEdit {
    pub mode: Option<SamplerMode>,
    pub gain: Option<f32>,
    pub sync: Option<bool>,
    pub quantize: Option<bool>,
    pub key_lock: Option<bool>,
}

impl SlotEdit {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn apply(&self, s: &mut SlotSettings) {
        s.mode = self.mode.unwrap_or(s.mode);
        s.gain = self.gain.map_or(s.gain, |g| g.clamp(0.0, 1.0));
        s.sync = self.sync.unwrap_or(s.sync);
        s.quantize = self.quantize.unwrap_or(s.quantize);
        s.key_lock = self.key_lock.unwrap_or(s.key_lock);
    }
}

impl Default for SlotSettings {
    fn default() -> Self {
        Self {
            mode: SamplerMode::OneShot,
            gain: 1.0,
            sync: false,
            quantize: false,
            key_lock: false,
        }
    }
}

pub(crate) struct Slot {
    pub pcm: Option<Arc<TrackPcm>>,
    pub bpm: Option<f64>,
    pub settings: SlotSettings,
    pub playing: bool,
    /// Pressed with quantize on: starts on the next beat.
    pending: bool,
    pos: f64,
    /// 0…1, ramping over FADE samples so starts and stops don't click.
    level: f32,
    /// Frames to wait before a sequenced start.
    delay: u32,
    // ponytail: one stretcher per slot, allocated up front (16 of them);
    // share a few if memory matters.
    stretcher: Box<KeyLock>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            pcm: None,
            bpm: None,
            settings: SlotSettings::default(),
            playing: false,
            pending: false,
            pos: 0.0,
            level: 0.0,
            delay: 0,
            // Like the decks' stretchers: set up for 48 kHz whatever the device.
            stretcher: Box::new(KeyLock::new(48_000)),
        }
    }
}

/// The longest block `render` takes (the core's sub-block).
const MAX_BLOCK: usize = 64;

pub(crate) struct Sampler {
    pub slots: [Slot; SAMPLER_SLOTS],
    /// 0–1.
    pub volume: f32,
    /// Key-locked output, allocated once.
    scratch: [[f32; MAX_BLOCK]; 2],
}

impl Default for Sampler {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            volume: 0.8,
            scratch: [[0.0; MAX_BLOCK]; 2],
        }
    }
}

impl Sampler {
    /// Starts a slot from the top (again, if it's playing), or stops it.
    /// With quantize on, a start waits for the next beat (see
    /// [`Sampler::start_pending`]).
    pub(crate) fn play(&mut self, slot: usize, play: bool) {
        let s = &mut self.slots[slot];
        if !play {
            s.playing = false;
            s.pending = false;
        } else if s.settings.quantize && s.pcm.is_some() {
            s.pending = true;
        } else {
            self.trigger(slot, 0);
        }
    }

    /// Starts the slots waiting for a beat whose beat falls in this block of
    /// `frames`, which moves the master deck from `from` to `to` beats, on
    /// a grid of `quantize` beats. Without a playing deck they start at once.
    pub(crate) fn start_pending(
        &mut self,
        beats: Option<(f64, f64)>,
        quantize: f64,
        frames: usize,
    ) {
        for slot in 0..SAMPLER_SLOTS {
            if !self.slots[slot].pending {
                continue;
            }
            let delay = match beats {
                Some((from, to)) if to > from && to - from < 1.0 && quantize > 0.0 => {
                    let at = (from / quantize).ceil() * quantize;
                    if at >= to {
                        continue;
                    }
                    ((at - from) / (to - from) * frames as f64) as u32
                }
                _ => 0,
            };
            self.slots[slot].pending = false;
            self.trigger(slot, delay);
        }
    }

    /// Starts a slot from the top after `delay` frames of the next render.
    pub(crate) fn trigger(&mut self, slot: usize, delay: u32) {
        let s = &mut self.slots[slot];
        if s.pcm.is_some() {
            s.pos = 0.0;
            s.level = 0.0;
            s.delay = delay;
            s.playing = true;
        }
    }

    /// Adds the playing slots into `left`/`right`.
    pub(crate) fn render(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        device_rate: f64,
        master_bpm: Option<f64>,
    ) {
        let step_level = 1.0 / FADE as f32;
        let n = left.len().min(MAX_BLOCK);
        let [scratch_l, scratch_r] = &mut self.scratch;
        for slot in &mut self.slots {
            let Some(pcm) = &slot.pcm else { continue };
            if !slot.playing && slot.level == 0.0 {
                continue;
            }
            let sample_rate = pcm.sample_rate() as f64;
            if sample_rate == 0.0 {
                continue;
            }
            let readable = pcm.decoded_frames();
            let done = pcm.is_done();
            let end = readable as f64 / sample_rate;
            let rate = match (slot.settings.sync, master_bpm, slot.bpm) {
                (true, Some(master), Some(bpm)) if bpm > 0.0 => master / bpm,
                _ => 1.0,
            };
            let step = rate / device_rate;
            let gain = slot.settings.gain.clamp(0.0, 1.0) * self.volume.clamp(0.0, 1.0);
            let skip = (slot.delay as usize).min(n);
            slot.delay -= skip as u32;
            // ponytail: a looped slot's wrap re-primes the stretcher (a few
            // ms smeared at the loop point); pass the loop if that's heard.
            let stretched = slot.settings.key_lock
                && (rate - 1.0).abs() > 1e-4
                && (key_lock::MIN_RATE..=key_lock::MAX_RATE).contains(&rate)
                && skip < n
                && slot.stretcher.render(
                    &**pcm,
                    readable,
                    done,
                    slot.pos,
                    rate,
                    None,
                    device_rate,
                    &mut scratch_l[skip..n],
                    &mut scratch_r[skip..n],
                );
            if !stretched {
                slot.stretcher.unprime();
            }
            for i in skip..n {
                if slot.pos * sample_rate + 3.0 > readable as f64 {
                    if !done {
                        break; // The decoder hasn't got here yet.
                    }
                    if slot.settings.mode == SamplerMode::Loop && end > 0.01 {
                        slot.pos %= end;
                    } else {
                        slot.playing = false;
                        slot.level = 0.0;
                        break;
                    }
                }
                let target = if slot.playing { 1.0 } else { 0.0 };
                slot.level = if target > slot.level {
                    (slot.level + step_level).min(1.0)
                } else {
                    (slot.level - step_level).max(0.0)
                };
                if slot.level == 0.0 && !slot.playing {
                    break;
                }
                let (l, r) = if stretched {
                    (scratch_l[i], scratch_r[i])
                } else {
                    read(&**pcm, sample_rate, readable, slot.pos)
                };
                let g = gain * slot.level;
                left[i] += l * g;
                right[i] += r * g;
                slot.pos += step;
            }
        }
    }
}

/// One slot, as the engine reports it.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SamplerSlotState {
    /// 1–16.
    pub slot: u8,
    pub track_id: Option<tuneox_core::TrackId>,
    pub path: Option<String>,
    /// The sample's BPM, for sync.
    pub bpm: Option<f64>,
    #[serde(flatten)]
    pub settings: SlotSettings,
    pub playing: bool,
}

/// The sampler, as the engine reports it.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SamplerState {
    /// 0–1.
    pub volume: f32,
    /// Loaded slots only.
    pub slots: Vec<SamplerSlotState>,
}

/// What the snapshot carries for the sampler.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct SamplerSnapshot {
    pub volume: f32,
    pub slots: [(SlotSettings, bool); SAMPLER_SLOTS],
}

impl Sampler {
    pub(crate) fn snapshot(&self) -> SamplerSnapshot {
        SamplerSnapshot {
            volume: self.volume,
            slots: std::array::from_fn(|i| {
                let s = &self.slots[i];
                (s.settings, s.playing || s.pending)
            }),
        }
    }
}
