//! The dual player: two decks and a mixer, for testing transitions like
//! rekordbox's DUAL PLAYER (research/rekordbox-decks.md).
//!
//! Every command returns the state it leaves behind. Positions are
//! microseconds from the start of the track; `DeckState` is a clock
//! (`position_us` at `at_ms`, moving at `rate`) rather than a snapshot, so
//! front ends animate the playhead themselves. The audio engine starts on
//! the first command that needs it.
//!
//! Cue edits made on a deck are saved to the deck's track in the library,
//! as rekordbox does: a hot cue stored from an empty pad, hot cue and memory
//! cue deletes, memory cues set with MEMORY, and A-GAIN trims. Those
//! commands are effect class `edit`; the rest are `playback`.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::{
    BendDirection, CensorState, DeckState, Engine, LoadRequest, MemoryCueTarget,
    MixerSettingsUpdate, MixerState, PlayerStatus, PreviewRequest, PreviewState, ScrubAction,
    Source, SyncMode, SyncPhase,
};
use tuneox_core::{Cue, TrackId, TrackInfo};
use tuneox_library::Library;

use crate::library::NoInput;
use crate::saves::Save;
use crate::{Command, Context, Effect, Error, Result};

/// A deck, 1–4.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckInput {
    /// 1–4.
    pub deck: u8,
}

/// A button going down or coming back up. CUE, gated hot cues and pitch
/// bend act while held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ButtonAction {
    Press,
    Release,
}

impl ButtonAction {
    fn pressed(self) -> bool {
        self == ButtonAction::Press
    }
}

fn check_deck(deck: u8) -> Result<u8> {
    match deck {
        1..=4 => Ok(deck),
        _ => Err(Error::InvalidInput(format!(
            "deck must be 1 to 4, not {deck}"
        ))),
    }
}

/// Runs `f` on the engine (starting it if needed) for a valid deck.
fn on_deck<T>(
    ctx: &mut Context,
    deck: u8,
    f: impl FnOnce(&Engine, u8) -> tuneox_audio::Result<T>,
) -> Result<T> {
    let deck = check_deck(deck)?;
    Ok(f(ctx.engine()?, deck)?)
}

/// Declares a command that takes only a deck.
macro_rules! deck_command {
    ($command:ident, $name:literal, $description:literal, $method:ident) => {
        pub struct $command;

        impl Command for $command {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = $description;
            const EFFECT: Effect = Effect::Playback;
            const PLAYER: bool = true;
            type Input = DeckInput;
            type Output = DeckState;

            fn run(ctx: &mut Context, input: DeckInput) -> Result<DeckState> {
                on_deck(ctx, input.deck, |e, d| e.$method(d))
            }
        }
    };
}

pub struct DeckLoad;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckLoadInput {
    /// 1–4.
    pub deck: u8,
    pub track_id: TrackId,
    /// Auto gain in dB. Defaults to the track's own: an A-GAIN trim saved in
    /// TuneOx as set, a gain imported from rekordbox capped at ±12 dB, or
    /// 0 dB if it has none.
    pub auto_gain_db: Option<f32>,
}

/// The most auto gain an imported rekordbox value can apply. rekordbox
/// stores gains above +15 dB only for short sound effects.
const MAX_IMPORTED_GAIN_DB: f64 = 12.0;

/// The auto gain a library track plays at. An A-GAIN trim saved in TuneOx
/// plays as set (the mixer's own ±24 dB range applies), so reloading a track
/// gives back what was saved; a gain imported from rekordbox is capped.
pub(crate) fn track_gain_db(
    library: &Library,
    id: TrackId,
    info: &TrackInfo,
) -> Result<Option<f32>> {
    let edited = library.gain_edited(id)?;
    Ok(info.auto_gain_db.map(|db| {
        if edited {
            db as f32
        } else {
            db.clamp(-MAX_IMPORTED_GAIN_DB, MAX_IMPORTED_GAIN_DB) as f32
        }
    }))
}

/// What a deck holding a track takes from the library: its cues, beat grid
/// and auto gain.
pub(crate) type DeckView = (
    Vec<Cue>,
    Option<tuneox_core::BeatGrid>,
    Option<f32>,
    Vec<CensorState>,
);

/// The tracks on the decks, with what each takes from the library.
pub(crate) fn deck_views(engine: &Engine, library: &Library) -> Vec<(TrackId, DeckView)> {
    let mut out: Vec<(TrackId, DeckView)> = Vec::new();
    for deck in 1..=4 {
        let Some(track) = engine.deck(deck).ok().and_then(|d| d.track_id) else {
            continue;
        };
        if out.iter().all(|(t, _)| *t != track)
            && let Ok(view) = deck_view(library, track)
        {
            out.push((track, view));
        }
    }
    out
}

pub(crate) fn deck_view(library: &Library, track: TrackId) -> Result<DeckView> {
    let gain = match library.track(track)? {
        Some(t) => track_gain_db(library, track, &t.info)?,
        None => None,
    };
    Ok((
        library.cues(track)?,
        library.beat_grid(track)?,
        gain,
        crate::censors::deck_censors(library, track)?,
    ))
}

/// Shows on the decks whatever the library changed since `before`, so an
/// edit made anywhere (a command, undo, analysis, an import) is on the
/// decks at once. Only what changed is pushed: a deck edit still on its way
/// to the library isn't overwritten by an unrelated edit.
pub(crate) fn push_deck_views(engine: &Engine, library: &Library, before: &[(TrackId, DeckView)]) {
    for (track, (cues, grid, gain, censors)) in before {
        let Ok((now_cues, now_grid, now_gain, now_censors)) = deck_view(library, *track) else {
            continue;
        };
        if now_censors != *censors {
            let _ = engine.set_censors(*track, &now_censors);
        }
        if now_cues != *cues {
            let _ = engine.reset_cues(*track, &now_cues);
        }
        if now_grid != *grid {
            let _ = engine.set_grid(*track, now_grid.as_ref());
        }
        if now_gain != *gain {
            for deck in engine.decks_with(*track) {
                let _ = engine.set_mixer(MixerSettingsUpdate {
                    deck: Some(deck),
                    auto_gain_db: Some(now_gain.unwrap_or(0.0)),
                    ..Default::default()
                });
            }
        }
    }
}

/// A library track and its audio file.
pub(crate) fn track_file(ctx: &Context, id: TrackId) -> Result<(TrackInfo, PathBuf)> {
    let track = ctx
        .library
        .track(id)?
        .ok_or_else(|| Error::NotFound(format!("track {id}")))?;
    let path = PathBuf::from(&track.info.path);
    if !path.is_file() {
        return Err(Error::NotFound(format!(
            "the audio file of \"{}\": {}",
            track.info.title,
            path.display()
        )));
    }
    Ok((track.info, path))
}

impl Command for DeckLoad {
    const NAME: &'static str = "deck_load";
    const DESCRIPTION: &'static str = "Loads a library track onto deck 1–4 with its beat grid, hot cues (pads A–P) and memory cues. The deck parks at 0:00, paused, with no cue point and no loop; if it was sync master, master passes to the other deck. Returns at once while the file decodes in the background (`loading`); it can play as soon as audio is ready.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckLoadInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckLoadInput) -> Result<DeckState> {
        let deck = check_deck(input.deck)?;
        let id = input.track_id;
        // Cues set a moment ago may still be on their way to the library.
        // ponytail: reloading that same track during a long import still
        // waits for the import's lock; overlay the queued edits if it shows.
        ctx.flush_saves_for(id);
        let mut request = load_request(ctx, id)?;
        if input.auto_gain_db.is_some() {
            request.auto_gain_db = input.auto_gain_db;
        }
        let censors = crate::censors::deck_censors(&ctx.library, id)?;
        let engine = ctx.engine()?;
        engine.load(deck, request)?;
        engine.set_censors(id, &censors)?;
        let state = engine.deck(deck)?;
        crate::analysis::queue_own_waveforms(ctx, id);
        Ok(state)
    }
}

/// A library track with its grid, cues and auto gain, ready for a deck.
pub(crate) fn load_request(ctx: &Context, id: TrackId) -> Result<LoadRequest> {
    let (info, path) = track_file(ctx, id)?;
    Ok(LoadRequest {
        track_id: Some(id),
        source: Source::File(path),
        beat_grid: ctx.library.beat_grid(id)?,
        cues: ctx.library.cues(id)?,
        bpm: info.bpm,
        duration_secs: info.duration_secs,
        auto_gain_db: track_gain_db(&ctx.library, id, &info)?,
    })
}

deck_command!(
    DeckPlay,
    "deck_play",
    "Starts playback on a deck. While CUE is held from pause, PLAY keeps the deck playing after CUE is released.",
    play
);

deck_command!(DeckPause, "deck_pause", "Pauses a deck where it is.", pause);

pub struct DeckCue;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckCueInput {
    /// 1–4.
    pub deck: u8,
    pub action: ButtonAction,
}

impl Command for DeckCue {
    const NAME: &'static str = "deck_cue";
    const DESCRIPTION: &'static str = "The CUE button. Press while playing: jump back to the cue point (the start if none is set) and pause. Press while paused away from the cue point: set the cue point there (snapped to the beat with quantize). Press while paused at the cue point: play while held; release returns to the cue point and pauses, unless PLAY was pressed meanwhile.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckCueInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckCueInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.cue(d, input.action.pressed()))
    }
}

pub struct DeckHotCue;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckHotCueInput {
    /// 1–4.
    pub deck: u8,
    /// Pad 0 = A … 7 = H.
    pub slot: u8,
    pub action: ButtonAction,
}

impl Command for DeckHotCue {
    const NAME: &'static str = "deck_hot_cue";
    const DESCRIPTION: &'static str = "A hot cue pad (slot 0 = A … 15 = P). A stored pad jumps there and plays, also from pause (with quantize while playing, keeping the beat phase); a hot loop starts looping. An empty pad stores the current position (snapped with quantize), or the playing loop as a hot loop, and saves it to the track in the library (as rekordbox does). With player_set_hot_cue_gate on, a pad pressed while paused plays only until released.";
    // Pressing an empty pad saves a hot cue to the library.
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = DeckHotCueInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckHotCueInput) -> Result<DeckState> {
        let deck = check_deck(input.deck)?;
        let engine = ctx.engine()?.clone();
        let pressed = input.action.pressed();
        let slot = input.slot;
        let was_empty = pressed && !engine.deck(deck)?.hot_cues.iter().any(|c| c.slot == slot);
        let state = engine.hot_cue(deck, slot, pressed)?;
        if was_empty
            && let (Some(track), Some(stored)) = (
                state.track_id,
                state.hot_cues.iter().find(|c| c.slot == slot),
            )
        {
            let cue = Cue {
                hot_cue: Some(slot),
                start_us: stored.start_us,
                end_us: stored.end_us,
                color: stored.color,
                comment: stored.comment.clone(),
                active_loop: false,
            };
            ctx.save(Save::AddCue { track, cue })?;
        }
        // A Stem Cue sets the stems too, once they're separated.
        if pressed
            && !was_empty
            && let Some(track) = state.track_id
            && let Some(levels) = ctx.library.stem_cue(track, slot)?
            && let Ok(with_stems) = crate::stems::set_levels(ctx, deck, levels.map(Some))
        {
            return Ok(with_stems);
        }
        Ok(state)
    }
}

pub struct DeckHotCueDelete;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckHotCueDeleteInput {
    /// 1–4.
    pub deck: u8,
    /// Pad 0 = A … 7 = H.
    pub slot: u8,
}

impl Command for DeckHotCueDelete {
    const NAME: &'static str = "deck_hot_cue_delete";
    const DESCRIPTION: &'static str = "Clears a hot cue pad (slot 0 = A … 15 = P) on a deck and deletes that hot cue from the track in the library. An empty pad is left alone.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = DeckHotCueDeleteInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckHotCueDeleteInput) -> Result<DeckState> {
        let deck = check_deck(input.deck)?;
        let (state, removed) = ctx.engine()?.hot_cue_delete(deck, input.slot)?;
        if let (Some(track), Some(_)) = (state.track_id, removed) {
            ctx.save(Save::DeleteHotCue {
                track,
                slot: input.slot,
            })?;
        }
        Ok(state)
    }
}

pub struct DeckMemoryCue;

/// What a memory cue command does. Only calling exists for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCueAction {
    Call,
}

/// A memory cue by index (0 = the earliest), or relative to the playhead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum MemoryCueTargetInput {
    Index(u8),
    Step(MemoryCueStep),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCueStep {
    Next,
    Prev,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckMemoryCueInput {
    /// 1–4.
    pub deck: u8,
    pub action: MemoryCueAction,
    /// An index into the deck's `memory_cues` (0 = the earliest), or
    /// "next" / "prev" for the one after / before the playhead.
    pub target: MemoryCueTargetInput,
}

impl Command for DeckMemoryCue {
    const NAME: &'static str = "deck_memory_cue";
    const DESCRIPTION: &'static str = "Calls a memory cue or memory loop: jumps there and pauses, and it becomes the cue point. A memory loop is armed, so deck_play loops it. Target an index in the deck's `memory_cues` (0 = earliest) or \"next\"/\"prev\" relative to the playhead.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckMemoryCueInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckMemoryCueInput) -> Result<DeckState> {
        let MemoryCueAction::Call = input.action;
        let target = match input.target {
            MemoryCueTargetInput::Index(i) => MemoryCueTarget::Index(i),
            MemoryCueTargetInput::Step(MemoryCueStep::Next) => MemoryCueTarget::Next,
            MemoryCueTargetInput::Step(MemoryCueStep::Prev) => MemoryCueTarget::Previous,
        };
        on_deck(ctx, input.deck, |e, d| e.memory_cue(d, target))
    }
}

pub struct DeckMemoryCueSet;

impl Command for DeckMemoryCueSet {
    const NAME: &'static str = "deck_memory_cue_set";
    const DESCRIPTION: &'static str = "rekordbox's MEMORY button: saves a memory cue on the deck and to the track in the library. During a loop it saves the loop as a memory loop; just after one (the loop was set after the cue point) the last loop; otherwise the cue point (set it with deck_cue while paused). Up to 10 per track, as in rekordbox; saving one that's already there changes nothing. Fails if there's no cue point or loop to save.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = DeckInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckInput) -> Result<DeckState> {
        let deck = check_deck(input.deck)?;
        let (state, added) = ctx.engine()?.memory_cue_set(deck)?;
        if let (Some(track), Some(cue)) = (state.track_id, added) {
            ctx.save(Save::AddCue { track, cue })?;
        }
        Ok(state)
    }
}

pub struct DeckMemoryCueDelete;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckMemoryCueDeleteInput {
    /// 1–4.
    pub deck: u8,
    /// The memory cue's `index` in the deck's `memory_cues` (0 = the
    /// earliest).
    pub index: u8,
}

impl Command for DeckMemoryCueDelete {
    const NAME: &'static str = "deck_memory_cue_delete";
    const DESCRIPTION: &'static str = "Deletes a memory cue or memory loop, by its index in the deck's `memory_cues` (0 = the earliest), from the deck and from the track in the library. The later ones move up an index.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = DeckMemoryCueDeleteInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckMemoryCueDeleteInput) -> Result<DeckState> {
        let deck = check_deck(input.deck)?;
        let (state, removed) = ctx.engine()?.memory_cue_delete(deck, input.index)?;
        if let Some(track) = state.track_id {
            ctx.save(Save::DeleteMemoryCue {
                track,
                start_us: removed.start_us,
                end_us: removed.end_us,
            })?;
        }
        Ok(state)
    }
}

pub struct DeckSeek;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSeekInput {
    /// 1–4.
    pub deck: u8,
    /// Microseconds from the start of the track.
    pub position_us: i64,
}

impl Command for DeckSeek {
    const NAME: &'static str = "deck_seek";
    const DESCRIPTION: &'static str = "Moves a deck's playhead (like needle search), keeping it playing or paused. Leaving an active loop ends it.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSeekInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSeekInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.seek(d, input.position_us))
    }
}

pub struct DeckScrub;

/// A phase of a scrub (dragging the waveform like a record).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScrubActionInput {
    /// Hand on the record (at `position_us`, or where the deck is).
    Start,
    /// Drag to `position_us`.
    Move,
    /// Let go (at `position_us`, or the last position dragged to).
    End,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckScrubInput {
    /// 1–4.
    pub deck: u8,
    pub action: ScrubActionInput,
    /// Microseconds from the start of the track. Required for "move".
    pub position_us: Option<i64>,
}

impl Command for DeckScrub {
    const NAME: &'static str = "deck_scrub";
    const DESCRIPTION: &'static str = "Scrubs a deck like a record moved by hand (dragging the enlarged waveform): \"start\" puts the hand on it (a playing deck slows to a stop unless dragged), \"move\" drags it to `position_us`, \"end\" lets go. The audio follows the drag smoothly at the speed it moves (backwards too) without per-move fades; on \"end\" the deck plays on from there if it was playing, otherwise it rests there paused. A \"move\" without a \"start\" starts one. A held scrub that gets no command for 1.5 s lets go by itself, so re-send \"move\" to hold the record still longer. `scrubbing` is true in the state meanwhile.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckScrubInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckScrubInput) -> Result<DeckState> {
        let action = match input.action {
            ScrubActionInput::Start => ScrubAction::Start,
            ScrubActionInput::Move => ScrubAction::Move,
            ScrubActionInput::End => ScrubAction::End,
        };
        if action == ScrubAction::Move && input.position_us.is_none() {
            return Err(Error::InvalidInput(
                "a scrub \"move\" needs position_us".into(),
            ));
        }
        on_deck(ctx, input.deck, |e, d| {
            e.scrub(d, action, input.position_us)
        })
    }
}

pub struct DeckBeatJump;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckBeatJumpInput {
    /// 1–4.
    pub deck: u8,
    /// Beats to jump; negative jumps back. rekordbox offers 4, 8, 16, 32
    /// (8 bars), 64 and 128 beats; fractions work too.
    pub beats: f64,
}

impl Command for DeckBeatJump {
    const NAME: &'static str = "deck_beat_jump";
    const DESCRIPTION: &'static str = "Jumps a deck by a number of beats on its beat grid, keeping the beat phase. During a loop, the loop moves with it.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckBeatJumpInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckBeatJumpInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.beat_jump(d, input.beats))
    }
}

pub struct DeckLoop;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckLoopInput {
    /// 1–4.
    pub deck: u8,
    /// Loop length in beats, 1/64 to 512.
    pub beats: f64,
}

impl Command for DeckLoop {
    const NAME: &'static str = "deck_loop";
    const DESCRIPTION: &'static str = "Auto beat loop: loops `beats` beats (1/64–512) from the current position, snapped to the beat with quantize. The same size again exits the loop; another size resizes the active loop from its start.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckLoopInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckLoopInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.beat_loop(d, input.beats))
    }
}

deck_command!(
    DeckLoopIn,
    "deck_loop_in",
    "Manual loop IN: marks loop-in at the playhead (snapped to the beat with quantize) and makes it the cue point. deck_loop_out then closes the loop.",
    loop_in
);

deck_command!(
    DeckLoopOut,
    "deck_loop_out",
    "Manual loop OUT: loops from loop-in to the playhead (snapped with quantize) and starts looping. With a loop already playing, moves its end to the playhead.",
    loop_out
);

deck_command!(
    DeckReloop,
    "deck_reloop",
    "RELOOP: jumps back to the start of the last loop (`last_loop`) and loops it again.",
    reloop
);

deck_command!(
    DeckLoopExit,
    "deck_loop_exit",
    "Ends a deck's active loop; playback runs on past loop-out. deck_reloop brings it back.",
    loop_exit
);

pub struct DeckLoopResize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoopFactor {
    Double,
    Half,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckLoopResizeInput {
    /// 1–4.
    pub deck: u8,
    pub factor: LoopFactor,
}

impl Command for DeckLoopResize {
    const NAME: &'static str = "deck_loop_resize";
    const DESCRIPTION: &'static str =
        "Doubles or halves the active loop, keeping its start, within 1/64–512 beats.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckLoopResizeInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckLoopResizeInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| {
            e.loop_resize(d, input.factor == LoopFactor::Double)
        })
    }
}

pub struct DeckSetTempo;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSetTempoInput {
    /// 1–4.
    pub deck: u8,
    /// Tempo change in percent, clamped to the deck's tempo range and to
    /// 40–499 BPM.
    pub percent: f64,
}

impl Command for DeckSetTempo {
    const NAME: &'static str = "deck_set_tempo";
    const DESCRIPTION: &'static str = "Sets a deck's tempo in percent (pitch follows tempo), clamped to its range (slider steps: 0.02 % at ±6, 0.04 % at ±10/±16, 0.5 % at WIDE; rekordbox's −/+ buttons step 0.02 %, 0.1 % when held) and to 40–499 BPM. Refused on a deck that's synced to another deck: only the master's tempo can change.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSetTempoInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSetTempoInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_tempo(d, input.percent))
    }
}

pub struct DeckSetBpm;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSetBpmInput {
    /// 1–4.
    pub deck: u8,
    /// The tempo to play at, 40–499 BPM.
    pub bpm: f64,
}

impl Command for DeckSetBpm {
    const NAME: &'static str = "deck_set_bpm";
    const DESCRIPTION: &'static str = "Sets a deck's tempo by BPM, like typing it into rekordbox's BPM field. It must be 40–499 BPM and reachable within the deck's tempo range. Refused on a deck synced to another deck.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSetBpmInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSetBpmInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_bpm(d, input.bpm))
    }
}

deck_command!(
    DeckTempoReset,
    "deck_tempo_reset",
    "Returns a deck to its track's own tempo (0 %). Refused on a deck synced to another deck.",
    tempo_reset
);

pub struct DeckSetTempoRange;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSetTempoRangeInput {
    /// 1–4.
    pub deck: u8,
    /// ±6, ±10, ±16 or ±100 (WIDE) percent.
    pub range: f64,
}

impl Command for DeckSetTempoRange {
    const NAME: &'static str = "deck_set_tempo_range";
    const DESCRIPTION: &'static str = "Sets a deck's tempo fader range: 6, 10, 16 or 100 (WIDE) percent. The tempo is clamped to the new range.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSetTempoRangeInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSetTempoRangeInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_tempo_range(d, input.range))
    }
}

pub struct DeckPitchBend;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckPitchBendInput {
    /// 1–4.
    pub deck: u8,
    pub direction: BendDirection,
    pub action: ButtonAction,
}

impl Command for DeckPitchBend {
    const NAME: &'static str = "deck_pitch_bend";
    const DESCRIPTION: &'static str = "Pitch bend: while pressed, a playing deck runs 4 % slower (\"back\") or faster (\"forward\") to nudge it into phase; release ends it. Bending a beat-synced deck drops it to BPM-only sync (sync_mode \"bpm\") until sync is turned off and on again.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckPitchBendInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckPitchBendInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| {
            e.pitch_bend(d, input.direction, input.action.pressed())
        })
    }
}

pub struct DeckSync;

/// How sync follows the master when turned on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncType {
    /// Tempo and beat phase (rekordbox's default).
    Beat,
    /// Tempo only.
    Bpm,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSyncInput {
    /// 1–4.
    pub deck: u8,
    pub on: bool,
    /// When turning sync on: "beat" (default) or "bpm".
    pub mode: Option<SyncType>,
}

impl Command for DeckSync {
    const NAME: &'static str = "deck_sync";
    const DESCRIPTION: &'static str = "Turns sync on or off for a deck. A synced deck matches the master deck's BPM (or half/double time) and, in beat mode, its beat phase; its own tempo controls are locked until sync is turned off, which keeps the synced tempo. With no master yet, the other deck becomes master if it's playing, otherwise this one.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSyncInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSyncInput) -> Result<DeckState> {
        let mode = match (input.on, input.mode) {
            (false, _) => SyncMode::Off,
            (true, Some(SyncType::Bpm)) => SyncMode::Bpm,
            (true, _) => SyncMode::Beat,
        };
        on_deck(ctx, input.deck, |e, d| e.sync(d, mode))
    }
}

deck_command!(
    DeckSetMaster,
    "deck_set_master",
    "Makes a deck the sync master that synced decks follow. Otherwise the first deck to start playing becomes master, and master passes to the other deck when the master's track is replaced.",
    set_master
);

pub struct DeckSetQuantize;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSetQuantizeInput {
    /// 1–4.
    pub deck: u8,
    pub on: bool,
}

impl Command for DeckSetQuantize {
    const NAME: &'static str = "deck_set_quantize";
    const DESCRIPTION: &'static str = "Turns quantize on or off for one deck (on by default). With quantize, setting the cue, loop in/out, storing hot cues and auto loop starts snap to the nearest beat, and hot cue jumps while playing keep the beat phase.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSetQuantizeInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSetQuantizeInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_quantize(d, input.on))
    }
}

pub struct DeckSetMasterTempo;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSetMasterTempoInput {
    /// 1–4.
    pub deck: u8,
    pub on: bool,
}

impl Command for DeckSetMasterTempo {
    const NAME: &'static str = "deck_set_master_tempo";
    const DESCRIPTION: &'static str = "Turns master tempo (key lock) on or off for one deck (off by default). With it on, tempo changes, sync and pitch bend keep the track's pitch (time-stretched); off, the pitch follows the tempo like vinyl.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSetMasterTempoInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSetMasterTempoInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_master_tempo(d, input.on))
    }
}

pub struct PlayerSetHotCueGate;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerSetHotCueGateInput {
    pub on: bool,
}

impl Command for PlayerSetHotCueGate {
    const NAME: &'static str = "player_set_hot_cue_gate";
    const DESCRIPTION: &'static str = "rekordbox's \"Gate playback during Pause\" preference, for all decks (off by default). On: a hot cue pressed while paused plays only while held, then returns and pauses (hot loops still latch). Off: it jumps and plays.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PlayerSetHotCueGateInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, input: PlayerSetHotCueGateInput) -> Result<PlayerStatus> {
        Ok(ctx.engine()?.set_hot_cue_gate(input.on)?)
    }
}

pub struct PlayerSetSmartCue;

impl Command for PlayerSetSmartCue {
    const NAME: &'static str = "player_set_smart_cue";
    const DESCRIPTION: &'static str = "rekordbox's Smart Cue preference, for all decks (off by default). On: pressing a stored hot cue also moves the deck's cue point there, and the deck reports which pad it came from (cue_hot_cue) so the cue marker and CUE button take its colour.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PlayerSetHotCueGateInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, input: PlayerSetHotCueGateInput) -> Result<PlayerStatus> {
        Ok(ctx.engine()?.set_smart_cue(input.on)?)
    }
}

pub struct PlayerSetAutoCue;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerSetAutoCueInput {
    /// "off" (park at 0:00, the default), "first_beat", "memory_cue" (the first memory cue, else the first beat), or "first_sound" (the first sound above `level_db`).
    pub mode: tuneox_audio::AutoCue,
    /// "first_sound"'s threshold in dBFS, −78…0; the players offer −36 to −78 in 6 dB steps. Default −60.
    #[serde(default)]
    pub level_db: Option<f64>,
}

impl Command for PlayerSetAutoCue {
    const NAME: &'static str = "player_set_auto_cue";
    const DESCRIPTION: &'static str = "rekordbox's Auto Cue, for both decks, from the next load: where a deck parks and sets its cue point when a track loads. \"off\": 0:00 (default); \"first_beat\": the beat grid's first beat; \"memory_cue\": the first memory cue (a memory loop is armed), else the first beat; \"first_sound\": the first sound louder than level_db (rekordbox's and the players' Auto Cue level), else 0:00.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PlayerSetAutoCueInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, input: PlayerSetAutoCueInput) -> Result<PlayerStatus> {
        let level_db = input.level_db.unwrap_or(tuneox_audio::AUTO_CUE_LEVEL_DB);
        Ok(ctx.engine()?.set_auto_cue(input.mode, level_db)?)
    }
}

pub struct PlayerSetHotCueAutoLoad;

impl Command for PlayerSetHotCueAutoLoad {
    const NAME: &'static str = "player_set_hot_cue_auto_load";
    const DESCRIPTION: &'static str = "Hot cue auto load, for both decks, from the next load (on by default): loading a track fills the pads with its saved hot cues. Off: the pads start empty and pressing one recalls the saved hot cue for that pad (as a player's CALL); a pad with nothing saved stores the position as usual.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PlayerSetHotCueGateInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, input: PlayerSetHotCueGateInput) -> Result<PlayerStatus> {
        Ok(ctx.engine()?.set_hot_cue_auto_load(input.on)?)
    }
}

pub struct PlayerSetQuantizeValue;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerSetQuantizeValueInput {
    /// 0.125, 0.25, 0.5 or 1 (beats).
    pub beats: f64,
}

impl Command for PlayerSetQuantizeValue {
    const NAME: &'static str = "player_set_quantize_value";
    const DESCRIPTION: &'static str = "rekordbox's \"Quantize Beat Value\" preference, for all decks: 1/8, 1/4, 1/2 or 1 beat (`beats`: 0.125, 0.25, 0.5 or 1; default 1). On a deck with quantize on, setting the cue, loop in/out, storing a hot cue and auto loop starts snap to that resolution, and hot cue jumps while playing keep the phase at it. Beat jump sizes don't change.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PlayerSetQuantizeValueInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, input: PlayerSetQuantizeValueInput) -> Result<PlayerStatus> {
        Ok(ctx.engine()?.set_quantize_beats(input.beats)?)
    }
}

pub struct PlayerSetSyncPhase;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerSetSyncPhaseInput {
    pub unit: SyncPhase,
}

impl Command for PlayerSetSyncPhase {
    const NAME: &'static str = "player_set_sync_phase";
    const DESCRIPTION: &'static str = "What beat sync aligns, for all decks: \"beat\" (default; rekordbox's BEAT SYNC aligns the beat phase only) or \"bar\" (a TuneOx extra: the synced deck's place in the bar matches the master's, downbeat to downbeat, by the beat grid's bar positions, moving it at most half a bar). BPM-only sync and half/double-time sync are unaffected (they keep beat alignment).";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PlayerSetSyncPhaseInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, input: PlayerSetSyncPhaseInput) -> Result<PlayerStatus> {
        Ok(ctx.engine()?.set_sync_phase(input.unit)?)
    }
}

pub struct MixerSet;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MixerSetInput {
    /// The channel (1–4) that the channel settings below apply to.
    pub deck: Option<u8>,
    /// Channel fader, 0–1.
    pub volume: Option<f32>,
    /// Low EQ in dB, −80 (kill) to +6.
    pub eq_low: Option<f32>,
    /// Mid EQ in dB, −80 (kill) to +6.
    pub eq_mid: Option<f32>,
    /// High EQ in dB, −80 (kill) to +6.
    pub eq_high: Option<f32>,
    /// Low band kill (rekordbox DUAL PLAYER's LOW button).
    pub kill_low: Option<bool>,
    /// Mid band kill.
    pub kill_mid: Option<bool>,
    /// High band kill.
    pub kill_high: Option<bool>,
    /// Auto gain in dB (rekordbox's A-GAIN), −24 to +24.
    pub auto_gain_db: Option<f32>,
    /// Sound Colour FX (filter, space, dub_echo, noise, crush), as fx_set_color.
    #[serde(default)]
    pub color_fx: Option<tuneox_audio::ColorFx>,
    /// Colour knob, −1…1 (0 = off), as fx_set_color.
    #[serde(default)]
    pub color: Option<f32>,
    /// −1 = deck 1 only, 0 = both, 1 = deck 2 only.
    pub crossfader: Option<f32>,
    /// 0–1.
    pub master_volume: Option<f32>,
    /// The channel's headphone CUE, as mixer_set_cue.
    #[serde(default)]
    pub cue: Option<bool>,
    /// Headphones' cue/master mix: 0 = cue only, 1 = master only.
    #[serde(default)]
    pub cue_mix: Option<f32>,
    /// Headphone and booth levels, 0–1.
    #[serde(default)]
    pub phones_level: Option<f32>,
    #[serde(default)]
    pub booth_level: Option<f32>,
}

impl Command for MixerSet {
    const NAME: &'static str = "mixer_set";
    const DESCRIPTION: &'static str = "Changes any of: a channel's (`deck` 1–4) low/mid/high kills (`kill_low`/`kill_mid`/`kill_high`, independent of the EQ), auto gain (`auto_gain_db`), fader (`volume`, 0–1) and 3-band EQ (`eq_low`/`eq_mid`/`eq_high` in dB, −80 kills, up to +6); the crossfader (−1 = the A side, decks 1 and 3 … 1 = the B side, decks 2 and 4); the master volume (0–1); a channel's headphone `cue`, the headphones' `cue_mix` (0 = cue … 1 = master) and `phones_level`, and the `booth_level` (0–1). Settings left out don't change; values are clamped to their ranges. Like rekordbox, an `auto_gain_db` change is saved as the loaded track's auto gain in the library, so the track loads with it next time. rekordbox's DUAL PLAYER has only the kills, auto gain and crossfader.";
    // An auto gain change on a loaded deck saves the trim to the library.
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = MixerSetInput;
    type Output = MixerState;

    fn run(ctx: &mut Context, input: MixerSetInput) -> Result<MixerState> {
        let deck = input.deck.map(check_deck).transpose()?;
        let update = MixerSettingsUpdate {
            deck,
            volume: input.volume,
            eq_low: input.eq_low,
            eq_mid: input.eq_mid,
            eq_high: input.eq_high,
            kill_low: input.kill_low,
            kill_mid: input.kill_mid,
            kill_high: input.kill_high,
            auto_gain_db: input.auto_gain_db,
            color_fx: input.color_fx,
            color: input.color,
            crossfader: input.crossfader,
            master_volume: input.master_volume,
            cue: input.cue,
            cue_mix: input.cue_mix,
            phones_level: input.phones_level,
            booth_level: input.booth_level,
            beat_fx: Default::default(),
            deck_fx: Default::default(),
        };
        let engine = ctx.engine()?.clone();
        let mixer = engine.set_mixer(update)?;
        // rekordbox saves a manual A-GAIN adjustment with the track.
        if let (Some(deck), Some(_)) = (deck, input.auto_gain_db)
            && let Some(track) = engine.deck(deck)?.track_id
        {
            let db = mixer.channels[deck as usize - 1].auto_gain_db as f64;
            ctx.save(Save::SetGain {
                track,
                db: Some((db * 100.0).round() / 100.0),
            })?;
        }
        Ok(mixer)
    }
}

pub struct FxSetColor;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FxSetColorInput {
    /// The channel, 1 or 2.
    pub deck: u8,
    /// filter, space, dub_echo, noise or crush.
    #[serde(default)]
    pub fx: Option<tuneox_audio::ColorFx>,
    /// The colour knob, −1…1: 0 is off; filter is a low-pass to the left and a
    /// high-pass to the right; the others go darker left and brighter right.
    #[serde(default)]
    pub knob: Option<f32>,
}

impl Command for FxSetColor {
    const NAME: &'static str = "fx_set_color";
    const DESCRIPTION: &'static str = "Sets a channel's Sound Colour FX (filter, space, dub_echo, noise, crush) and/or its knob (−1…1, 0 = off), as a DJM mixer's COLOR knob. The dub echo follows the deck's tempo (¾ beat). Left out, a setting doesn't change.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = FxSetColorInput;
    type Output = MixerState;

    fn run(ctx: &mut Context, input: FxSetColorInput) -> Result<MixerState> {
        let deck = check_deck(input.deck)?;
        Ok(ctx.engine()?.set_mixer(MixerSettingsUpdate {
            deck: Some(deck),
            color_fx: input.fx,
            color: input.knob,
            ..Default::default()
        })?)
    }
}

pub struct DeckFxSet;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckFxSetInput {
    /// 1–4.
    pub deck: u8,
    /// delay, echo, reverb, flanger, phaser, filter, roll or trans.
    #[serde(default)]
    pub fx: Option<tuneox_audio::BeatFx>,
    /// Effect time in beats of the deck's tempo, 1/16 to 16.
    #[serde(default)]
    pub beats: Option<f32>,
    /// Level/depth, 0–1.
    #[serde(default)]
    pub level: Option<f32>,
    #[serde(default)]
    pub on: Option<bool>,
}

impl Command for DeckFxSet {
    const NAME: &'static str = "deck_fx_set";
    const DESCRIPTION: &'static str = "Sets a deck's own Beat FX, separate from the global one (fx_set): effect (delay, echo, reverb, flanger, phaser, filter, roll, trans), time in beats (1/16–16, of the deck's tempo), level/depth 0–1 and on/off. It plays after the channel's Colour FX and before its Release FX. Left out, a setting doesn't change.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckFxSetInput;
    type Output = MixerState;

    fn run(ctx: &mut Context, input: DeckFxSetInput) -> Result<MixerState> {
        Ok(ctx.engine()?.set_mixer(MixerSettingsUpdate {
            deck: Some(input.deck),
            deck_fx: tuneox_audio::BeatFxUpdate {
                fx: input.fx,
                beats: input.beats,
                level: input.level,
                on: input.on,
                channel: None,
            },
            ..Default::default()
        })?)
    }
}

pub struct FxSet;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FxSetInput {
    /// delay, echo, reverb, flanger, phaser, filter, roll or trans.
    #[serde(default)]
    pub fx: Option<tuneox_audio::BeatFx>,
    /// Effect time in beats of the channel's tempo, 1/16 to 16 (e.g. 0.25, 0.5, 0.75, 1, 2, 4).
    #[serde(default)]
    pub beats: Option<f32>,
    /// Level/depth, 0–1.
    #[serde(default)]
    pub level: Option<f32>,
    /// "1", "2" or "master".
    #[serde(default)]
    pub channel: Option<tuneox_audio::FxChannel>,
}

impl Command for FxSet {
    const NAME: &'static str = "fx_set";
    const DESCRIPTION: &'static str = "Sets the Beat FX: effect (delay, echo, reverb, flanger, phaser, filter, roll, trans), time in beats (1/16–16, of the assigned deck's tempo, or the sync master's on master), level/depth 0–1 and channel (\"1\", \"2\" or \"master\"). Left out, a setting doesn't change. fx_enable turns it on and off.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = FxSetInput;
    type Output = MixerState;

    fn run(ctx: &mut Context, input: FxSetInput) -> Result<MixerState> {
        Ok(ctx.engine()?.set_mixer(MixerSettingsUpdate {
            beat_fx: tuneox_audio::BeatFxUpdate {
                fx: input.fx,
                beats: input.beats,
                level: input.level,
                channel: input.channel,
                on: None,
            },
            ..Default::default()
        })?)
    }
}

pub struct FxEnable;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FxEnableInput {
    pub on: bool,
}

impl Command for FxEnable {
    const NAME: &'static str = "fx_enable";
    const DESCRIPTION: &'static str = "Turns the Beat FX on or off (its effect, beats, level and channel are set with fx_set). Roll captures from the moment it's turned on.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = FxEnableInput;
    type Output = MixerState;

    fn run(ctx: &mut Context, input: FxEnableInput) -> Result<MixerState> {
        Ok(ctx.engine()?.set_mixer(MixerSettingsUpdate {
            beat_fx: tuneox_audio::BeatFxUpdate {
                on: Some(input.on),
                ..Default::default()
            },
            ..Default::default()
        })?)
    }
}

pub struct FxRelease;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FxReleaseInput {
    /// 1 or 2.
    pub deck: u8,
    /// vinyl_brake, backspin or echo_out.
    pub fx: tuneox_audio::ReleaseFx,
    /// How long it takes to stop, in beats (¼–16); default 1.
    #[serde(default)]
    pub beats: Option<f64>,
}

impl Command for FxRelease {
    const NAME: &'static str = "fx_release";
    const DESCRIPTION: &'static str = "Release FX on a playing deck, ending with it paused: vinyl_brake (slows to a stop), backspin (spins back, slowing to a stop) or echo_out (echoes on, the deck stops after `beats`, the echoes ring on for 8 beats). `beats` (default 1) is the time to stop at the deck's tempo.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = FxReleaseInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: FxReleaseInput) -> Result<DeckState> {
        Ok(ctx
            .engine()?
            .release(input.deck, input.fx, input.beats.unwrap_or(1.0))?)
    }
}

pub struct MixerSetCue;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MixerSetCueInput {
    /// 1 or 2.
    pub deck: u8,
    pub on: bool,
}

impl Command for MixerSetCue {
    const NAME: &'static str = "mixer_set_cue";
    const DESCRIPTION: &'static str = "A channel's headphone CUE button: a cued channel is heard in the headphones before its fader, mixed with the master by mixer_set's cue_mix. Headphones need their own output or split mode (set_output_routing).";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = MixerSetCueInput;
    type Output = MixerState;

    fn run(ctx: &mut Context, input: MixerSetCueInput) -> Result<MixerState> {
        Ok(ctx.engine()?.set_mixer(MixerSettingsUpdate {
            deck: Some(input.deck),
            cue: Some(input.on),
            ..Default::default()
        })?)
    }
}

pub struct PreviewPlay;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewPlayInput {
    pub track_id: TrackId,
    /// Where to start, in microseconds from the start of the track
    /// (default 0).
    pub position_us: Option<i64>,
}

impl Command for PreviewPlay {
    const NAME: &'static str = "preview_play";
    const DESCRIPTION: &'static str = "The browser's preview player (rekordbox's Preview column): plays a library track from `position_us` at its own auto gain through the master output, and pauses any deck that's playing. No tempo, sync, cues or loops. Previewing the track that's already in the player only moves its playhead. A deck starting to play stops the preview. Returns the preview's state (a clock like a deck's).";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = PreviewPlayInput;
    type Output = PreviewState;

    fn run(ctx: &mut Context, input: PreviewPlayInput) -> Result<PreviewState> {
        let id = input.track_id;
        let (info, path) = track_file(ctx, id)?;
        let request = PreviewRequest {
            track_id: Some(id),
            source: Source::File(path),
            position_us: input.position_us.unwrap_or(0).max(0),
            duration_secs: info.duration_secs,
            auto_gain_db: track_gain_db(&ctx.library, id, &info)?,
        };
        Ok(ctx.engine()?.preview_play(request)?)
    }
}

pub struct PreviewStop;

impl Command for PreviewStop {
    const NAME: &'static str = "preview_stop";
    const DESCRIPTION: &'static str =
        "Stops the browser's preview player (with a short fade). Decks it paused stay paused.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = PreviewState;

    fn run(ctx: &mut Context, _: NoInput) -> Result<PreviewState> {
        Ok(match ctx.running_engine() {
            Some(engine) => engine.preview_stop()?,
            None => PreviewState::idle(),
        })
    }
}

pub struct GetPlayerStatus;

impl Command for GetPlayerStatus {
    const NAME: &'static str = "player_status";
    const DESCRIPTION: &'static str = "Both decks, the mixer, the hot cue gate setting, the browser's preview player and the audio output. Doesn't start the audio engine: before any deck command, it reports `running: false` and empty decks.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = PlayerStatus;

    fn run(ctx: &mut Context, _: NoInput) -> Result<PlayerStatus> {
        Ok(match ctx.running_engine() {
            Some(engine) => engine.status(),
            None => PlayerStatus::idle(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use serde_json::{Value, json};
    use tuneox_audio::Engine;
    use tuneox_core::{Beat, BeatGrid, Cue, TrackInfo};
    use tuneox_library::Library;

    use std::sync::{Arc, Mutex};

    use crate::{Context, Effect, Error, SaveFailure, Saver, catalog, run_json};

    const RATE: u32 = 48_000;

    /// A 16-bit stereo WAV of a click on every beat at 120 BPM.
    fn write_click_wav(path: &Path, seconds: usize) {
        let frames = seconds * RATE as usize;
        let mut data = Vec::with_capacity(frames * 4);
        for i in 0..frames {
            let since_beat = i % (RATE as usize / 2);
            let v: i16 = if since_beat < 32 { 20_000 } else { 0 };
            data.extend_from_slice(&v.to_le_bytes());
            data.extend_from_slice(&v.to_le_bytes());
        }
        let mut file = Vec::new();
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16u32.to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&2u16.to_le_bytes());
        file.extend_from_slice(&RATE.to_le_bytes());
        file.extend_from_slice(&(RATE * 4).to_le_bytes());
        file.extend_from_slice(&4u16.to_le_bytes());
        file.extend_from_slice(&16u16.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend_from_slice(&data);
        std::fs::write(path, file).unwrap();
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        ctx: Context,
        engine: Engine,
        /// 20 s at 120 BPM with a grid, memory cues at 1 s and 6 s and hot
        /// cue A at 4 s.
        track: i64,
        /// The same audio without a beat grid or BPM.
        no_grid: i64,
        /// A track whose file is gone.
        missing: i64,
        library_path: std::path::PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("clicks.wav");
        write_click_wav(&wav, 20);
        let copy = dir.path().join("clicks copy.wav");
        std::fs::copy(&wav, &copy).unwrap();

        let library_path = dir.path().join("library.db");
        let mut library = Library::open(&library_path).unwrap();
        let import = library.import("test", "lib").unwrap();
        let info = |path: &Path, bpm: Option<f64>| TrackInfo {
            path: path.display().to_string(),
            title: "Clicks".into(),
            bpm,
            duration_secs: Some(20.0),
            ..Default::default()
        };
        let track = import
            .upsert_track("1", &info(&wav, Some(120.0)), None)
            .unwrap()
            .id;
        let no_grid = import
            .upsert_track("2", &info(&copy, None), None)
            .unwrap()
            .id;
        let missing = import
            .upsert_track("3", &info(&dir.path().join("gone.wav"), Some(120.0)), None)
            .unwrap()
            .id;
        let beats = (0..40)
            .map(|i| Beat {
                time_us: i * 500_000,
                bar_position: (i % 4) as u8 + 1,
                bpm_centi: 12_000,
            })
            .collect();
        import.set_beat_grid(track, &BeatGrid { beats }).unwrap();
        let cue = |hot_cue: Option<u8>, start_us: i64| Cue {
            hot_cue,
            start_us,
            end_us: None,
            color: None,
            comment: None,
            active_loop: false,
        };
        import
            .replace_cues(
                track,
                &[
                    (cue(None, 6_000_000), None),
                    (cue(None, 1_000_000), None),
                    (cue(Some(0), 4_000_000), None),
                ],
            )
            .unwrap();
        import.commit().unwrap();

        let engine = Engine::offline(RATE);
        let ctx = Context::new(library, Some(library_path.clone())).with_engine(engine.clone());
        Fixture {
            _dir: dir,
            ctx,
            engine,
            track,
            no_grid,
            missing,
            library_path,
        }
    }

    /// Gives the fixture's context a background saver, as the desktop has.
    /// Returns the failures it reports.
    fn with_saver(f: &mut Fixture) -> Arc<Mutex<Vec<SaveFailure>>> {
        let failures = Arc::new(Mutex::new(Vec::new()));
        let report = failures.clone();
        let saver = Saver::start(&f.library_path, Some(f.engine.clone()), move |failure| {
            report.lock().unwrap().push(failure)
        })
        .unwrap();
        let placeholder = Context::new(Library::open_in_memory().unwrap(), None);
        f.ctx = std::mem::replace(&mut f.ctx, placeholder).with_saver(saver);
        failures
    }

    fn hot_cue_slots(state: &Value) -> Vec<u64> {
        state["hot_cues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["slot"].as_u64().unwrap())
            .collect()
    }

    #[test]
    fn active_loops_are_flagged_on_decks_and_undo() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        let memory_loop = Cue {
            hot_cue: None,
            start_us: 4_000_000,
            end_us: Some(5_000_000),
            color: None,
            comment: None,
            active_loop: false,
        };
        ctx.library.add_cue(track, &memory_loop).unwrap();
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        let flag = json!({ "track_id": track, "start_us": 4_000_000, "active": true });
        let out = run(ctx, "set_active_loop", flag);
        assert_eq!(out["decks"], json!([1]));
        let on_deck = |engine: &Engine| {
            let state = engine.deck(1).unwrap();
            state
                .memory_cues
                .iter()
                .find(|c| c.start_us == 4_000_000)
                .unwrap()
                .active_loop
        };
        assert!(on_deck(&engine));
        assert!(
            ctx.library
                .cues(track)
                .unwrap()
                .iter()
                .any(|c| c.active_loop)
        );

        // A memory cue point can't be an active loop.
        let point = json!({ "track_id": track, "start_us": 1_000_000, "active": true });
        assert!(run_json(ctx, "set_active_loop", point).is_err());

        run(ctx, "undo", json!({}));
        assert!(
            !ctx.library
                .cues(track)
                .unwrap()
                .iter()
                .any(|c| c.active_loop)
        );
    }

    #[test]
    fn cue_colours_and_names_reach_decks_and_undo() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        for deck in [1, 2] {
            run(ctx, "deck_load", json!({ "deck": deck, "track_id": track }));
            engine
                .wait_until_loaded(deck, Duration::from_secs(10))
                .unwrap();
        }
        let out = run(
            ctx,
            "set_cue_color",
            json!({ "track_id": track, "hot_cue": 0, "color": 5 }),
        );
        assert_eq!(out["previous"][0]["color"], Value::Null);
        assert_eq!(out["decks"], json!([1, 2]));
        run(
            ctx,
            "set_cue_comment",
            json!({ "track_id": track, "start_us": 1_000_000, "comment": " Intro " }),
        );
        for deck in [1, 2] {
            let state = engine.deck(deck).unwrap();
            assert_eq!(state.hot_cues[0].color, Some(5), "deck {deck}");
            let intro = state
                .memory_cues
                .iter()
                .find(|c| c.start_us == 1_000_000)
                .unwrap();
            assert_eq!(intro.comment.as_deref(), Some("Intro"));
        }
        let cues = ctx.library.cues(track).unwrap();
        let a = cues.iter().find(|c| c.hot_cue == Some(0)).unwrap();
        assert_eq!(a.color, Some(5));

        // Library undo, newest first: Intro, then the colour.
        for _ in 0..2 {
            assert!(run(ctx, "undo", json!({}))["edit"].is_object());
        }
        let cues = ctx.library.cues(track).unwrap();
        assert_eq!(
            cues.iter().find(|c| c.hot_cue == Some(0)).unwrap().color,
            None
        );

        // A hot cue just stored on a deck can be named at once.
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 8_000_000 }),
        );
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 15, "action": "press" }),
        );
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 15, "action": "release" }),
        );
        run(
            ctx,
            "set_cue_comment",
            json!({ "track_id": track, "hot_cue": 15, "comment": "Out" }),
        );
        let p = engine
            .deck(2)
            .unwrap()
            .hot_cues
            .into_iter()
            .find(|c| c.slot == 15)
            .unwrap();
        assert_eq!(p.comment.as_deref(), Some("Out"));

        assert!(
            run_json(
                ctx,
                "set_cue_color",
                json!({ "track_id": track, "hot_cue": 3, "color": 5 })
            )
            .is_err()
        );
        assert!(
            run_json(
                ctx,
                "set_cue_color",
                json!({ "track_id": track, "hot_cue": 0, "color": 63 })
            )
            .is_err()
        );
        assert!(
            run_json(
                ctx,
                "set_cue_comment",
                json!({ "track_id": track, "comment": "x" })
            )
            .is_err()
        );
    }

    #[test]
    fn hot_cue_bank_pads_load_their_track_at_the_cue() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        let list = run(ctx, "create_hot_cue_bank_list", json!({ "name": "Drops" }));
        let id = list["id"].clone();
        let with_mem = run(
            ctx,
            "add_to_hot_cue_bank_list",
            json!({ "list_id": id, "track_id": track, "start_us": 6_000_000 }),
        );
        assert_eq!(with_mem["pads"][0]["slot"], 0);
        let on_c = run(
            ctx,
            "add_to_hot_cue_bank_list",
            json!({ "list_id": id, "track_id": track, "start_us": 1_000_000, "slot": 2 }),
        );
        assert_eq!(
            on_c["pads"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["slot"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [0, 2]
        );
        assert!(
            run_json(
                ctx,
                "add_to_hot_cue_bank_list",
                json!({ "list_id": id, "track_id": track, "start_us": 5 })
            )
            .is_err()
        );

        let state = run(
            ctx,
            "deck_load_hot_cue_bank",
            json!({ "deck": 2, "list_id": id, "slot": 0 }),
        );
        assert_eq!(
            (state["track_id"].as_i64(), state["position_us"].as_i64()),
            (Some(track), Some(6_000_000))
        );
        assert!(!engine.deck(2).unwrap().playing);
        assert!(
            run_json(
                ctx,
                "deck_load_hot_cue_bank",
                json!({ "deck": 2, "list_id": id, "slot": 1 })
            )
            .is_err()
        );

        let left = run(
            ctx,
            "remove_from_hot_cue_bank_list",
            json!({ "list_id": id, "slot": 0 }),
        );
        assert_eq!(left["lists"][0]["pads"].as_array().unwrap().len(), 1);
        let none = run(
            ctx,
            "remove_from_hot_cue_bank_list",
            json!({ "list_id": id }),
        );
        assert_eq!(none["lists"], json!([]));
    }

    #[test]
    fn grid_edits_reach_loaded_decks() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            no_grid,
            ..
        } = fixture();
        let ctx = &mut ctx;
        for deck in [1, 2] {
            run(ctx, "deck_load", json!({ "deck": deck, "track_id": track }));
            engine
                .wait_until_loaded(deck, Duration::from_secs(10))
                .unwrap();
        }
        let original = engine.beat_grid(1).unwrap().unwrap();
        let bpm =
            |d: u8| serde_json::to_value(engine.deck(d).unwrap()).unwrap()["original_bpm"].as_f64();

        // The kick is 20 ms after the grid's beat at 4 s.
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 4_020_000 }),
        );
        let edit = run(ctx, "grid_set_downbeat", json!({ "deck": 1 }));
        assert_eq!(edit["previous"].as_array().unwrap().len(), 40);
        let on_b = engine.beat_grid(2).unwrap().unwrap();
        let at = on_b.beats.iter().find(|b| b.time_us == 4_020_000).unwrap();
        assert_eq!(at.bar_position, 1, "the other deck has it too");

        // 1.1 Bars: the beat at 6.02 s becomes beat 1, nothing moves.
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 6_000_000 }),
        );
        let bars = run(ctx, "grid_shift_bars", json!({ "deck": 1 }));
        let times = |v: &serde_json::Value| -> Vec<i64> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|b| b["time_us"].as_i64().unwrap())
                .collect()
        };
        assert_eq!(times(&bars["beats"]), times(&bars["previous"]));
        let at = bars["beats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["time_us"] == 6_020_000)
            .unwrap();
        assert_eq!(at["bar_position"], 1);
        // Beats 1 ms wider: slower, the beat at the playhead kept.
        let wide = run(ctx, "grid_stretch", json!({ "deck": 1, "ms": 1.0 }));
        assert!(wide["bpm"].as_f64().unwrap() < 120.0);
        assert!(times(&wide["beats"]).contains(&6_020_000));
        assert!(run_json(ctx, "grid_stretch", json!({ "deck": 1, "ms": 99.0 })).is_err());

        run(ctx, "grid_set_bpm", json!({ "deck": 1, "bpm": 128.0 }));
        assert_eq!((bpm(1), bpm(2)), (Some(128.0), Some(128.0)));
        run(ctx, "grid_shift", json!({ "deck": 2, "ms": -5.0 }));
        let saved = ctx.library.beat_grid(track).unwrap().unwrap();
        assert_eq!(Some(&saved), engine.beat_grid(1).unwrap().as_ref(), "saved");
        assert_eq!(saved.constant_bpm(), Some(128.0));
        assert_eq!(
            ctx.library.track(track).unwrap().unwrap().info.bpm,
            Some(128.0)
        );

        // Undo with the first edit's `previous`.
        let out = run(
            ctx,
            "set_beat_grid",
            json!({ "track_id": track, "beats": edit["previous"] }),
        );
        assert_eq!(out["decks"], json!([1, 2]));
        assert_eq!(engine.beat_grid(2).unwrap().unwrap(), original);
        assert_eq!(bpm(2), Some(120.0));

        // A track with no grid or BPM: only typing a BPM makes one, with a
        // downbeat at the playhead.
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": no_grid }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        assert!(run_json(ctx, "grid_shift", json!({ "deck": 1, "ms": 1.0 })).is_err());
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 250_000 }),
        );
        let made = run(ctx, "grid_set_bpm", json!({ "deck": 1, "bpm": 125.0 }));
        assert_eq!(made["previous"], json!([]));
        assert_eq!(bpm(1), Some(125.0));
        assert!(run_json(ctx, "deck_beat_jump", json!({ "deck": 1, "beats": 4 })).is_ok());
    }

    #[test]
    fn cue_edits_reach_every_deck_holding_the_track() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            no_grid,
            ..
        } = fixture();
        let ctx = &mut ctx;
        for deck in [1, 2] {
            run(ctx, "deck_load", json!({ "deck": deck, "track_id": track }));
            engine
                .wait_until_loaded(deck, Duration::from_secs(10))
                .unwrap();
        }
        let deck = |d: u8| serde_json::to_value(engine.deck(d).unwrap()).unwrap();
        let memory_starts = |state: &Value| -> Vec<i64> {
            state["memory_cues"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["start_us"].as_i64().unwrap())
                .collect()
        };

        // A hot cue stored on deck A shows on deck B.
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 2_000_000 }),
        );
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 1, "action": "press" }),
        );
        assert_eq!(hot_cue_slots(&deck(2)), [0, 1]);
        assert_eq!(deck(2)["hot_cues"][1]["start_us"], 2_000_000);
        // Deleting one on deck B clears it on deck A.
        run(ctx, "deck_hot_cue_delete", json!({ "deck": 2, "slot": 0 }));
        assert_eq!(hot_cue_slots(&deck(1)), [1]);

        // Memory cues too, both ways.
        run(ctx, "deck_pause", json!({ "deck": 2 }));
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 2, "position_us": 3_000_000 }),
        );
        run(ctx, "deck_cue", json!({ "deck": 2, "action": "press" }));
        run(ctx, "deck_cue", json!({ "deck": 2, "action": "release" }));
        run(ctx, "deck_memory_cue_set", json!({ "deck": 2 }));
        assert_eq!(memory_starts(&deck(1)), [1_000_000, 3_000_000, 6_000_000]);
        run(
            ctx,
            "deck_memory_cue_delete",
            json!({ "deck": 1, "index": 0 }),
        );
        assert_eq!(memory_starts(&deck(2)), [3_000_000, 6_000_000]);
        assert_eq!(memory_starts(&deck(1)), memory_starts(&deck(2)));

        // And the library agrees with both decks.
        assert_eq!(
            library_cues(ctx, track),
            [
                (None, 3_000_000, None),
                (None, 6_000_000, None),
                (Some(1), 2_000_000, None),
            ]
        );

        // A deck holding another track is left alone.
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": no_grid }));
        engine
            .wait_until_loaded(2, Duration::from_secs(10))
            .unwrap();
        run(ctx, "deck_hot_cue_delete", json!({ "deck": 1, "slot": 1 }));
        assert!(hot_cue_slots(&deck(2)).is_empty());
        assert!(memory_starts(&deck(2)).is_empty());
    }

    #[test]
    fn deck_commands_do_not_wait_for_a_locked_library() {
        let mut f = fixture();
        let failures = with_saver(&mut f);
        let (ctx, track) = (&mut f.ctx, f.track);
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        f.engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();

        // Another connection holds the write lock, as an import does.
        let import = rusqlite::Connection::open(&f.library_path).unwrap();
        import.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = std::time::Instant::now();
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 2_000_000 }),
        );
        let state = run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 1, "action": "press" }),
        );
        assert_eq!(hot_cue_slots(&state), [0, 1]);
        let state = run(ctx, "deck_hot_cue_delete", json!({ "deck": 1, "slot": 0 }));
        assert_eq!(hot_cue_slots(&state), [1]);
        run(ctx, "deck_play", json!({ "deck": 1 }));
        run(ctx, "deck_pause", json!({ "deck": 1 }));
        // Loading another track doesn't wait for this track's queued saves.
        run(
            ctx,
            "deck_load",
            json!({ "deck": 2, "track_id": f.no_grid }),
        );
        let took = started.elapsed();
        assert!(
            took < Duration::from_millis(500),
            "deck commands took {took:?}"
        );

        // Held long enough for the saver to try while it's locked; once
        // it's released the edits land, in order.
        std::thread::sleep(Duration::from_millis(300));
        import.execute_batch("COMMIT").unwrap();
        ctx.flush_saves();
        assert!(failures.lock().unwrap().is_empty(), "{failures:?}");
        assert_eq!(
            library_cues(ctx, track),
            [
                (None, 1_000_000, None),
                (None, 6_000_000, None),
                (Some(1), 2_000_000, None),
            ]
        );
    }

    #[test]
    fn failed_cue_save_is_reported_and_reconciled() {
        let mut f = fixture();
        let failures = with_saver(&mut f);
        let (ctx, track) = (&mut f.ctx, f.track);
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": track }));
        f.engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        f.engine
            .wait_until_loaded(2, Duration::from_secs(10))
            .unwrap();

        // The track is removed from the library behind the decks' back, so
        // saving a cue to it fails.
        rusqlite::Connection::open(&f.library_path)
            .unwrap()
            .execute("DELETE FROM track WHERE id = ?1", [track])
            .unwrap();
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 2_000_000 }),
        );
        let state = run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 1, "action": "press" }),
        );
        assert_eq!(hot_cue_slots(&state), [0, 1], "the deck shows it at once");
        ctx.flush_saves();

        let failures = failures.lock().unwrap();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].track_id, track);
        assert_eq!(failures[0].what, "hot cue B");
        assert_eq!(failures[0].reset_decks, [1, 2]);
        // Both decks show what the library has: nothing, as the track is gone.
        for deck in [1, 2] {
            assert!(f.engine.deck(deck).unwrap().hot_cues.is_empty());
        }
    }

    fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
        run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn assert_close(value: &Value, expected: f64) {
        let actual = value.as_f64().expect("a number");
        assert!((actual - expected).abs() < 1e-9, "{actual} vs {expected}");
    }

    fn render(engine: &Engine, seconds: f64) {
        let mut out = vec![0.0; (seconds * RATE as f64) as usize * 2];
        engine.render(&mut out);
    }

    #[test]
    fn deck_load_applies_the_tracks_auto_gain_capped() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            no_grid,
            ..
        } = fixture();
        let mut info = ctx.library.track(no_grid).unwrap().unwrap().info;
        info.auto_gain_db = Some(20.0);
        let import = ctx.library.import("test", "lib").unwrap();
        import.upsert_track("2", &info, None).unwrap();
        import.commit().unwrap();

        run(
            &mut ctx,
            "deck_load",
            json!({ "deck": 2, "track_id": no_grid }),
        );
        assert_eq!(engine.mixer().channels[1].auto_gain_db, 12.0);
        run(
            &mut ctx,
            "deck_load",
            json!({ "deck": 2, "track_id": no_grid, "auto_gain_db": -3 }),
        );
        assert_eq!(
            engine.mixer().channels[1].auto_gain_db,
            -3.0,
            "explicit gain wins"
        );
    }

    #[test]
    fn deck_commands_drive_the_engine() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;

        let state = run(
            ctx,
            "deck_load",
            json!({ "deck": 1, "track_id": track, "auto_gain_db": 2.5 }),
        );
        assert_eq!(state["deck"], 1);
        assert_eq!(state["track_id"], track);
        for key in [
            "loading",
            "error",
            "playing",
            "position_us",
            "at_ms",
            "rate",
            "duration_us",
            "tempo_percent",
            "tempo_range",
            "bpm",
            "original_bpm",
            "sync_mode",
            "master",
            "quantize",
            "pitch_bend",
            "cue_us",
            "loop",
            "last_loop",
            "loop_in_us",
            "hot_cues",
            "memory_cues",
        ] {
            assert!(state.get(key).is_some(), "DeckState has {key}");
        }
        let state = engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        assert!(!state.loading);
        assert_eq!(state.error, None);
        assert_eq!(state.duration_us, 20_000_000);
        assert_eq!(state.cue_us, None, "no cue after loading");
        assert_eq!(state.position_us, 0);
        assert_eq!(state.bpm, Some(120.0));
        assert_eq!(state.hot_cues[0].start_us, 4_000_000);
        assert_eq!(state.memory_cues.len(), 2);
        assert_eq!(engine.mixer().channels[0].auto_gain_db, 2.5);

        // A hot cue from pause jumps and plays.
        let state = run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 0, "action": "press" }),
        );
        assert_eq!(state["playing"], true);
        assert_eq!(state["position_us"], 4_000_000);
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 0, "action": "release" }),
        );
        render(&engine, 0.2);

        // CUE while playing with no cue set: back to the start, paused.
        let state = run(ctx, "deck_cue", json!({ "deck": 1, "action": "press" }));
        assert_eq!(state["playing"], false);
        assert_eq!(state["position_us"], 0);
        run(ctx, "deck_cue", json!({ "deck": 1, "action": "release" }));

        // Memory cues: call by index or next/prev; it pauses there.
        let state = run(
            ctx,
            "deck_memory_cue",
            json!({ "deck": 1, "action": "call", "target": 1 }),
        );
        assert_eq!(state["position_us"], 6_000_000);
        assert_eq!(state["cue_us"], 6_000_000);
        let state = run(
            ctx,
            "deck_memory_cue",
            json!({ "deck": 1, "action": "call", "target": "prev" }),
        );
        assert_eq!(state["position_us"], 1_000_000);

        let state = run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 2_000_000 }),
        );
        assert_eq!(state["position_us"], 2_000_000);
        let state = run(ctx, "deck_beat_jump", json!({ "deck": 1, "beats": 4 }));
        assert_eq!(state["position_us"], 4_000_000);
        let state = run(ctx, "deck_loop", json!({ "deck": 1, "beats": 2 }));
        assert_eq!(
            state["loop"],
            json!({ "start_us": 4_000_000, "end_us": 5_000_000, "beats": 2.0 })
        );
        let state = run(ctx, "deck_loop", json!({ "deck": 1, "beats": 2 }));
        assert_eq!(state["loop"], Value::Null, "same size exits");
        let state = run(ctx, "deck_reloop", json!({ "deck": 1 }));
        assert_eq!(state["loop"]["start_us"], 4_000_000);
        let state = run(
            ctx,
            "deck_loop_resize",
            json!({ "deck": 1, "factor": "double" }),
        );
        assert_eq!(state["loop"]["end_us"], 6_000_000);
        let state = run(ctx, "deck_loop_exit", json!({ "deck": 1 }));
        assert_eq!(state["loop"], Value::Null);
        assert_eq!(state["last_loop"]["end_us"], 6_000_000);
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 8_200_000 }),
        );
        let state = run(ctx, "deck_loop_in", json!({ "deck": 1 }));
        assert_eq!(state["loop_in_us"], 8_000_000);
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 9_000_000 }),
        );
        let state = run(ctx, "deck_loop_out", json!({ "deck": 1 }));
        assert_eq!(
            state["loop"],
            json!({ "start_us": 8_000_000, "end_us": 9_000_000, "beats": 2.0 })
        );
        run(ctx, "deck_loop_exit", json!({ "deck": 1 }));

        let state = run(
            ctx,
            "deck_set_tempo_range",
            json!({ "deck": 1, "range": 16 }),
        );
        assert_eq!(state["tempo_range"], 16.0);
        let state = run(ctx, "deck_set_tempo", json!({ "deck": 1, "percent": 25 }));
        assert_eq!(state["tempo_percent"], 16.0);
        assert_close(&state["bpm"], 139.2);
        let state = run(ctx, "deck_set_bpm", json!({ "deck": 1, "bpm": 126 }));
        assert_close(&state["bpm"], 126.0);
        let state = run(ctx, "deck_tempo_reset", json!({ "deck": 1 }));
        assert_eq!(state["tempo_percent"], 0.0);
        let state = run(ctx, "deck_set_quantize", json!({ "deck": 1, "on": false }));
        assert_eq!(state["quantize"], false);

        // Deck 2 syncs to deck 1 (master: it started playing first).
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": track }));
        engine
            .wait_until_loaded(2, Duration::from_secs(10))
            .unwrap();
        run(ctx, "deck_set_bpm", json!({ "deck": 1, "bpm": 125 }));
        run(ctx, "deck_play", json!({ "deck": 1 }));
        let state = run(ctx, "deck_sync", json!({ "deck": 2, "on": true }));
        assert_eq!(state["sync_mode"], "beat");
        assert_eq!(state["master"], false);
        assert_close(&state["bpm"], 125.0);
        let err = run_json(ctx, "deck_set_tempo", json!({ "deck": 2, "percent": 1 })).unwrap_err();
        assert!(err.to_string().contains("deck 1"), "{err}");
        let state = run(
            ctx,
            "deck_sync",
            json!({ "deck": 2, "on": true, "mode": "bpm" }),
        );
        assert_eq!(state["sync_mode"], "bpm");
        run(ctx, "deck_play", json!({ "deck": 2 }));
        let state = run(
            ctx,
            "deck_pitch_bend",
            json!({ "deck": 2, "direction": "forward", "action": "press" }),
        );
        assert_eq!(state["pitch_bend"], "forward");
        let state = run(
            ctx,
            "deck_pitch_bend",
            json!({ "deck": 2, "direction": "forward", "action": "release" }),
        );
        assert_eq!(state["pitch_bend"], Value::Null);
        let state = run(ctx, "deck_set_master", json!({ "deck": 2 }));
        assert_eq!(state["master"], true);
        run(ctx, "deck_pause", json!({ "deck": 1 }));

        let status = run(ctx, "player_set_hot_cue_gate", json!({ "on": true }));
        assert_eq!(status["hot_cue_gate"], true);
        let status = run(ctx, "player_set_smart_cue", json!({ "on": true }));
        assert_eq!(status["smart_cue"], true);
        let state = run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 0, "action": "press" }),
        );
        assert_eq!(
            state["cue_hot_cue"], 0,
            "Smart Cue: the cue point follows the pad"
        );
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 0, "action": "release" }),
        );
        run(ctx, "player_set_smart_cue", json!({ "on": false }));
        assert_eq!(status["running"], true);

        let mixer = run(
            ctx,
            "mixer_set",
            json!({ "deck": 2, "volume": 0.5, "eq_low": -80, "kill_high": true,
                    "auto_gain_db": -3, "crossfader": 1 }),
        );
        assert_eq!(mixer["channels"][1]["volume"], 0.5);
        assert_eq!(mixer["channels"][1]["eq_low"], -80.0);
        assert_eq!(mixer["channels"][1]["kill_high"], true);
        assert_eq!(mixer["channels"][1]["kill_low"], false);
        assert_eq!(mixer["channels"][1]["auto_gain_db"], -3.0);
        assert_eq!(mixer["crossfader"], 1.0);
        assert_eq!(mixer["master_volume"], 1.0);

        let status = run(ctx, "player_status", json!({}));
        assert_eq!(status["decks"][0]["deck"], 1);
        assert_eq!(status["decks"][1]["master"], true);
        assert_eq!(status["mixer"], mixer);
        assert_eq!(
            status["output"],
            Value::Null,
            "offline engines have no output"
        );
    }

    #[test]
    fn deck_commands_reject_bad_input() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            no_grid,
            missing,
            ..
        } = fixture();
        let ctx = &mut ctx;
        let err = |ctx: &mut Context, name: &str, input: Value| {
            run_json(ctx, name, input).expect_err(name)
        };
        assert!(matches!(
            err(ctx, "deck_play", json!({ "deck": 5 })),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            err(ctx, "deck_load", json!({ "deck": 1, "track_id": 999 })),
            Error::NotFound(_)
        ));
        assert!(matches!(
            err(ctx, "deck_load", json!({ "deck": 1, "track_id": missing })),
            Error::NotFound(_)
        ));
        assert!(matches!(
            err(ctx, "deck_play", json!({ "deck": 1, "speed": 2 })),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            err(ctx, "deck_cue", json!({ "deck": 1, "action": "tap" })),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            err(
                ctx,
                "deck_memory_cue",
                json!({ "deck": 1, "action": "call", "target": "sideways" })
            ),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            err(ctx, "deck_play", json!({ "deck": 1 })),
            Error::Audio(tuneox_audio::Error::NoTrack(1))
        ));
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": no_grid }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        assert!(matches!(
            err(ctx, "deck_beat_jump", json!({ "deck": 1, "beats": 4 })),
            Error::Audio(tuneox_audio::Error::NoBeatGrid(1))
        ));
        assert!(matches!(
            err(ctx, "deck_set_bpm", json!({ "deck": 1, "bpm": 120 })),
            Error::Audio(tuneox_audio::Error::NoBeatGrid(1))
        ));
        assert!(matches!(
            err(ctx, "deck_loop", json!({ "deck": 1, "beats": 0 })),
            Error::Audio(tuneox_audio::Error::InvalidInput(_))
        ));
        assert!(matches!(
            err(
                ctx,
                "deck_memory_cue",
                json!({ "deck": 1, "action": "call", "target": 0 })
            ),
            Error::Audio(tuneox_audio::Error::InvalidInput(_))
        ));
        assert!(matches!(
            err(
                ctx,
                "deck_set_tempo_range",
                json!({ "deck": 1, "range": 8 })
            ),
            Error::Audio(tuneox_audio::Error::InvalidInput(_))
        ));
        assert!(matches!(
            err(ctx, "mixer_set", json!({ "kill_low": true })),
            Error::Audio(tuneox_audio::Error::InvalidInput(_))
        ));
    }

    /// (slot, start µs, end µs) of a track's cues in the library.
    fn library_cues(ctx: &Context, track: i64) -> Vec<(Option<u8>, i64, Option<i64>)> {
        ctx.library
            .cues(track)
            .unwrap()
            .into_iter()
            .map(|c| (c.hot_cue, c.start_us, c.end_us))
            .collect()
    }

    #[test]
    fn cue_edits_on_a_deck_undo_in_order_with_library_edits() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        let before = library_cues(ctx, track);
        run(ctx, "create_playlist", json!({ "name": "Warm-up" }));
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 5, "action": "press" }),
        );
        run(
            ctx,
            "convert_cues",
            json!({ "track_id": track, "sort_hot_cues": true }),
        );
        run(ctx, "deck_hot_cue_delete", json!({ "deck": 1, "slot": 0 }));

        for expected in [
            "deck_hot_cue_delete",
            "convert_cues",
            "deck_hot_cue",
            "create_playlist",
        ] {
            let undone = run(ctx, "undo", json!({}));
            assert_eq!(undone["edit"]["command"], expected);
            // The pads follow the library at every step.
            let pads = hot_cue_slots(&run(ctx, "player_status", json!({}))["decks"][0]);
            let saved: Vec<u64> = library_cues(ctx, track)
                .iter()
                .filter_map(|c| c.0.map(u64::from))
                .collect();
            assert_eq!(pads, saved, "after undoing {expected}");
        }
        assert_eq!(library_cues(ctx, track), before);
        assert_eq!(run(ctx, "undo", json!({}))["edit"], Value::Null);
    }

    #[test]
    fn cue_edits_on_a_deck_are_saved_to_the_library() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        let state = run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 2_000_000 }),
        );
        // Colours and comments come with the cues (none in this fixture).
        assert_eq!(state["hot_cues"][0]["color"], Value::Null);
        assert!(state["hot_cues"][0].get("comment").is_some());
        assert!(state["memory_cues"][0].get("color").is_some());

        // An empty pad stores and saves.
        let state = run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 1, "action": "press" }),
        );
        assert_eq!(state["hot_cues"][1]["start_us"], 2_000_000);
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 1, "action": "release" }),
        );
        // A stored pad only plays.
        run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 0, "action": "press" }),
        );
        run(ctx, "deck_pause", json!({ "deck": 1 }));
        assert_eq!(
            library_cues(ctx, track),
            [
                (None, 1_000_000, None),
                (None, 6_000_000, None),
                (Some(0), 4_000_000, None),
                (Some(1), 2_000_000, None),
            ]
        );

        // Hot cue delete.
        let state = run(ctx, "deck_hot_cue_delete", json!({ "deck": 1, "slot": 0 }));
        assert_eq!(state["hot_cues"].as_array().unwrap().len(), 1);
        run(ctx, "deck_hot_cue_delete", json!({ "deck": 1, "slot": 5 }));

        // MEMORY saves the cue point (set by CUE while paused).
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 8_000_000 }),
        );
        run(ctx, "deck_cue", json!({ "deck": 1, "action": "press" }));
        run(ctx, "deck_cue", json!({ "deck": 1, "action": "release" }));
        let state = run(ctx, "deck_memory_cue_set", json!({ "deck": 1 }));
        assert_eq!(state["memory_cues"][2]["start_us"], 8_000_000);
        // And a loop as a memory loop.
        run(ctx, "deck_loop", json!({ "deck": 1, "beats": 4 }));
        let state = run(ctx, "deck_memory_cue_set", json!({ "deck": 1 }));
        assert_eq!(state["memory_cues"][3]["end_us"], 10_000_000);
        // Memory cue delete (the earliest).
        let state = run(
            ctx,
            "deck_memory_cue_delete",
            json!({ "deck": 1, "index": 0 }),
        );
        assert_eq!(state["memory_cues"][0]["start_us"], 6_000_000);
        assert_eq!(
            library_cues(ctx, track),
            [
                (None, 6_000_000, None),
                (None, 8_000_000, None),
                (None, 8_000_000, Some(10_000_000)),
                (Some(1), 2_000_000, None),
            ]
        );

        // Reloading brings the edits back from the library.
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": track }));
        let state = engine.deck(2).unwrap();
        assert_eq!(state.hot_cues.len(), 1);
        assert_eq!(state.hot_cues[0].slot, 1);
        let starts: Vec<_> = state
            .memory_cues
            .iter()
            .map(|c| (c.start_us, c.end_us))
            .collect();
        assert_eq!(
            starts,
            [
                (6_000_000, None),
                (8_000_000, None),
                (8_000_000, Some(10_000_000))
            ]
        );

        // Errors: no cue point or loop to save, an index that isn't there.
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        assert!(matches!(
            run_json(ctx, "deck_memory_cue_set", json!({ "deck": 1 })),
            Err(Error::Audio(tuneox_audio::Error::InvalidInput(_)))
        ));
        assert!(matches!(
            run_json(
                ctx,
                "deck_memory_cue_delete",
                json!({ "deck": 1, "index": 7 })
            ),
            Err(Error::Audio(tuneox_audio::Error::InvalidInput(_)))
        ));
    }

    #[test]
    fn a_gain_trims_are_saved_and_come_back() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        let gain = |ctx: &Context| ctx.library.track(track).unwrap().unwrap().info.auto_gain_db;
        // Nothing loaded: nothing to save.
        run(ctx, "mixer_set", json!({ "deck": 1, "auto_gain_db": 3 }));
        assert_eq!(gain(ctx), None);
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        assert_eq!(engine.mixer().channels[0].auto_gain_db, 0.0);
        run(ctx, "mixer_set", json!({ "deck": 1, "auto_gain_db": -4.3 }));
        assert_eq!(gain(ctx), Some(-4.3));
        // Other mixer changes don't touch it.
        run(
            ctx,
            "mixer_set",
            json!({ "deck": 1, "kill_low": true, "crossfader": 0.5 }),
        );
        assert_eq!(gain(ctx), Some(-4.3));
        // Reloading the track brings the trim back.
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": track }));
        assert!((engine.mixer().channels[1].auto_gain_db + 4.3).abs() < 1e-6);
        // So does previewing it.
        let preview = run(ctx, "preview_play", json!({ "track_id": track }));
        assert!((preview["auto_gain_db"].as_f64().unwrap() + 4.3).abs() < 1e-6);
    }

    #[test]
    fn gain_outside_twelve_db_survives_reload() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        run(ctx, "mixer_set", json!({ "deck": 1, "auto_gain_db": 18 }));
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": track }));
        assert_eq!(engine.mixer().channels[1].auto_gain_db, 18.0);
        let preview = run(ctx, "preview_play", json!({ "track_id": track }));
        assert_eq!(preview["auto_gain_db"], 18.0);

        run(ctx, "mixer_set", json!({ "deck": 1, "auto_gain_db": -20 }));
        run(ctx, "deck_load", json!({ "deck": 2, "track_id": track }));
        assert_eq!(engine.mixer().channels[1].auto_gain_db, -20.0);
    }

    #[test]
    fn deck_scrub_drags_and_lets_go() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        let state = run(
            ctx,
            "deck_scrub",
            json!({ "deck": 1, "action": "start", "position_us": 0 }),
        );
        assert_eq!(state["scrubbing"], true);
        assert_eq!(state["playing"], false);
        for step in 1..=50 {
            run(
                ctx,
                "deck_scrub",
                json!({ "deck": 1, "action": "move", "position_us": step * 10_000 }),
            );
            render(&engine, 0.01);
        }
        let state = run(ctx, "deck_scrub", json!({ "deck": 1, "action": "end" }));
        assert_eq!(state["scrubbing"], true, "settling");
        render(&engine, 0.5);
        let state = engine.deck(1).unwrap();
        assert!(!state.scrubbing && !state.playing);
        assert!(
            (state.position_us - 500_000).abs() <= 1,
            "{}",
            state.position_us
        );
        assert!(matches!(
            run_json(ctx, "deck_scrub", json!({ "deck": 1, "action": "move" })),
            Err(Error::InvalidInput(_))
        ));
        assert!(matches!(
            run_json(ctx, "deck_scrub", json!({ "deck": 1, "action": "fling" })),
            Err(Error::InvalidInput(_))
        ));
    }

    #[test]
    fn preview_plays_a_library_track_and_pauses_the_decks() {
        let Fixture {
            _dir,
            mut ctx,
            engine,
            track,
            no_grid,
            missing,
            ..
        } = fixture();
        let ctx = &mut ctx;
        // Stopping before anything started doesn't start the engine.
        let mut idle = Context::new(Library::open_in_memory().unwrap(), None);
        let state = run(&mut idle, "preview_stop", json!({}));
        assert_eq!(state["playing"], false);
        assert!(idle.running_engine().is_none());

        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        run(ctx, "deck_play", json!({ "deck": 1 }));
        let state = run(
            ctx,
            "preview_play",
            json!({ "track_id": no_grid, "position_us": 5_000_000 }),
        );
        assert_eq!(state["track_id"], no_grid);
        assert_eq!(state["playing"], true);
        assert_eq!(state["position_us"], 5_000_000);
        assert!(!engine.deck(1).unwrap().playing, "the deck paused");
        engine
            .wait_until_preview_loaded(Duration::from_secs(10))
            .unwrap();
        render(&engine, 0.25);
        let status = run(ctx, "player_status", json!({}));
        assert_eq!(status["preview"]["playing"], true);
        assert_eq!(status["preview"]["position_us"], 5_250_000);
        assert_eq!(status["preview"]["duration_us"], 20_000_000);
        let state = run(ctx, "preview_stop", json!({}));
        assert_eq!(state["playing"], false);
        assert_eq!(state["track_id"], no_grid);
        assert!(matches!(
            run_json(ctx, "preview_play", json!({ "track_id": missing })),
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            run_json(ctx, "preview_play", json!({ "track_id": 999 })),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn quantize_value_and_sync_phase_are_player_settings() {
        let Fixture {
            _dir,
            mut ctx,
            track,
            ..
        } = fixture();
        let ctx = &mut ctx;
        let status = run(ctx, "player_status", json!({}));
        assert_eq!(status["quantize_beats"], 1.0);
        assert_eq!(status["sync_phase"], "beat");
        let status = run(ctx, "player_set_quantize_value", json!({ "beats": 0.25 }));
        assert_eq!(status["quantize_beats"], 0.25);
        let status = run(ctx, "player_set_sync_phase", json!({ "unit": "bar" }));
        assert_eq!(status["sync_phase"], "bar");
        assert_eq!(status["quantize_beats"], 0.25);
        // With ¼ beat quantize, CUE snaps to the nearest 125 ms at 120 BPM.
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        run(
            ctx,
            "deck_seek",
            json!({ "deck": 1, "position_us": 2_130_000 }),
        );
        let state = run(ctx, "deck_cue", json!({ "deck": 1, "action": "press" }));
        assert_eq!(state["cue_us"], 2_125_000);
        assert!(matches!(
            run_json(ctx, "player_set_quantize_value", json!({ "beats": 2 })),
            Err(Error::Audio(tuneox_audio::Error::InvalidInput(_)))
        ));
        assert!(matches!(
            run_json(ctx, "player_set_sync_phase", json!({ "unit": "phrase" })),
            Err(Error::InvalidInput(_))
        ));
    }

    #[test]
    fn player_status_does_not_start_the_engine() {
        let library = Library::open_in_memory().unwrap();
        let mut ctx = Context::new(library, None);
        let status = run(&mut ctx, "player_status", json!({}));
        assert_eq!(status["running"], false);
        assert_eq!(status["hot_cue_gate"], false);
        assert_eq!(status["decks"][1]["deck"], 2);
        assert_eq!(status["decks"][1]["sync_mode"], "off");
        assert!(ctx.running_engine().is_none());
    }

    #[test]
    fn sampler_slots_fill_from_playlists_and_come_back_at_launch() {
        let mut f = fixture();
        let (track, no_grid) = (f.track, f.no_grid);
        let ctx = &mut f.ctx;
        let state = run(ctx, "sampler_load", json!({ "slot": 3, "track_id": track }));
        assert_eq!(state["slots"][0]["slot"], 3);
        assert_eq!(state["slots"][0]["bpm"], 120.0);
        run(
            ctx,
            "sampler_set",
            json!({ "slot": 3, "mode": "loop", "gain": 0.5, "sync": true, "volume": 0.6 }),
        );
        let state = run(ctx, "sampler_play", json!({ "slot": 3, "action": "play" }));
        assert_eq!(state["slots"][0]["playing"], true);
        render(&f.engine, 0.1);
        let ctx = &mut f.ctx;
        run(ctx, "sampler_play", json!({ "slot": 3, "action": "stop" }));

        // A sampler playlist fills slots 9 and 10.
        let list = run(ctx, "create_playlist", json!({ "name": "Samples" }));
        let id = list["id"].as_i64().unwrap();
        run(
            ctx,
            "add_to_playlist",
            json!({ "id": id, "track_ids": [no_grid, track] }),
        );
        let state = run(ctx, "sampler_load", json!({ "slot": 9, "playlist_id": id }));
        let slots: Vec<_> = state["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["slot"].clone(), s["track_id"].clone()))
            .collect();
        assert_eq!(
            slots,
            [
                (json!(3), json!(track)),
                (json!(9), json!(no_grid)),
                (json!(10), json!(track))
            ]
        );
        run(ctx, "sampler_load", json!({ "slot": 10 }));

        // The next launch loads them again, settings and all.
        let engine = Engine::offline(RATE);
        let next = Context::new(
            Library::open(&f.library_path).unwrap(),
            Some(f.library_path.clone()),
        );
        crate::sampler::restore(&next, &engine);
        let state = engine.sampler();
        assert_eq!(state.volume, 0.6);
        assert_eq!(
            state.slots.iter().map(|s| s.slot).collect::<Vec<_>>(),
            [3, 9]
        );
        let three = &state.slots[0].settings;
        assert_eq!(
            (three.mode, three.gain, three.sync),
            (tuneox_audio::SamplerMode::Loop, 0.5, true)
        );
    }

    #[test]
    fn rekordbox_sampler_pads_load_into_the_slots() {
        let mut f = fixture();
        let track = f.track;
        let dir = f._dir.path();
        let wav = dir.join("clicks.wav").display().to_string();
        let xml = dir.join("SamplerSettings1.xml");
        std::fs::write(
            &xml,
            format!(
                r#"<PROPERTIES><VALUE name="quantize" val="1"/><VALUE name="SamplerSet"><SamplerSet>
  <Track idx="1" url="{wav}" loop="1" mt="1" sync="1" gain="25"/>
  <Track idx="4" url="/not/here.wav" loop="0" mt="0" sync="0" gain="50"/>
  <Track idx="20" url="{wav}" loop="0" mt="0" sync="0" gain="50"/>
  <Track idx="64" url="/osc/NOISE.wav" loop="0" mt="1" sync="1" gain="50"/>
</SamplerSet></VALUE></PROPERTIES>"#
            ),
        )
        .unwrap();
        let out = run(
            &mut f.ctx,
            "sampler_import_rekordbox",
            json!({ "path": xml.display().to_string() }),
        );
        assert_eq!(out["loaded"], 1);
        assert_eq!(out["not_in_library"], json!(["/not/here.wav"]));
        assert_eq!(out["other_banks"], 1);
        let slot = &out["sampler"]["slots"][0];
        assert_eq!(
            (
                &slot["slot"],
                &slot["track_id"],
                &slot["mode"],
                &slot["gain"]
            ),
            (&json!(2), &json!(track), &json!("loop"), &json!(0.5))
        );
        assert_eq!(
            (&slot["sync"], &slot["key_lock"], &slot["quantize"]),
            (&json!(true), &json!(true), &json!(true))
        );

        // Saved: the next launch has them, key lock and quantize included.
        let engine = Engine::offline(RATE);
        let next = Context::new(
            Library::open(&f.library_path).unwrap(),
            Some(f.library_path.clone()),
        );
        crate::sampler::restore(&next, &engine);
        let s = engine.sampler().slots[0].settings;
        assert!(s.key_lock && s.quantize && s.sync);
    }

    #[test]
    fn sequencer_patterns_are_recorded_saved_and_loaded_again() {
        let mut f = fixture();
        let track = f.track;
        let ctx = &mut f.ctx;
        run(ctx, "sampler_load", json!({ "slot": 2, "track_id": track }));
        let state = run(
            ctx,
            "sequencer_set",
            json!({ "record": true, "bars": 2, "quantize_beats": 1 }),
        );
        assert_eq!(
            (state["recording"].clone(), state["bars"].clone()),
            (json!(true), json!(2))
        );
        render(&f.engine, 0.1);
        let ctx = &mut f.ctx;
        run(ctx, "sampler_play", json!({ "slot": 2, "action": "play" }));
        let state = run(ctx, "sequencer_set", json!({ "record": false }));
        assert_eq!(state["steps"], json!([{ "slot": 2, "beat": 0.0 }]));
        assert!(
            run_json(
                ctx,
                "sequencer_set",
                json!({ "erase": 2, "erase_all": true })
            )
            .is_err()
        );

        let saved = run(ctx, "sequencer_save", json!({ "name": "Kick roll" }));
        assert_eq!(saved["slots"], json!([{ "slot": 2, "track_id": track }]));
        let id = saved["id"].as_i64().unwrap();
        run(
            ctx,
            "sequencer_set",
            json!({ "erase_all": true, "bars": 1 }),
        );
        run(ctx, "sampler_load", json!({ "slot": 2 }));

        let list = run(ctx, "sequencer_list", json!({}));
        assert_eq!(list["patterns"][0]["name"], "Kick roll");
        let state = run(ctx, "sequencer_load", json!({ "id": id }));
        assert_eq!(state["bars"], 2);
        assert_eq!(state["steps"], json!([{ "slot": 2, "beat": 0.0 }]));
        let sampler = run(ctx, "sampler_status", json!({}));
        assert_eq!(
            sampler["slots"][0]["track_id"],
            json!(track),
            "its sample is back"
        );

        let list = run(ctx, "sequencer_delete", json!({ "id": id }));
        assert_eq!(list["patterns"], json!([]));
        assert!(run_json(ctx, "sequencer_load", json!({ "id": id })).is_err());
    }

    #[test]
    fn automix_plays_a_playlist_on_the_decks() {
        let mut f = fixture();
        let (track, no_grid) = (f.track, f.no_grid);
        let ctx = &mut f.ctx;
        let list = run(ctx, "create_playlist", json!({ "name": "Set" }));
        let id = list["id"].as_i64().unwrap();
        run(
            ctx,
            "add_to_playlist",
            json!({ "id": id, "track_ids": [track, no_grid] }),
        );
        let state = run(
            ctx,
            "automix_start",
            json!({ "playlist_id": id, "fade_secs": 2 }),
        );
        assert_eq!(state["on"], true);
        assert_eq!(state["fade_secs"], 2.0);
        // The files decode in the background; automix starts deck 1 once it can.
        for _ in 0..200 {
            render(&f.engine, 0.02);
            if f.engine.deck(1).unwrap().playing {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let ctx = &mut f.ctx;
        let status = run(ctx, "player_status", json!({}));
        assert_eq!(status["decks"][0]["track_id"], track);
        assert_eq!(status["decks"][0]["playing"], true);
        assert_eq!(
            status["decks"][1]["track_id"], no_grid,
            "the next track waits"
        );
        let state = run(ctx, "automix_set", json!({ "sync": false }));
        assert_eq!(state["sync"], false);
        let state = run(ctx, "automix_stop", json!({}));
        assert_eq!(state["on"], false);
    }

    #[test]
    fn midi_controls_drive_the_decks_and_mixer() {
        use crate::midi::{MidiHost, parse_rekordbox_csv};
        let mut f = fixture();
        let track = f.track;
        let ctx = &mut f.ctx;
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        f.engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        let ctx = &mut f.ctx;
        let status = run(ctx, "player_status", json!({}));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let host = MidiHost::offline(move |name, input| {
            log.lock().unwrap().push((name.to_string(), input));
            None
        });
        host.set_mapping(
            parse_rekordbox_csv(
                "PlayPause,PlayPause,Button,900B,0,1,,,900B,0,1,,,,\n\
                 Sync,Sync,Button,9058,0,1,,,9058,0,1,,,,\n\
                 TempoSlider,TempoSlider,KnobSliderHiRes,B000,0,1,,,,,,,,,\n\
                 ChannelFader,ChannelFader,KnobSliderHiRes,B013,0,1,,,,,,,,,\n\
                 EQLow,EQLow,KnobSliderHiRes,B00F,0,1,,,,,,,,,\n\
                 PAD3_HotCue,PAD3_PadMode1,Pad,9002,7,9,,,9002,7,9,,,,\n\
                 PAD4_BeatLoop,PAD4_PadMode4,Pad,9063,7,9,,,9063,7,9,,,,\n\
                 HeadphoneCue,HeadphoneCue,Button,9054,0,1,,,9054,0,1,,,,\n\
                 JogPitchBend,JogPitchBend,JogRotate,B021,0,1,,,,,,,,,\n",
            ),
            status,
        );
        for message in [
            [0x90, 0x0B, 0x7F],
            [0x90, 0x58, 0x7F],
            [0xB0, 0x00, 0x60],
            [0xB0, 0x13, 0x40],
            [0xB0, 0x0F, 0x00],
            [0x97, 0x02, 0x7F],
            [0x97, 0x02, 0x00],
            [0x97, 0x63, 0x7F],
            [0x90, 0x54, 0x7F],
            [0xB0, 0x21, 0x3E],
        ] {
            host.handle(&message);
        }
        let sent = sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 10, "{sent:?}");
        // Every command a control makes is one the player runs.
        let ctx = &mut f.ctx;
        for (name, input) in sent {
            run(ctx, &name, input);
        }
        let status = run(ctx, "player_status", json!({}));
        let deck = &status["decks"][0];
        assert_eq!(deck["playing"], true);
        assert!(deck["tempo_percent"].as_f64().unwrap() > 0.0);
        let slots: Vec<_> = deck["hot_cues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["slot"].as_u64())
            .collect();
        assert!(slots.contains(&Some(2)), "PAD3 set hot cue C: {slots:?}");
        assert_eq!(deck["loop"]["beats"], 2.0);
        assert_eq!(deck["pitch_bend"], "back");
        let ch = &status["mixer"]["channels"][0];
        assert_eq!(ch["cue"], true);
        assert!((ch["volume"].as_f64().unwrap() - 0.504).abs() < 0.01);
        assert!(ch["eq_low"].as_f64().unwrap() < -60.0);
    }

    #[test]
    fn stems_are_separated_cached_and_played_at_their_levels() {
        let mut f = fixture();
        let track = f.track;
        // Stands in for Demucs: each stem is a copy of the track.
        let script = f.library_path.with_file_name("fake-demucs");
        std::fs::write(
            &script,
            "#!/bin/sh\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\n\
             mkdir -p \"$out/htdemucs\"\nfor s in vocals drums bass other; do cp \"$1\" \"$out/htdemucs/$s.wav\"; done\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        *crate::stems::SEPARATOR.lock().unwrap() = Some(script);
        let ctx = &mut f.ctx;
        let err = run_json(ctx, "deck_stem_set", json!({ "deck": 1, "vocals": 0 }))
            .unwrap_err()
            .to_string();
        assert!(err.contains("empty"), "{err}");
        let out = run(ctx, "separate_stems", json!({ "track_ids": [track] }));
        assert!(
            ["separating", "done"].contains(&out[0]["state"].as_str().unwrap()),
            "{out}"
        );
        let mut state = out[0]["state"].clone();
        for _ in 0..500 {
            state = run(ctx, "stems_status", json!({ "track_ids": [track] }))[0]["state"].clone();
            if state != "separating" {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(state, "done");
        let folder = f
            .library_path
            .with_file_name("Stems")
            .join(track.to_string());
        assert!(folder.join("vocals.wav").is_file() && folder.join("other.wav").is_file());
        run(ctx, "deck_load", json!({ "deck": 1, "track_id": track }));
        f.engine
            .wait_until_loaded(1, Duration::from_secs(10))
            .unwrap();
        let ctx = &mut f.ctx;
        let deck = run(
            ctx,
            "deck_stem_set",
            json!({ "deck": 1, "vocals": 0, "bass": 0.5 }),
        );
        render(&f.engine, 0.05);
        let deck_now = f.engine.deck(1).unwrap();
        assert_eq!(deck_now.stems, Some([0.0, 1.0, 0.5, 1.0]), "{deck}");
        let ctx = &mut f.ctx;
        let deck = run(ctx, "deck_stem_set", json!({ "deck": 1, "drums": 0 }));
        assert_eq!(deck["stems"], json!([0.0, 0.0, 0.5, 1.0]));
        // A Stem Cue: hot cue A (stored in the fixture) brings everything
        // back but the bass.
        let cues = run(
            ctx,
            "set_stem_cue",
            json!({ "track_id": track, "slot": 0, "bass": 0 }),
        );
        assert_eq!(cues, json!([{ "slot": 0, "levels": [1.0, 1.0, 0.0, 1.0] }]));
        let deck = run(
            ctx,
            "deck_hot_cue",
            json!({ "deck": 1, "slot": 0, "action": "press" }),
        );
        assert_eq!(deck["stems"], json!([1.0, 1.0, 0.0, 1.0]));
        let cues = run(
            ctx,
            "set_stem_cue",
            json!({ "track_id": track, "slot": 0, "clear": true }),
        );
        assert_eq!(cues, json!([]));
        // Cached: asking again doesn't redo it.
        let again = run(ctx, "separate_stems", json!({ "track_ids": [track] }));
        assert_eq!(again[0]["state"], "done");
    }

    #[test]
    fn deck_commands_are_playback_commands() {
        let catalog = catalog();
        let effect = |name: &str| catalog.iter().find(|c| c.name == name).unwrap().effect;
        // Commands that can save to the library are edits.
        for name in [
            "deck_hot_cue",
            "deck_hot_cue_delete",
            "deck_memory_cue_set",
            "deck_memory_cue_delete",
            "mixer_set",
        ] {
            assert_eq!(effect(name), Effect::Edit, "{name}");
        }
        // Every deck, mixer, preview and player command runs on the player.
        for info in &catalog {
            let player = [
                "deck_", "mixer_", "player_", "preview_", "fx_", "record_", "sampler_", "automix_",
                "link_", "dvs_", "sequencer_", "merge_fx", "pad_press", "drum_status", "drum_slot_load",
                "drum_capture", "drum_swap", "drum_set", "drum_fx", "drum_preset_save", "drum_preset_load",
            ]
            .iter()
            .any(|prefix| info.name.starts_with(prefix))
                // LINK EXPORT serves players over the network; it isn't Ableton Link.
                && !info.name.starts_with("link_export_");
            assert_eq!(info.player, player, "{}", info.name);
        }
        for name in [
            "deck_load",
            "deck_play",
            "deck_pause",
            "deck_cue",
            "deck_memory_cue",
            "deck_seek",
            "deck_scrub",
            "preview_play",
            "preview_stop",
            "deck_beat_jump",
            "deck_loop",
            "deck_loop_in",
            "deck_loop_out",
            "deck_reloop",
            "deck_loop_resize",
            "deck_loop_exit",
            "deck_set_tempo",
            "deck_set_bpm",
            "deck_tempo_reset",
            "deck_set_tempo_range",
            "deck_pitch_bend",
            "deck_sync",
            "deck_set_master",
            "deck_set_quantize",
            "player_set_hot_cue_gate",
            "player_set_quantize_value",
            "player_set_sync_phase",
        ] {
            assert_eq!(effect(name), Effect::Playback, "{name}");
        }
        assert_eq!(effect("player_status"), Effect::Read);
        let load = catalog.iter().find(|c| c.name == "deck_load").unwrap();
        let properties = &load.output_schema["properties"];
        for key in [
            "position_us",
            "at_ms",
            "rate",
            "loop",
            "last_loop",
            "sync_mode",
            "hot_cues",
            "memory_cues",
        ] {
            assert!(properties[key].is_object(), "schema has {key}");
        }
    }
}

pub struct DeckKeyShift;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckKeyShiftInput {
    /// 1–4.
    pub deck: u8,
    /// Semitones, −12…12; 0 plays the track in its own key.
    pub semitones: i8,
}

impl Command for DeckKeyShift {
    const NAME: &'static str = "deck_key_shift";
    const DESCRIPTION: &'static str = "Shifts a deck's key by semitones (−12…12, 0 resets) without changing its tempo, as rekordbox's KEY SHIFT. With master tempo off, the shift adds to the pitch change the tempo brings.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckKeyShiftInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckKeyShiftInput) -> Result<DeckState> {
        if !(-12..=12).contains(&input.semitones) {
            return Err(Error::InvalidInput("semitones must be −12…12".into()));
        }
        on_deck(ctx, input.deck, |e, d| e.set_key_shift(d, input.semitones))
    }
}

/// A deck switch going on or off.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSwitchInput {
    /// 1–4.
    pub deck: u8,
    pub on: bool,
}

pub struct DeckSlip;

impl Command for DeckSlip {
    const NAME: &'static str = "deck_slip";
    const DESCRIPTION: &'static str = "SLIP on or off, as rekordbox's SLIP: while on, reverse (deck_reverse), scratching (deck_scrub), pausing and beat loops leave the track running underneath, and when they end playback picks up where it would have been (`slip_position_us` shows where). Turning it off mid-move stays where the deck is.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSwitchInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSwitchInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_slip(d, input.on))
    }
}

pub struct DeckReverse;

impl Command for DeckReverse {
    const NAME: &'static str = "deck_reverse";
    const DESCRIPTION: &'static str = "REV on or off: the deck plays backwards (stopping at the start; loops wrap backwards). With SLIP on, turning it off picks up where the track would have been.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSwitchInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSwitchInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| e.set_reverse(d, input.on))
    }
}

pub struct DeckBrake;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckBrakeInput {
    /// 1–4.
    pub deck: u8,
    /// How long it takes to stop, 0.05–10 s (default 1).
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Throw it backwards first (spin-back) instead of slowing it forwards.
    #[serde(default)]
    pub spin_back: bool,
}

impl Command for DeckBrake {
    const NAME: &'static str = "deck_brake";
    const DESCRIPTION: &'static str = "Brake: a playing deck slows to a stop like a turntable switched off, over `seconds` (default 1), then pauses; `spin_back` throws it backwards at 3× and lets it slow to a stop. PLAY during it carries on.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckBrakeInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckBrakeInput) -> Result<DeckState> {
        let seconds = input.seconds.unwrap_or(1.0);
        on_deck(ctx, input.deck, |e, d| e.brake(d, seconds, input.spin_back))
    }
}

pub struct DeckLoopRoll;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckLoopRollInput {
    /// 1–4.
    pub deck: u8,
    /// Roll length in beats, 1/64–512 (rekordbox's pads: 1/32–4).
    pub beats: f64,
    pub action: ButtonAction,
}

impl Command for DeckLoopRoll {
    const NAME: &'static str = "deck_loop_roll";
    const DESCRIPTION: &'static str = "Loop roll, as rekordbox's Beat Loop/roll pads: `press` loops `beats` from the beat just played (quantized) while the track runs on underneath; another size while held keeps the start; `release` picks up where the track would have been. Needs a beat grid. A roll slips whether or not SLIP is on, and isn't what RELOOP brings back.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckLoopRollInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckLoopRollInput) -> Result<DeckState> {
        on_deck(ctx, input.deck, |e, d| {
            e.loop_roll(d, input.beats, input.action.pressed())
        })
    }
}

/// The track's key as heard on a deck, in semitones above C major (a minor
/// key counts as its relative major, which mixes with it), unrounded.
fn heard_key(key: tuneox_core::MusicalKey, state: &DeckState) -> f64 {
    let major = match key.mode {
        tuneox_core::Mode::Major => key.tonic,
        tuneox_core::Mode::Minor => key.tonic + 3,
    } as f64;
    let tempo = if state.master_tempo {
        0.0
    } else {
        12.0 * (1.0 + state.tempo_percent / 100.0).log2()
    };
    major + state.key_shift as f64 + tempo
}

/// The key shift that brings `this` into `target`'s key (or its relative
/// major/minor) the short way: −5…6 semitones.
fn key_sync_shift(
    this: tuneox_core::MusicalKey,
    this_state: &DeckState,
    target: tuneox_core::MusicalKey,
    target_state: &DeckState,
) -> i8 {
    let unshifted = heard_key(this, this_state) - this_state.key_shift as f64;
    let d = (heard_key(target, target_state) - unshifted).round() as i64;
    let d = d.rem_euclid(12);
    (if d > 6 { d - 12 } else { d }) as i8
}

pub struct DeckKeySync;

#[derive(Debug, Serialize, JsonSchema)]
pub struct DeckKeySyncOutput {
    pub deck: DeckState,
    /// The deck whose key it matched.
    pub matched_deck: u8,
}

impl Command for DeckKeySync {
    const NAME: &'static str = "deck_key_sync";
    const DESCRIPTION: &'static str = "Key sync, as rekordbox's KEY SYNC: shifts a deck's key (deck_key_shift) the short way to another deck's key as heard (the sync master, else a playing deck, else any loaded one), or to its relative major/minor, which mixes the same. Both tracks need a key.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckInput;
    type Output = DeckKeySyncOutput;

    fn run(ctx: &mut Context, input: DeckInput) -> Result<DeckKeySyncOutput> {
        let deck = check_deck(input.deck)?;
        let (this, target) = {
            let decks = ctx.engine()?.status().decks;
            let this = decks[deck as usize - 1].clone();
            // The sync master if that's another deck, else a playing deck,
            // else any other deck with a track.
            let others = || {
                decks
                    .iter()
                    .filter(|d| d.deck != deck && d.track_id.is_some())
            };
            let target = others()
                .find(|d| d.master)
                .or_else(|| others().find(|d| d.playing))
                .or_else(|| others().next())
                .cloned()
                .ok_or_else(|| Error::InvalidInput("no other deck has a track to match".into()))?;
            (this, target)
        };
        let key = |s: &DeckState| -> Result<tuneox_core::MusicalKey> {
            let id = s
                .track_id
                .ok_or_else(|| Error::InvalidInput(format!("deck {} has no track", s.deck)))?;
            ctx.library
                .track(id)?
                .and_then(|t| t.info.key)
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "deck {}'s track has no key; analyse it first",
                        s.deck
                    ))
                })
        };
        let shift = key_sync_shift(key(&this)?, &this, key(&target)?, &target);
        Ok(DeckKeySyncOutput {
            deck: ctx.engine()?.set_key_shift(deck, shift)?,
            matched_deck: target.deck,
        })
    }
}

#[cfg(test)]
mod key_sync_tests {
    use super::*;
    use tuneox_core::MusicalKey;

    fn state(shift: i8, tempo: f64, lock: bool) -> DeckState {
        let mut s = DeckState::empty(1);
        (s.key_shift, s.tempo_percent, s.master_tempo) = (shift, tempo, lock);
        s
    }

    #[test]
    fn key_sync_takes_the_short_way_to_a_compatible_key() {
        let k = |t: &str| MusicalKey::parse(t).unwrap();
        let plain = state(0, 0.0, true);
        assert_eq!(
            key_sync_shift(k("8A"), &plain, k("8A"), &plain),
            0,
            "same key"
        );
        assert_eq!(
            key_sync_shift(k("8A"), &plain, k("8B"), &plain),
            0,
            "relative major mixes already"
        );
        // Am → Bm: up 2; Am → Fm: down 4, not up 8.
        assert_eq!(key_sync_shift(k("Am"), &plain, k("Bm"), &plain), 2);
        assert_eq!(key_sync_shift(k("Am"), &plain, k("Fm"), &plain), -4);
        // The target already shifted +1: follow it.
        assert_eq!(
            key_sync_shift(k("Am"), &plain, k("Am"), &state(1, 0.0, true)),
            1
        );
        // This deck's own shift is replaced, not added to.
        assert_eq!(
            key_sync_shift(k("Am"), &state(5, 0.0, true), k("Am"), &plain),
            0
        );
        // Without master tempo, +12.25% raises the target 2 semitones.
        assert_eq!(
            key_sync_shift(k("Am"), &plain, k("Am"), &state(0, 12.25, false)),
            2
        );
    }
}
