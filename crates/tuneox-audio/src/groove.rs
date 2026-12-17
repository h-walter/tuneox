//! GROOVE CIRCUIT: per deck, two banks of four drum loops that play locked
//! to the deck's bars. SINGLE swaps the track's drums stem for one loop;
//! MULTI adds loops on top. See docs/specs/performance-extras.md Part 3.
//!
//! A slot reads its audio at the position the deck's beat calls for, so it
//! can't drift; the cost is that its pitch follows the tempo ratio.
// ponytail: resampled, not time-stretched; feed slots through KeyLock if
// loops far from the deck's tempo sound off.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::fx::{BeatFx, BeatFxSettings, BeatUnit, FxChannel};
use crate::pcm::TrackPcm;

/// Two banks (A, B) of four.
pub const DRUM_SLOTS: usize = 8;
/// Longest loop, in beats.
pub const MAX_DRUM_BEATS: f64 = 32.0;
const FADE_S: f32 = 0.005;

#[derive(Default)]
pub(crate) struct Slot {
    pub pcm: Option<Arc<TrackPcm>>,
    /// Seconds into the audio where beat 0 of the loop is.
    pub start: f64,
    pub bpm: f64,
    pub beats: f64,
    pub gain: f32,
    pub playing: bool,
    level: f32,
}

impl Slot {
    fn sounding(&self) -> bool {
        self.pcm.is_some() && (self.playing || self.level > 0.0)
    }
}

/// One deck's drum slots.
pub(crate) struct Groove {
    pub slots: [Slot; DRUM_SLOTS],
    pub multi: bool,
    pub gain: f32,
    /// The drums stem's level before SINGLE muted it.
    pub saved_drums: Option<f32>,
    /// DRUM ROLL: (length in beats, the beat it started on).
    pub roll: Option<(f64, f64)>,
    pub fx: BeatUnit,
    buf: [Vec<f32>; 2],
}

impl Groove {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            slots: Default::default(),
            multi: false,
            gain: 1.0,
            saved_drums: None,
            roll: None,
            fx: BeatUnit::new(sample_rate),
            buf: [
                vec![0.0; crate::core::MAX_BLOCK],
                vec![0.0; crate::core::MAX_BLOCK],
            ],
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.slots.iter().any(Slot::sounding) || !self.fx.idle()
    }

    pub(crate) fn any_playing(&self) -> bool {
        self.slots.iter().any(|s| s.playing)
    }

    /// Starts slot `i` (stopping the one in the same place in the other
    /// bank, and in SINGLE every other one) or stops it.
    pub(crate) fn play(&mut self, i: usize, play: bool) {
        if play && self.slots[i].pcm.is_none() {
            return;
        }
        if play {
            for (j, s) in self.slots.iter_mut().enumerate() {
                if j != i && (!self.multi || j % 4 == i % 4) {
                    s.playing = false;
                }
            }
        }
        self.slots[i].playing = play;
    }

    pub(crate) fn stop_all(&mut self) {
        for s in &mut self.slots {
            s.playing = false;
        }
        self.roll = None;
    }

    /// DRUM ROLL on (from `beat`, the deck's) or off.
    pub(crate) fn set_roll(&mut self, beats: Option<f64>, beat: Option<f64>) {
        self.roll = match (beats, beat) {
            (Some(len), Some(at)) => {
                Some((len, self.roll.map_or((at / len).floor() * len, |r| r.1)))
            }
            _ => None,
        };
    }

    /// DRUM FX: a Beat FX on the drum slots while held.
    pub(crate) fn set_fx(&mut self, fx: BeatFx, beats: f32, on: bool) {
        self.fx.settings = BeatFxSettings {
            fx,
            beats,
            level: 1.0,
            on,
            channel: FxChannel::Master,
        };
    }

    /// Adds the slots, at the deck's bar-aligned beats going from `from` to
    /// `to` over the block, into `left`/`right`.
    pub(crate) fn render(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        from: f64,
        to: f64,
        rate: f64,
        bpm: Option<f64>,
    ) {
        let n = left.len();
        // A jump (hot cue, seek) holds the new phase for this block.
        let from = if to < from || to - from > 0.5 {
            to
        } else {
            from
        };
        let fade = 1.0 - (-1.0 / (FADE_S * rate as f32)).exp();
        let [bl, br] = &mut self.buf;
        bl[..n].fill(0.0);
        br[..n].fill(0.0);
        for slot in self.slots.iter_mut().filter(|s| s.sounding()) {
            let Some(pcm) = &slot.pcm else { continue };
            let sr = pcm.sample_rate() as f64;
            let readable = pcm.decoded_frames();
            if sr == 0.0 || slot.bpm <= 0.0 || slot.beats <= 0.0 {
                continue;
            }
            let target = if slot.playing { 1.0 } else { 0.0 };
            for i in 0..n {
                let mut beat = from + (to - from) * i as f64 / n as f64;
                if let Some((len, at)) = self.roll {
                    beat = at + (beat - at).rem_euclid(len);
                }
                let t = slot.start + beat.rem_euclid(slot.beats) * 60.0 / slot.bpm;
                let x = t * sr;
                let k = x.floor();
                let f = (x - k) as f32;
                let (a, b) = pcm.frame(k as i64, readable);
                let (c, d) = pcm.frame(k as i64 + 1, readable);
                slot.level += (target - slot.level) * fade;
                let g = slot.level * slot.gain;
                bl[i] += (a + (c - a) * f) * g;
                br[i] += (b + (d - b) * f) * g;
            }
            if !slot.playing && slot.level < 1e-4 {
                slot.level = 0.0;
            }
        }
        if !self.fx.idle() {
            self.fx.process(&mut bl[..n], &mut br[..n], bpm);
        }
        for i in 0..n {
            left[i] += bl[i] * self.gain;
            right[i] += br[i] * self.gain;
        }
    }

    pub(crate) fn state(&self) -> GrooveState {
        GrooveState {
            mode: if self.multi {
                DrumMode::Multi
            } else {
                DrumMode::Single
            },
            gain: self.gain,
            roll: self.roll.map(|r| r.0),
            fx: self.fx.settings.on.then_some(self.fx.settings.fx),
            slots: std::array::from_fn(|i| {
                let s = &self.slots[i];
                DrumSlotState {
                    loaded: s.pcm.is_some(),
                    playing: s.playing,
                    gain: s.gain,
                    bpm: s.bpm,
                    beats: s.beats,
                }
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrumMode {
    /// One loop at a time, replacing the track's drums stem.
    #[default]
    Single,
    /// Loops add to the track's drums.
    Multi,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct DrumSlotState {
    pub loaded: bool,
    pub playing: bool,
    /// 0–1.
    pub gain: f32,
    pub bpm: f64,
    /// The loop's length.
    pub beats: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct GrooveState {
    pub mode: DrumMode,
    /// DRUM SWAP GAIN, 0–1.
    pub gain: f32,
    /// DRUM ROLL's length while held.
    pub roll: Option<f64>,
    /// The DRUM FX while held.
    pub fx: Option<BeatFx>,
    /// Bank A is 1–4, bank B 5–8.
    pub slots: [DrumSlotState; DRUM_SLOTS],
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop whose every beat is a different constant level: beat b reads b + 1 tenths.
    fn stepped(beats: usize) -> Arc<TrackPcm> {
        let sr = 1000;
        let samples: Vec<f32> = (0..beats * sr / 2)
            .flat_map(|i| [((i * 2 / sr) + 1) as f32 / 10.0; 2])
            .collect();
        Arc::new(TrackPcm::from_samples(sr as u32, 2, &samples))
    }

    fn groove(beats: f64) -> Groove {
        let mut g = Groove::new(48_000.0);
        g.slots[0] = Slot {
            pcm: Some(stepped(beats as usize)),
            start: 0.0,
            bpm: 120.0,
            beats,
            gain: 1.0,
            ..Slot::default()
        };
        g.play(0, true);
        g
    }

    /// The level heard at deck beat `beat` once the fade-in is over.
    fn at(g: &mut Groove, beat: f64) -> f32 {
        let (mut l, mut r) = (vec![0.0; 64], vec![0.0; 64]);
        for _ in 0..30 {
            l.fill(0.0);
            g.render(&mut l, &mut r, beat, beat, 48_000.0, Some(120.0));
        }
        l[63]
    }

    #[test]
    fn a_slot_follows_the_decks_beat_and_wraps_at_its_length() {
        let mut g = groove(4.0);
        assert!((at(&mut g, 1.5) - 0.2).abs() < 1e-3, "beat 1 of the loop");
        assert!(
            (at(&mut g, 6.5) - 0.3).abs() < 1e-3,
            "deck beat 6 is loop beat 2"
        );
        g.set_roll(Some(1.0), Some(6.5));
        assert!(
            (at(&mut g, 9.5) - 0.3).abs() < 1e-3,
            "rolling: beat 6 over and over"
        );
        g.set_roll(None, None);
        assert!((at(&mut g, 9.5) - 0.2).abs() < 1e-3);
    }

    #[test]
    fn single_plays_one_slot_and_multi_one_per_place() {
        let mut g = groove(4.0);
        for i in [1, 4, 5] {
            g.slots[i].pcm = g.slots[0].pcm.clone();
        }
        g.play(1, true);
        assert!(
            !g.slots[0].playing && g.slots[1].playing,
            "single: one at a time"
        );
        g.multi = true;
        g.play(0, true);
        g.play(4, true);
        assert!(
            g.slots[1].playing && !g.slots[0].playing && g.slots[4].playing,
            "multi: not A1 and B1 together"
        );
        g.play(2, true);
        assert!(!g.slots[2].playing, "an empty slot doesn't play");
    }
}
