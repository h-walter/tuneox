//! Cue colours, comments (names) and active loops, as rekordbox's cue list
//! edits them.
//! The library changes at once (recorded, so `undo` reverses it) and every
//! deck holding the track shows it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Cue, TrackId};

use crate::{Command, Context, Effect, Error, Result};

/// Highest index of rekordbox's hot cue colour palette.
const MAX_COLOR: u8 = 62;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCueColorInput {
    pub track_id: TrackId,
    /// The hot cue's slot, 0 = A … 15 = P. Without it, the memory cue or
    /// loop starting at `start_us`.
    pub hot_cue: Option<u8>,
    pub start_us: Option<i64>,
    /// Index into rekordbox's hot cue palette, 1–62; null for the slot's
    /// default colour.
    pub color: Option<u8>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCueCommentInput {
    pub track_id: TrackId,
    /// The hot cue's slot, 0 = A … 15 = P. Without it, the memory cue or
    /// loop starting at `start_us`.
    pub hot_cue: Option<u8>,
    pub start_us: Option<i64>,
    /// The cue's name shown on the pad and in the cue list; null or empty
    /// removes it.
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CueEditOutput {
    /// The cues edited, as they were before (for undo).
    pub previous: Vec<Cue>,
    /// Decks (1 or 2) holding the track, which show the change.
    pub decks: Vec<u8>,
}

pub struct SetCueColor;

impl Command for SetCueColor {
    const NAME: &'static str = "set_cue_color";
    const DESCRIPTION: &'static str = "Sets a cue's colour: a hot cue by slot (0 = A … 15 = P) or a memory cue/loop by start_us. color is rekordbox's hot cue palette index 1–62, or null for the slot's default. Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetCueColorInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetCueColorInput) -> Result<CueEditOutput> {
        if input.color.is_some_and(|c| c == 0 || c > MAX_COLOR) {
            return Err(Error::InvalidInput(format!(
                "color must be 1–{MAX_COLOR} or null"
            )));
        }
        edit(
            ctx,
            input.track_id,
            input.hot_cue,
            input.start_us,
            Some(input.color),
            None,
            None,
        )
    }
}

pub struct SetCueComment;

impl Command for SetCueComment {
    const NAME: &'static str = "set_cue_comment";
    const DESCRIPTION: &'static str = "Names a cue (rekordbox's cue comment): a hot cue by slot (0 = A … 15 = P) or a memory cue/loop by start_us. null or empty removes the name. Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetCueCommentInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetCueCommentInput) -> Result<CueEditOutput> {
        let comment = input.comment.as_deref().map(str::trim);
        edit(
            ctx,
            input.track_id,
            input.hot_cue,
            input.start_us,
            None,
            Some(comment),
            None,
        )
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetActiveLoopInput {
    pub track_id: TrackId,
    /// Start of the memory loop.
    pub start_us: i64,
    pub active: bool,
}

pub struct SetActiveLoop;

impl Command for SetActiveLoop {
    const NAME: &'static str = "set_active_loop";
    const DESCRIPTION: &'static str = "Flags a memory loop (by start_us) as an active loop, or clears the flag. A deck playing the track engages an active loop by itself when playback reaches its start, as rekordbox with Active Loop Playback on. Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetActiveLoopInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetActiveLoopInput) -> Result<CueEditOutput> {
        ctx.flush_saves();
        let is_loop = ctx
            .library
            .cues(input.track_id)?
            .iter()
            .any(|c| c.hot_cue.is_none() && c.start_us == input.start_us && c.end_us.is_some());
        if !is_loop {
            return Err(Error::NotFound(format!(
                "memory loop at {} µs on track {}",
                input.start_us, input.track_id
            )));
        }
        let (track, start) = (input.track_id, Some(input.start_us));
        edit(ctx, track, None, start, None, None, Some(input.active))
    }
}

fn edit(
    ctx: &mut Context,
    track: TrackId,
    hot_cue: Option<u8>,
    start_us: Option<i64>,
    color: Option<Option<u8>>,
    comment: Option<Option<&str>>,
    active_loop: Option<bool>,
) -> Result<CueEditOutput> {
    let start_us = match (hot_cue, start_us) {
        (Some(slot), None) if slot < 16 => 0,
        (Some(slot), None) => {
            return Err(Error::InvalidInput(format!(
                "hot_cue must be 0–15, not {slot}"
            )));
        }
        (None, Some(t)) => t,
        _ => {
            return Err(Error::InvalidInput(
                "give hot_cue or start_us, not both".into(),
            ));
        }
    };
    // A cue just set on a deck may still be on its way to the library.
    ctx.flush_saves();
    let previous = ctx
        .library
        .edit_cue(track, hot_cue, start_us, color, comment, active_loop)?;
    if previous.is_empty() {
        return Err(Error::NotFound(match hot_cue {
            Some(slot) => format!("hot cue {} on track {track}", (b'A' + slot) as char),
            None => format!("memory cue at {start_us} µs on track {track}"),
        }));
    }
    let decks = match ctx.running_engine() {
        Some(engine) => {
            engine.reset_cues(track, &ctx.library.cues(track)?)?;
            engine.decks_with(track)
        }
        None => Vec::new(),
    };
    Ok(CueEditOutput { previous, decks })
}
