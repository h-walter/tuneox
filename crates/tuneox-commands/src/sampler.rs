//! The sampler's commands. Which track is in each slot, and its settings,
//! are kept in settings.json (`sampler`) and loaded again when the player
//! starts.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use tuneox_audio::{Engine, SamplerMode, SamplerRequest, SamplerState, Source};
use tuneox_core::{PlaylistId, TrackId};

use crate::{Command, Context, Effect, Error, NoInput, Result};

const KEY: &str = "sampler";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    volume: Option<f32>,
    slots: Vec<SavedSlot>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SavedSlot {
    slot: u8,
    track_id: TrackId,
    mode: SamplerMode,
    gain: f32,
    sync: bool,
}

fn save(ctx: &Context, state: &SamplerState) -> Result<()> {
    let saved = Saved {
        volume: Some(state.volume),
        slots: state
            .slots
            .iter()
            .filter_map(|s| {
                Some(SavedSlot {
                    slot: s.slot,
                    track_id: s.track_id?,
                    mode: s.settings.mode,
                    gain: s.settings.gain,
                    sync: s.settings.sync,
                })
            })
            .collect(),
    };
    let value = serde_json::to_value(saved).expect("JSON");
    crate::app_settings::write(ctx, Map::from_iter([(KEY.to_string(), value)]))?;
    Ok(())
}

/// Loads a library track into a slot.
fn load(ctx: &Context, engine: &Engine, slot: u8, id: TrackId) -> Result<SamplerState> {
    let (info, path) = crate::decks::track_file(ctx, id)?;
    Ok(engine.sampler_load(
        slot,
        Some(SamplerRequest {
            track_id: Some(id),
            source: Source::File(path),
            bpm: info.bpm,
            duration_secs: info.duration_secs,
        }),
    )?)
}

/// Loads the saved slots into a newly started engine. Tracks that have gone
/// are skipped.
pub(crate) fn restore(ctx: &Context, engine: &Engine) {
    let saved: Saved = crate::app_settings::read(ctx)
        .ok()
        .and_then(|s| s.get(KEY).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    for s in &saved.slots {
        if load(ctx, engine, s.slot, s.track_id).is_ok() {
            let _ =
                engine.sampler_set(Some(s.slot), Some(s.mode), Some(s.gain), Some(s.sync), None);
        }
    }
    if saved.volume.is_some() {
        let _ = engine.sampler_set(None, None, None, None, saved.volume);
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplerLoadInput {
    /// 1–16.
    pub slot: u8,
    /// A library track for the slot.
    #[serde(default)]
    pub track_id: Option<TrackId>,
    /// A sampler playlist: its tracks fill the slots from `slot` on.
    #[serde(default)]
    pub playlist_id: Option<PlaylistId>,
}

pub struct SamplerLoad;

impl Command for SamplerLoad {
    const NAME: &'static str = "sampler_load";
    const DESCRIPTION: &'static str = "Loads a library track into a sampler slot (1–16), or a playlist's tracks into the slots from `slot` on (a sampler playlist); with neither, empties the slot. Slots keep their mode, gain and sync. Saved and loaded again at launch.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SamplerLoadInput;
    type Output = SamplerState;

    fn run(ctx: &mut Context, input: SamplerLoadInput) -> Result<SamplerState> {
        let ids = match (input.track_id, input.playlist_id) {
            (Some(_), Some(_)) => {
                return Err(Error::InvalidInput(
                    "give a track_id or a playlist_id, not both".into(),
                ));
            }
            (Some(id), None) => vec![id],
            (None, Some(playlist)) => ctx.library.playlist_tracks(playlist)?,
            (None, None) => vec![],
        };
        ctx.engine()?;
        let engine = ctx.running_engine().expect("started");
        let mut state = if ids.is_empty() {
            engine.sampler_load(input.slot, None)?
        } else {
            engine.sampler()
        };
        for (slot, id) in (input.slot..=tuneox_audio::SAMPLER_SLOTS as u8).zip(ids) {
            state = load(ctx, engine, slot, id)?;
        }
        save(ctx, &state)?;
        Ok(state)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SamplerAction {
    Play,
    Stop,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplerPlayInput {
    /// 1–16.
    pub slot: u8,
    pub action: SamplerAction,
}

pub struct SamplerPlay;

impl Command for SamplerPlay {
    const NAME: &'static str = "sampler_play";
    const DESCRIPTION: &'static str = "Plays a sampler slot from the top (again, if it's playing), or stops it. One-shot slots stop at their end; loop slots repeat until stopped.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SamplerPlayInput;
    type Output = SamplerState;

    fn run(ctx: &mut Context, input: SamplerPlayInput) -> Result<SamplerState> {
        let play = matches!(input.action, SamplerAction::Play);
        Ok(ctx.engine()?.sampler_play(input.slot, play)?)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplerSetInput {
    /// 1–16, for mode, gain and sync.
    #[serde(default)]
    pub slot: Option<u8>,
    /// one_shot or loop.
    #[serde(default)]
    pub mode: Option<SamplerMode>,
    /// 0–1.
    #[serde(default)]
    pub gain: Option<f32>,
    /// Play at the master tempo (by speed; needs the track's BPM).
    #[serde(default)]
    pub sync: Option<bool>,
    /// The whole sampler's volume, 0–1.
    #[serde(default)]
    pub volume: Option<f32>,
}

pub struct SamplerSet;

impl Command for SamplerSet {
    const NAME: &'static str = "sampler_set";
    const DESCRIPTION: &'static str = "Sets a sampler slot's mode (one_shot or loop), gain (0–1) and sync (to the master tempo, by speed), and/or the sampler volume (0–1). Settings left out don't change. Saved.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SamplerSetInput;
    type Output = SamplerState;

    fn run(ctx: &mut Context, input: SamplerSetInput) -> Result<SamplerState> {
        let state = ctx.engine()?.sampler_set(
            input.slot,
            input.mode,
            input.gain,
            input.sync,
            input.volume,
        )?;
        save(ctx, &state)?;
        Ok(state)
    }
}

pub struct SamplerStatus;

impl Command for SamplerStatus {
    const NAME: &'static str = "sampler_status";
    const DESCRIPTION: &'static str =
        "The sampler's loaded slots (track, BPM, mode, gain, sync, playing) and volume.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = SamplerState;

    fn run(ctx: &mut Context, _: NoInput) -> Result<SamplerState> {
        Ok(ctx.engine()?.sampler())
    }
}
