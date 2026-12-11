//! The sampler: 16 slots that each play a sample into the master bus,
//! one-shot or looped, at its own gain, optionally synced to the master
//! tempo (by speed: the pitch follows, like vinyl). Like the decks it never
//! allocates or frees on the audio thread: a replaced sample goes back to
//! the core to be freed.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::deck::{FADE, read};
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
}

impl Default for SlotSettings {
    fn default() -> Self {
        Self {
            mode: SamplerMode::OneShot,
            gain: 1.0,
            sync: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Slot {
    pub pcm: Option<Arc<TrackPcm>>,
    pub bpm: Option<f64>,
    pub settings: SlotSettings,
    pub playing: bool,
    pos: f64,
    /// 0…1, ramping over FADE samples so starts and stops don't click.
    level: f32,
    /// Frames to wait before a sequenced start.
    delay: u32,
}

pub(crate) struct Sampler {
    pub slots: [Slot; SAMPLER_SLOTS],
    /// 0–1.
    pub volume: f32,
}

impl Default for Sampler {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            volume: 0.8,
        }
    }
}

impl Sampler {
    /// Starts a slot from the top (again, if it's playing), or stops it.
    pub(crate) fn play(&mut self, slot: usize, play: bool) {
        if play {
            self.trigger(slot, 0);
        } else {
            self.slots[slot].playing = false;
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
            for i in 0..left.len() {
                if slot.delay > 0 {
                    slot.delay -= 1;
                    continue;
                }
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
                let (l, r) = read(&**pcm, sample_rate, readable, slot.pos);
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
            slots: std::array::from_fn(|i| (self.slots[i].settings, self.slots[i].playing)),
        }
    }
}
