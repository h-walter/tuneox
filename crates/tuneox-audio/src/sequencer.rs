//! The sampler sequencer (rekordbox's Sampler Sequencer): pad hits recorded
//! on the master deck's beat into a 1, 2 or 4-bar pattern that loops in time
//! with it. With no deck playing it runs on its own at the master tempo.
//!
//! Everything is fixed-size and `Copy`, so it runs on the audio thread
//! without allocating; whole patterns travel in the command queue by value.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::sampler::{SAMPLER_SLOTS, Sampler};

/// Most hits a pattern holds.
pub const SEQUENCER_STEPS: usize = 128;
/// Tempo when no deck has one.
const FREE_BPM: f64 = 120.0;
/// A clock step bigger than this (beats) is a jump, not playback: nothing fires.
const MAX_STEP_BEATS: f64 = 0.5;

/// One hit: a slot (0-based) at a beat of the pattern.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Step {
    pub slot: u8,
    pub beat: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pattern {
    pub steps: [Step; SEQUENCER_STEPS],
    pub len: usize,
    /// 1, 2 or 4.
    pub bars: u8,
}

impl Default for Pattern {
    fn default() -> Self {
        Self {
            steps: [Step::default(); SEQUENCER_STEPS],
            len: 0,
            bars: 1,
        }
    }
}

impl Pattern {
    fn beats(&self) -> f64 {
        self.bars as f64 * 4.0
    }

    fn retain(&mut self, keep: impl Fn(&Step) -> bool) {
        let mut n = 0;
        for i in 0..self.len {
            if keep(&self.steps[i]) {
                self.steps[n] = self.steps[i];
                n += 1;
            }
        }
        self.len = n;
    }
}

/// Changes to the sequencer; `None` leaves a setting alone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct SequencerUpdate {
    pub recording: Option<bool>,
    pub playing: Option<bool>,
    pub bars: Option<u8>,
    pub quantize_beats: Option<f64>,
    pub mute: Option<(usize, bool)>,
    /// Erase a slot's hits (Some(Some)) or all of them (Some(None)).
    pub erase: Option<Option<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sequencer {
    pub pattern: Pattern,
    pub recording: bool,
    pub playing: bool,
    /// Recorded hits snap to this many beats (0 = off).
    pub quantize_beats: f64,
    pub muted: [bool; SAMPLER_SLOTS],
    /// The clock: beats since a downbeat, as of the end of the last sub-block.
    pub beat: f64,
    /// Where each slot was last hit by hand, so a hit quantized forward
    /// isn't played a second time by the pattern.
    last_hit: [f64; SAMPLER_SLOTS],
}

impl Default for Sequencer {
    fn default() -> Self {
        Self {
            pattern: Pattern::default(),
            recording: false,
            playing: false,
            quantize_beats: 0.25,
            muted: [false; SAMPLER_SLOTS],
            beat: 0.0,
            last_hit: [f64::NAN; SAMPLER_SLOTS],
        }
    }
}

impl Sequencer {
    pub(crate) fn update(&mut self, u: SequencerUpdate) {
        if let Some(bars) = u.bars {
            self.pattern.bars = bars;
            let beats = self.pattern.beats() as f32;
            self.pattern.retain(|s| s.beat < beats);
        }
        if let Some(q) = u.quantize_beats {
            self.quantize_beats = q;
        }
        if let Some(playing) = u.playing {
            self.playing = playing;
            if !playing {
                self.recording = false;
            }
        }
        if let Some(recording) = u.recording {
            self.recording = recording;
            // Recording plays the pattern too, so takes layer up.
            self.playing |= recording;
        }
        if let Some((slot, muted)) = u.mute {
            self.muted[slot] = muted;
        }
        match u.erase {
            Some(Some(slot)) => self.pattern.retain(|s| s.slot as usize != slot),
            Some(None) => self.pattern.len = 0,
            None => {}
        }
    }

    pub(crate) fn set_pattern(&mut self, pattern: Pattern) {
        self.pattern = pattern;
    }

    /// A pad was pressed by hand: record it while recording.
    pub(crate) fn hit(&mut self, slot: usize) {
        if !self.recording {
            return;
        }
        let at = if self.quantize_beats > 0.0 {
            (self.beat / self.quantize_beats).round() * self.quantize_beats
        } else {
            self.beat
        };
        self.last_hit[slot] = at;
        let beat = at.rem_euclid(self.pattern.beats()) as f32;
        let p = &mut self.pattern;
        let taken = p.steps[..p.len]
            .iter()
            .any(|s| s.slot as usize == slot && (s.beat - beat).abs() < 1e-3);
        if !taken && p.len < SEQUENCER_STEPS {
            p.steps[p.len] = Step {
                slot: slot as u8,
                beat,
            };
            p.len += 1;
        }
    }

    /// Moves the clock over a sub-block of `frames`, from `from` to `to`
    /// beats (the master deck's), or freely at `bpm` without a deck, and
    /// starts the slots whose hits fall in it, each at its own frame.
    pub(crate) fn advance(
        &mut self,
        clock: Option<(f64, f64)>,
        bpm: Option<f64>,
        frames: usize,
        device_rate: f64,
        sampler: &mut Sampler,
    ) {
        let (from, to) = clock.unwrap_or_else(|| {
            let beats = frames as f64 / device_rate * bpm.unwrap_or(FREE_BPM) / 60.0;
            (self.beat, self.beat + beats)
        });
        self.beat = to;
        let step = to - from;
        if !self.playing || !(step > 0.0 && step < MAX_STEP_BEATS) {
            return;
        }
        let length = self.pattern.beats();
        let start = from.rem_euclid(length);
        let base = from - start;
        for s in &self.pattern.steps[..self.pattern.len] {
            let slot = s.slot as usize;
            if self.muted[slot] {
                continue;
            }
            // This pass or, past the pattern's end, the next one.
            let mut at = base + s.beat as f64;
            if at < from {
                at += length;
            }
            if at >= to || (at - self.last_hit[slot]).abs() < 1e-6 {
                continue;
            }
            let delay = ((at - from) / step * frames as f64) as u32;
            sampler.trigger(slot, delay);
        }
    }

    pub(crate) fn snapshot(&self) -> SequencerSnapshot {
        SequencerSnapshot {
            pattern: self.pattern,
            recording: self.recording,
            playing: self.playing,
            quantize_beats: self.quantize_beats,
            muted: self.muted,
            beat: self.beat.rem_euclid(self.pattern.beats()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SequencerSnapshot {
    pub pattern: Pattern,
    pub recording: bool,
    pub playing: bool,
    pub quantize_beats: f64,
    pub muted: [bool; SAMPLER_SLOTS],
    pub beat: f64,
}

impl Default for SequencerSnapshot {
    fn default() -> Self {
        Sequencer::default().snapshot()
    }
}

/// A hit in a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SequencerStep {
    /// Sampler slot, 1–16.
    pub slot: u8,
    /// Beats from the pattern's start (0 = its first downbeat).
    pub beat: f64,
}

/// The sequencer, as the engine reports it.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SequencerState {
    pub recording: bool,
    pub playing: bool,
    /// Pattern length: 1, 2 or 4 bars.
    pub bars: u8,
    /// Recorded hits snap to this many beats (0 = off).
    pub quantize_beats: f64,
    /// Where the pattern is now, in beats.
    pub beat: f64,
    /// Slots (1–16) whose hits are muted.
    pub muted: Vec<u8>,
    /// The pattern's hits in time order.
    pub steps: Vec<SequencerStep>,
}

impl From<SequencerSnapshot> for SequencerState {
    fn from(s: SequencerSnapshot) -> Self {
        let mut steps: Vec<SequencerStep> = s.pattern.steps[..s.pattern.len]
            .iter()
            .map(|p| SequencerStep {
                slot: p.slot + 1,
                beat: p.beat as f64,
            })
            .collect();
        steps.sort_by(|a, b| a.beat.total_cmp(&b.beat).then(a.slot.cmp(&b.slot)));
        Self {
            recording: s.recording,
            playing: s.playing,
            bars: s.pattern.bars,
            quantize_beats: s.quantize_beats,
            beat: s.beat,
            muted: (1..=SAMPLER_SLOTS as u8)
                .filter(|&k| s.muted[k as usize - 1])
                .collect(),
            steps,
        }
    }
}
