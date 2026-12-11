//! Stem separation and per-stem levels on the decks.
//!
//! Separation runs Demucs (MIT-licensed code and weights), installed by the
//! user (`pip install demucs`), on a background thread; TuneOx ships no
//! model. Its four stems are cached as WAVs in `Stems/<track id>/` next to
//! the library, and a deck plays them at its own levels once attached.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::Mutex;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::{DeckState, Source};
use tuneox_core::TrackId;

use crate::{Command, Context, Effect, Error, Result};

/// The stems in the order the decks use.
pub const STEMS: [&str; 4] = ["vocals", "drums", "bass", "other"];

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum StemState {
    None,
    Separating,
    Done { folder: PathBuf },
    Failed { error: String },
}

/// Separations running or failed in this session, by track.
static JOBS: Mutex<Option<HashMap<TrackId, StemState>>> = Mutex::new(None);

fn jobs() -> std::sync::MutexGuard<'static, Option<HashMap<TrackId, StemState>>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

fn folder(ctx: &Context, id: TrackId) -> Result<PathBuf> {
    let library = ctx
        .library_path
        .as_ref()
        .ok_or_else(|| Error::InvalidInput("no library folder for the stems".into()))?;
    Ok(library.with_file_name("Stems").join(id.to_string()))
}

fn files(folder: &Path) -> Option<[PathBuf; 4]> {
    let files = STEMS.map(|s| folder.join(format!("{s}.wav")));
    files.iter().all(|f| f.is_file()).then_some(files)
}

fn state(ctx: &Context, id: TrackId) -> Result<StemState> {
    let folder = folder(ctx, id)?;
    if files(&folder).is_some() {
        return Ok(StemState::Done { folder });
    }
    Ok(jobs()
        .as_ref()
        .and_then(|j| j.get(&id).cloned())
        .unwrap_or(StemState::None))
}

/// A stand-in separator for tests.
#[cfg(test)]
pub(crate) static SEPARATOR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The separator: `TUNEOX_DEMUCS` if set, else `demucs` on the PATH.
fn demucs() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = SEPARATOR.lock().unwrap().clone() {
        return path;
    }
    std::env::var_os("TUNEOX_DEMUCS")
        .map(PathBuf::from)
        .unwrap_or_else(|| "demucs".into())
}

fn separate(audio: &Path, folder: &Path) -> std::result::Result<(), String> {
    let work = folder.with_extension("part");
    let _ = std::fs::remove_dir_all(&work);
    let output = Process::new(demucs())
        .args(["-n", "htdemucs", "--filename", "{stem}.{ext}", "-o"])
        .arg(&work)
        .arg(audio)
        .output()
        .map_err(|e| format!("couldn't run Demucs ({e}); install it with `pip install demucs`"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!(
            "Demucs failed: {}",
            err.lines().last().unwrap_or("no message")
        ));
    }
    let made = work.join("htdemucs");
    if files(&made).is_none() {
        let _ = std::fs::remove_dir_all(&work);
        return Err("Demucs didn't write the four stems".into());
    }
    let _ = std::fs::remove_dir_all(folder);
    std::fs::rename(&made, folder).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeparateStemsInput {
    pub track_ids: Vec<TrackId>,
    /// Separate again even if stems are cached.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TrackStems {
    pub track_id: TrackId,
    #[serde(flatten)]
    pub state: StemState,
}

pub struct SeparateStems;

impl Command for SeparateStems {
    const NAME: &'static str = "separate_stems";
    const DESCRIPTION: &'static str = "Separates tracks into four stems (vocals, drums, bass, other) with Demucs (htdemucs, MIT), which must be installed (`pip install demucs`; TUNEOX_DEMUCS names another executable). Runs in the background one track at a time, about real time or faster; stems_status follows it. Stems are cached as WAVs in Stems/<track id> next to the library; cached tracks aren't redone unless `force`.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SeparateStemsInput;
    type Output = Vec<TrackStems>;

    fn run(ctx: &mut Context, input: SeparateStemsInput) -> Result<Vec<TrackStems>> {
        let mut queue = Vec::new();
        for &id in &input.track_ids {
            let (_, audio) = crate::decks::track_file(ctx, id)?;
            let folder = folder(ctx, id)?;
            let current = state(ctx, id)?;
            if current == StemState::Separating
                || (!input.force && matches!(current, StemState::Done { .. }))
            {
                continue;
            }
            jobs()
                .get_or_insert_default()
                .insert(id, StemState::Separating);
            queue.push((id, audio, folder));
        }
        if !queue.is_empty() {
            std::thread::Builder::new()
                .name("tuneox-stems".into())
                .spawn(move || {
                    for (id, audio, folder) in queue {
                        if let Some(parent) = folder.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let done = match separate(&audio, &folder) {
                            Ok(()) => StemState::Done { folder },
                            Err(error) => StemState::Failed { error },
                        };
                        jobs().get_or_insert_default().insert(id, done);
                    }
                })
                .map_err(|e| Error::InvalidInput(e.to_string()))?;
        }
        input
            .track_ids
            .iter()
            .map(|&id| {
                Ok(TrackStems {
                    track_id: id,
                    state: state(ctx, id)?,
                })
            })
            .collect()
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StemsStatusInput {
    pub track_ids: Vec<TrackId>,
}

pub struct StemsStatus;

impl Command for StemsStatus {
    const NAME: &'static str = "stems_status";
    const DESCRIPTION: &'static str = "Whether tracks have stems: none, separating, done (with their folder) or failed (with why).";
    const EFFECT: Effect = Effect::Read;
    type Input = StemsStatusInput;
    type Output = Vec<TrackStems>;

    fn run(ctx: &mut Context, input: StemsStatusInput) -> Result<Vec<TrackStems>> {
        input
            .track_ids
            .iter()
            .map(|&id| {
                Ok(TrackStems {
                    track_id: id,
                    state: state(ctx, id)?,
                })
            })
            .collect()
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckStemSetInput {
    /// 1 or 2.
    pub deck: u8,
    /// Levels 0–1 (0 mutes); left out, a stem keeps its level.
    #[serde(default)]
    pub vocals: Option<f32>,
    #[serde(default)]
    pub drums: Option<f32>,
    #[serde(default)]
    pub bass: Option<f32>,
    #[serde(default)]
    pub other: Option<f32>,
}

pub struct DeckStemSet;

impl Command for DeckStemSet {
    const NAME: &'static str = "deck_stem_set";
    const DESCRIPTION: &'static str = "Sets the levels (0–1, 0 mutes) of the vocals, drums, bass and other stems of the track on a deck. The track's stems (from separate_stems) are attached the first time; with every stem at 1 the deck plays the track itself.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckStemSetInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckStemSetInput) -> Result<DeckState> {
        let set = [input.vocals, input.drums, input.bass, input.other];
        set_levels(ctx, input.deck, set)
    }
}

/// Sets a deck's stem levels (`None` keeps one), attaching its track's
/// stems the first time.
pub(crate) fn set_levels(ctx: &mut Context, deck: u8, set: [Option<f32>; 4]) -> Result<DeckState> {
    let engine = ctx.engine()?.clone();
    let state = engine.deck(deck)?;
    let id = state
        .track_id
        .ok_or_else(|| Error::InvalidInput(format!("deck {deck} is empty")))?;
    let gains = match state.stems {
        Some(gains) => gains,
        None => {
            let stems = files(&folder(ctx, id)?).ok_or_else(|| {
                Error::InvalidInput(format!("track {id} has no stems yet: run separate_stems"))
            })?;
            engine.deck_stems(deck, Some(stems.map(Source::File)))?;
            [1.0; 4]
        }
    };
    let gains: [f32; 4] = std::array::from_fn(|i| set[i].map_or(gains[i], |g| g.clamp(0.0, 1.0)));
    Ok(engine.set_stem_gains(deck, gains)?)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetStemCueInput {
    pub track_id: TrackId,
    /// Hot cue pad 0 = A … 15 = P.
    pub slot: u8,
    /// Levels 0–1 the pad sets (0 mutes); left out, a stem plays at 1.
    #[serde(default)]
    pub vocals: Option<f32>,
    #[serde(default)]
    pub drums: Option<f32>,
    #[serde(default)]
    pub bass: Option<f32>,
    #[serde(default)]
    pub other: Option<f32>,
    /// The pad stops setting stems.
    #[serde(default)]
    pub clear: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct StemCue {
    pub slot: u8,
    /// Vocals, drums, bass, other.
    pub levels: [f32; 4],
}

pub struct SetStemCue;

impl Command for SetStemCue {
    const NAME: &'static str = "set_stem_cue";
    const DESCRIPTION: &'static str = "Stem Cue: makes a track's hot cue pad also set the deck's stem levels (vocals, drums, bass, other; 0–1, 0 mutes) when pressed, once the track's stems are separated. `clear` stops it. Saved in TuneOx's library. Returns the track's stem cues.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetStemCueInput;
    type Output = Vec<StemCue>;

    fn run(ctx: &mut Context, input: SetStemCueInput) -> Result<Vec<StemCue>> {
        if ctx.library.track(input.track_id)?.is_none() {
            return Err(Error::NotFound(format!("track {}", input.track_id)));
        }
        if input.slot > 15 {
            return Err(Error::InvalidInput("slot is 0 (A) to 15 (P)".into()));
        }
        let levels = (!input.clear).then(|| {
            [input.vocals, input.drums, input.bass, input.other]
                .map(|g| g.unwrap_or(1.0).clamp(0.0, 1.0))
        });
        ctx.library
            .set_stem_cue(input.track_id, input.slot, levels)?;
        Ok(ctx
            .library
            .stem_cues(input.track_id)?
            .into_iter()
            .map(|(slot, levels)| StemCue { slot, levels })
            .collect())
    }
}
