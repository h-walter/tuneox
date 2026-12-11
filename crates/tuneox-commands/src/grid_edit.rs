//! Beat grid edits on a deck, like rekordbox's grid edit mode: set the
//! downbeat at the playhead, nudge the grid, set, double or halve the BPM.
//! The decks holding the track change at once; the library write happens in
//! the background like other deck edits. Each edit returns the grid it
//! replaced, so `set_beat_grid` can undo it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Beat, BeatGrid, TrackId};

use crate::decks::DeckInput;
use crate::saves::Save;
use crate::{Command, Context, Effect, Error, Result};

/// Tempos rekordbox's grids allow.
const BPM_RANGE: std::ops::RangeInclusive<f64> = 20.0..=999.0;

#[derive(Debug, Serialize, JsonSchema)]
pub struct GridEditOutput {
    pub track_id: TrackId,
    /// The grid's tempo now (the average, if it changes along the track).
    pub bpm: Option<f64>,
    /// Where the first beat is now.
    pub first_beat_us: Option<i64>,
    /// The grid now, every beat.
    pub beats: Vec<Beat>,
    /// The grid before this edit (empty: there was none). Pass it to
    /// `set_beat_grid` to undo.
    pub previous: Vec<Beat>,
}

/// Applies `edit` to the grid on `deck` (or, if the track has none, the
/// steady grid its BPM implies) given the playhead and track length.
fn edit_on_deck(
    ctx: &mut Context,
    deck: u8,
    edit: impl FnOnce(Option<BeatGrid>, i64, i64) -> Result<BeatGrid>,
) -> Result<GridEditOutput> {
    let engine = ctx.engine()?.clone();
    let state = engine.deck(deck)?;
    let track = state
        .track_id
        .ok_or_else(|| Error::InvalidInput(format!("deck {deck} has no track loaded")))?;
    refuse_locked(ctx, track)?;
    let previous = engine.beat_grid(deck)?;
    let current = match &previous {
        Some(grid) if !grid.beats.is_empty() => Some(grid.clone()),
        _ => ctx
            .library
            .track(track)?
            .and_then(|t| t.info.bpm)
            .filter(|bpm| BPM_RANGE.contains(bpm))
            .map(|bpm| BeatGrid::steady(bpm, 0, 1, state.duration_us)),
    };
    let grid = edit(current, state.position_us, state.duration_us)?;
    engine.set_grid(track, Some(&grid))?;
    let out = GridEditOutput {
        track_id: track,
        bpm: grid.average_bpm(),
        first_beat_us: grid.beats.first().map(|b| b.time_us),
        beats: grid.beats.clone(),
        previous: previous.map(|g| g.beats).unwrap_or_default(),
    };
    ctx.save(Save::SetGrid {
        track,
        grid: Some(grid),
    })?;
    Ok(out)
}

fn refuse_locked(ctx: &Context, track: tuneox_core::TrackId) -> Result<()> {
    if ctx.library.analysis_locked(track)? {
        return Err(Error::InvalidInput(
            "this track's analysis is locked; unlock it (Edit info) to edit the beat grid".into(),
        ));
    }
    Ok(())
}

fn need_grid(grid: Option<BeatGrid>) -> Result<BeatGrid> {
    grid.ok_or_else(|| {
        Error::InvalidInput("the track has no beat grid or BPM yet; set a BPM first".into())
    })
}

pub struct GridSetDownbeat;

impl Command for GridSetDownbeat {
    const NAME: &'static str = "grid_set_downbeat";
    const DESCRIPTION: &'static str = "Moves the beat nearest the deck's playhead onto the playhead and makes it the first beat of a bar; the whole grid moves with it. Pause on the kick first.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeckInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: DeckInput) -> Result<GridEditOutput> {
        edit_on_deck(ctx, input.deck, |grid, at, length| {
            Ok(need_grid(grid)?.with_downbeat_at(at, length))
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridShiftInput {
    /// 1 or 2.
    pub deck: u8,
    /// Milliseconds to move the grid: positive is later, negative earlier.
    pub ms: f64,
}

pub struct GridShift;

impl Command for GridShift {
    const NAME: &'static str = "grid_shift";
    const DESCRIPTION: &'static str = "Moves the deck's whole beat grid later (positive ms) or earlier (negative ms), keeping its tempo.";
    const EFFECT: Effect = Effect::Edit;
    type Input = GridShiftInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: GridShiftInput) -> Result<GridEditOutput> {
        if !input.ms.is_finite() || input.ms.abs() > 10_000.0 {
            return Err(Error::InvalidInput(format!(
                "ms must be within ±10000, not {}",
                input.ms
            )));
        }
        let delta = (input.ms * 1000.0).round() as i64;
        edit_on_deck(ctx, input.deck, |grid, _, length| {
            Ok(need_grid(grid)?.shifted(delta, length))
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridSetBpmInput {
    /// 1 or 2.
    pub deck: u8,
    /// The new tempo, 20–999.
    pub bpm: f64,
}

pub struct GridSetBpm;

impl Command for GridSetBpm {
    const NAME: &'static str = "grid_set_bpm";
    const DESCRIPTION: &'static str = "Gives the deck's track a steady beat grid at this BPM (typed or tapped). The beat nearest the playhead stays where it is; a track without a grid gets one with a downbeat at the playhead.";
    const EFFECT: Effect = Effect::Edit;
    type Input = GridSetBpmInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: GridSetBpmInput) -> Result<GridEditOutput> {
        if !BPM_RANGE.contains(&input.bpm) {
            return Err(Error::InvalidInput(format!(
                "BPM must be 20–999, not {}",
                input.bpm
            )));
        }
        edit_on_deck(ctx, input.deck, |grid, at, length| {
            Ok(match grid {
                Some(grid) => grid.with_bpm(input.bpm, at, length),
                None => BeatGrid::steady(input.bpm, at, 1, length),
            })
        })
    }
}

fn scale(ctx: &mut Context, deck: u8, factor: f64) -> Result<GridEditOutput> {
    edit_on_deck(ctx, deck, |grid, _, length| {
        let grid = need_grid(grid)?;
        let bpm = grid.average_bpm().unwrap_or(0.0) * factor;
        if !BPM_RANGE.contains(&bpm) {
            return Err(Error::InvalidInput(format!(
                "that would make the BPM {bpm:.2}; it must be 20–999"
            )));
        }
        need_grid(grid.scaled(factor, length))
    })
}

pub struct GridDouble;

impl Command for GridDouble {
    const NAME: &'static str = "grid_double";
    const DESCRIPTION: &'static str = "Doubles the deck's grid BPM (a beat between every two), keeping the first downbeat in place.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeckInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: DeckInput) -> Result<GridEditOutput> {
        scale(ctx, input.deck, 2.0)
    }
}

pub struct GridHalve;

impl Command for GridHalve {
    const NAME: &'static str = "grid_halve";
    const DESCRIPTION: &'static str =
        "Halves the deck's grid BPM (every other beat), keeping the first downbeat in place.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeckInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: DeckInput) -> Result<GridEditOutput> {
        scale(ctx, input.deck, 0.5)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridStretchInput {
    /// 1 or 2.
    pub deck: u8,
    /// Milliseconds to add to every beat's length (negative: shorter), up to ±50.
    pub ms: f64,
}

pub struct GridStretch;

impl Command for GridStretch {
    const NAME: &'static str = "grid_stretch";
    const DESCRIPTION: &'static str = "Widens (positive ms) or shrinks (negative) the deck's beat interval, making the grid a steady one at the new tempo; the beat nearest the playhead stays where it is. For grids that drift off the kicks further into the track.";
    const EFFECT: Effect = Effect::Edit;
    type Input = GridStretchInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: GridStretchInput) -> Result<GridEditOutput> {
        if !input.ms.is_finite() || input.ms.abs() > 50.0 {
            return Err(Error::InvalidInput(format!(
                "ms must be within ±50, not {}",
                input.ms
            )));
        }
        edit_on_deck(ctx, input.deck, |grid, at, length| {
            let grid = need_grid(grid)?.stretched(input.ms * 1000.0, at, length);
            match grid {
                Some(g) if g.average_bpm().is_some_and(|b| BPM_RANGE.contains(&b)) => Ok(g),
                _ => Err(Error::InvalidInput(
                    "that would take the BPM outside 20–999".into(),
                )),
            }
        })
    }
}

pub struct GridShiftBars;

impl Command for GridShiftBars {
    const NAME: &'static str = "grid_shift_bars";
    const DESCRIPTION: &'static str = "Makes the beat nearest the deck's playhead beat 1 of a bar (rekordbox's 1.1 Bars) by renumbering the bars; no beat moves. grid_set_downbeat also moves the grid onto the playhead.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeckInput;
    type Output = GridEditOutput;

    fn run(ctx: &mut Context, input: DeckInput) -> Result<GridEditOutput> {
        edit_on_deck(ctx, input.deck, |grid, at, _| {
            Ok(need_grid(grid)?.with_bar_start_at(at))
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetBeatGridInput {
    pub track_id: TrackId,
    /// Every beat, in order (empty removes the grid), e.g. a grid edit's
    /// `previous` to undo it.
    pub beats: Vec<Beat>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SetBeatGridOutput {
    /// Decks (1 or 2) holding the track, which now use this grid.
    pub decks: Vec<u8>,
}

pub struct SetBeatGrid;

impl Command for SetBeatGrid {
    const NAME: &'static str = "set_beat_grid";
    const DESCRIPTION: &'static str = "Replaces a track's whole beat grid (empty beats removes it), on the decks holding it too. Undoes a grid edit when given the edit's `previous`. Re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetBeatGridInput;
    type Output = SetBeatGridOutput;

    fn run(ctx: &mut Context, input: SetBeatGridInput) -> Result<SetBeatGridOutput> {
        if ctx.library.track(input.track_id)?.is_none() {
            return Err(Error::NotFound(format!("track {}", input.track_id)));
        }
        refuse_locked(ctx, input.track_id)?;
        if input.beats.windows(2).any(|w| w[1].time_us <= w[0].time_us) {
            return Err(Error::InvalidInput("beats must be in time order".into()));
        }
        let grid = (!input.beats.is_empty()).then_some(BeatGrid { beats: input.beats });
        let decks = match ctx.running_engine() {
            Some(engine) => engine.set_grid(input.track_id, grid.as_ref())?,
            None => Vec::new(),
        };
        ctx.save(Save::SetGrid {
            track: input.track_id,
            grid,
        })?;
        Ok(SetBeatGridOutput { decks })
    }
}
