//! The sampler sequencer's commands: record pad hits into a 1, 2 or 4-bar
//! pattern on the master deck's beat, play it, and keep patterns in the
//! library (saving is paid in rekordbox; free here).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::{SequencerState, SequencerStep};
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, NoInput, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SlotMute {
    /// 1–16.
    pub slot: u8,
    pub muted: bool,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequencerSetInput {
    /// Record pad presses into the pattern (also starts playing it).
    #[serde(default)]
    pub record: Option<bool>,
    /// Play or stop the pattern (stopping ends recording).
    #[serde(default)]
    pub play: Option<bool>,
    /// Pattern length: 1, 2 or 4 bars. Shortening drops the hits past the end.
    #[serde(default)]
    pub bars: Option<u8>,
    /// Recorded hits snap to this many beats: 0 (off), 0.125, 0.25, 0.5 or 1.
    #[serde(default)]
    pub quantize_beats: Option<f64>,
    /// Mute or unmute one slot's hits.
    #[serde(default)]
    pub mute: Option<SlotMute>,
    /// Erase one slot's hits (1–16).
    #[serde(default)]
    pub erase: Option<u8>,
    /// Erase every hit.
    #[serde(default)]
    pub erase_all: bool,
}

pub struct SequencerSet;

impl Command for SequencerSet {
    const NAME: &'static str = "sequencer_set";
    const DESCRIPTION: &'static str = "The sampler sequencer (rekordbox's Sampler Sequencer): `record` records sampler pad presses (sampler_play) into a pattern, quantized to the master deck's beat, and plays it; `play` starts/stops it; `bars` sets the length (1, 2 or 4); `quantize_beats` the snap (0 = off, 0.125–1); `mute` silences a slot's hits; `erase`/`erase_all` delete hits. The pattern loops in time with the master deck (the sync master, else the playing deck), or at 120 BPM with no deck playing. Settings left out don't change.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SequencerSetInput;
    type Output = SequencerState;

    fn run(ctx: &mut Context, input: SequencerSetInput) -> Result<SequencerState> {
        let erase = match (input.erase, input.erase_all) {
            (Some(_), true) => {
                return Err(Error::InvalidInput(
                    "give erase (a slot) or erase_all, not both".into(),
                ));
            }
            (Some(slot), false) => Some(Some(slot)),
            (None, true) => Some(None),
            (None, false) => None,
        };
        Ok(ctx.engine()?.sequencer_set(
            input.record,
            input.play,
            input.bars,
            input.quantize_beats,
            input.mute.map(|m| (m.slot, m.muted)),
            erase,
        )?)
    }
}

pub struct SequencerStatus;

impl Command for SequencerStatus {
    const NAME: &'static str = "sequencer_status";
    const DESCRIPTION: &'static str = "The sampler sequencer: recording, playing, length in bars, quantize, the position in the pattern (beats), muted slots and the pattern's hits (slot, beat).";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = SequencerState;

    fn run(ctx: &mut Context, _: NoInput) -> Result<SequencerState> {
        Ok(ctx.engine()?.sequencer())
    }
}

/// A sampler slot's sample, kept with a pattern.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PatternSlot {
    /// 1–16.
    pub slot: u8,
    pub track_id: TrackId,
}

/// A saved pattern.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SequencerPattern {
    pub id: i64,
    pub name: String,
    pub bars: u8,
    pub quantize_beats: f64,
    pub steps: Vec<SequencerStep>,
    /// The samples its slots held when it was saved.
    pub slots: Vec<PatternSlot>,
}

/// What the library stores (the pattern without its id and name).
#[derive(Serialize, Deserialize)]
struct Stored {
    bars: u8,
    quantize_beats: f64,
    steps: Vec<SequencerStep>,
    slots: Vec<PatternSlot>,
}

fn patterns(ctx: &Context) -> Result<Vec<SequencerPattern>> {
    Ok(ctx
        .library
        .sequencer_patterns()?
        .into_iter()
        .filter_map(|(id, name, json)| {
            let s: Stored = serde_json::from_str(&json).ok()?;
            Some(SequencerPattern {
                id,
                name,
                bars: s.bars,
                quantize_beats: s.quantize_beats,
                steps: s.steps,
                slots: s.slots,
            })
        })
        .collect())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequencerSaveInput {
    /// Saving under an existing name replaces that pattern.
    pub name: String,
}

pub struct SequencerSave;

impl Command for SequencerSave {
    const NAME: &'static str = "sequencer_save";
    const DESCRIPTION: &'static str = "Saves the sequencer's pattern in the library under a name (replacing one of that name), with the tracks in the slots it plays. Free (paid in rekordbox).";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = SequencerSaveInput;
    type Output = SequencerPattern;

    fn run(ctx: &mut Context, input: SequencerSaveInput) -> Result<SequencerPattern> {
        let engine = ctx.engine()?;
        let state = engine.sequencer();
        let slots = engine
            .sampler()
            .slots
            .iter()
            .filter(|s| state.steps.iter().any(|h| h.slot == s.slot))
            .filter_map(|s| {
                Some(PatternSlot {
                    slot: s.slot,
                    track_id: s.track_id?,
                })
            })
            .collect();
        let stored = Stored {
            bars: state.bars,
            quantize_beats: state.quantize_beats,
            steps: state.steps,
            slots,
        };
        let json = serde_json::to_string(&stored).expect("JSON");
        let id = ctx.library.save_sequencer_pattern(&input.name, &json)?;
        Ok(SequencerPattern {
            id,
            name: input.name.trim().to_string(),
            bars: stored.bars,
            quantize_beats: stored.quantize_beats,
            steps: stored.steps,
            slots: stored.slots,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequencerPatternInput {
    pub id: i64,
}

pub struct SequencerLoad;

impl Command for SequencerLoad {
    const NAME: &'static str = "sequencer_load";
    const DESCRIPTION: &'static str = "Loads a saved pattern into the sequencer, and its samples into their sampler slots (tracks no longer in the library are skipped). Playing or not stays as it is.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SequencerPatternInput;
    type Output = SequencerState;

    fn run(ctx: &mut Context, input: SequencerPatternInput) -> Result<SequencerState> {
        let pattern = patterns(ctx)?
            .into_iter()
            .find(|p| p.id == input.id)
            .ok_or_else(|| Error::NotFound(format!("sequencer pattern {}", input.id)))?;
        for s in &pattern.slots {
            let _ = crate::run_json(
                ctx,
                "sampler_load",
                serde_json::json!({ "slot": s.slot, "track_id": s.track_id }),
            );
        }
        let engine = ctx.engine()?;
        engine.sequencer_set(None, None, None, Some(pattern.quantize_beats), None, None)?;
        Ok(engine.sequencer_pattern(pattern.bars, &pattern.steps)?)
    }
}

pub struct SequencerList;

#[derive(Debug, Serialize, JsonSchema)]
pub struct SequencerListOutput {
    pub patterns: Vec<SequencerPattern>,
}

impl Command for SequencerList {
    const NAME: &'static str = "sequencer_list";
    const DESCRIPTION: &'static str =
        "Saved sequencer patterns, by name: id, length, hits and the slots' tracks.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = SequencerListOutput;

    fn run(ctx: &mut Context, _: NoInput) -> Result<SequencerListOutput> {
        Ok(SequencerListOutput {
            patterns: patterns(ctx)?,
        })
    }
}

pub struct SequencerDelete;

impl Command for SequencerDelete {
    const NAME: &'static str = "sequencer_delete";
    const DESCRIPTION: &'static str = "Deletes a saved sequencer pattern.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = SequencerPatternInput;
    type Output = SequencerListOutput;

    fn run(ctx: &mut Context, input: SequencerPatternInput) -> Result<SequencerListOutput> {
        ctx.library.delete_sequencer_pattern(input.id)?;
        SequencerList::run(ctx, NoInput {})
    }
}
