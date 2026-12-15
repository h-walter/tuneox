//! The sampler's commands. Which track is in each slot, and its settings,
//! are kept in settings.json (`sampler`) and loaded again when the player
//! starts.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use tuneox_audio::{Engine, SamplerMode, SamplerRequest, SamplerState, SlotEdit, Source};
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
    #[serde(default)]
    quantize: bool,
    #[serde(default)]
    key_lock: bool,
}

impl SavedSlot {
    fn edit(&self) -> SlotEdit {
        SlotEdit {
            mode: Some(self.mode),
            gain: Some(self.gain),
            sync: Some(self.sync),
            quantize: Some(self.quantize),
            key_lock: Some(self.key_lock),
        }
    }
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
                    quantize: s.settings.quantize,
                    key_lock: s.settings.key_lock,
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
            let _ = engine.sampler_set(Some(s.slot), s.edit(), None);
        }
    }
    if saved.volume.is_some() {
        let _ = engine.sampler_set(None, SlotEdit::default(), saved.volume);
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
    /// Start on the master deck's next beat (at the quantize value).
    #[serde(default)]
    pub quantize: Option<bool>,
    /// Keep the pitch when sync changes the tempo.
    #[serde(default)]
    pub key_lock: Option<bool>,
    /// The whole sampler's volume, 0–1.
    #[serde(default)]
    pub volume: Option<f32>,
}

pub struct SamplerSet;

impl Command for SamplerSet {
    const NAME: &'static str = "sampler_set";
    const DESCRIPTION: &'static str = "Sets a sampler slot's mode (one_shot or loop), gain (0–1), sync (to the master tempo, by speed), quantize (start on the master deck's next beat) and key lock (keep the pitch when synced), and/or the sampler volume (0–1). Settings left out don't change. Saved.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SamplerSetInput;
    type Output = SamplerState;

    fn run(ctx: &mut Context, input: SamplerSetInput) -> Result<SamplerState> {
        let edit = SlotEdit {
            mode: input.mode,
            gain: input.gain,
            sync: input.sync,
            quantize: input.quantize,
            key_lock: input.key_lock,
        };
        let state = ctx.engine()?.sampler_set(input.slot, edit, input.volume)?;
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

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplerImportRekordboxInput {
    /// rekordbox's SamplerSettings1.xml; default the one in its settings
    /// folder.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SamplerImportRekordboxOutput {
    /// Pads loaded from rekordbox's first bank.
    pub loaded: usize,
    /// Samples rekordbox has on a pad that aren't in the library.
    pub not_in_library: Vec<String>,
    /// Pads in rekordbox's banks 2–4, which TuneOx's 16 slots don't hold.
    pub other_banks: usize,
    pub sampler: SamplerState,
}

pub struct SamplerImportRekordbox;

impl Command for SamplerImportRekordbox {
    const NAME: &'static str = "sampler_import_rekordbox";
    const DESCRIPTION: &'static str = "Loads rekordbox's sampler pads (its first bank of 16, from SamplerSettings1.xml) into TuneOx's slots 1–16, with their loop, sync, key lock (rekordbox's master tempo), gain and rekordbox's quantize switch. Samples must be in the library (import from rekordbox first). Slots rekordbox leaves empty keep what they have. Saved.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = SamplerImportRekordboxInput;
    type Output = SamplerImportRekordboxOutput;

    fn run(
        ctx: &mut Context,
        input: SamplerImportRekordboxInput,
    ) -> Result<SamplerImportRekordboxOutput> {
        let path = match input.path {
            Some(p) => std::path::PathBuf::from(p),
            None => dirs::config_dir()
                .map(|d| d.join("Pioneer/rekordbox6/SamplerSettings1.xml"))
                .ok_or_else(|| Error::InvalidInput("no rekordbox settings folder here".into()))?,
        };
        let xml = std::fs::read_to_string(&path)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))?;
        let rb = tuneox_pioneer::sampler::read(&xml).map_err(Error::InvalidInput)?;
        ctx.engine()?;
        let engine = ctx.running_engine().expect("started");
        let mut out = SamplerImportRekordboxOutput {
            loaded: 0,
            not_in_library: vec![],
            other_banks: rb.pads.iter().filter(|p| p.idx >= 16).count(),
            sampler: engine.sampler(),
        };
        for pad in rb.pads.iter().filter(|p| p.idx < 16) {
            let Some(id) = ctx.library.track_by_path(&pad.path)? else {
                out.not_in_library.push(pad.path.clone());
                continue;
            };
            let slot = pad.idx as u8 + 1;
            load(ctx, engine, slot, id)?;
            // ponytail: rekordbox's gain is read as 50 = full; its real scale
            // isn't known (every pad seen was at 50).
            let edit = SlotEdit {
                mode: Some(if pad.looped {
                    SamplerMode::Loop
                } else {
                    SamplerMode::OneShot
                }),
                gain: Some((pad.gain / 50.0).clamp(0.0, 1.0)),
                sync: Some(pad.sync),
                quantize: Some(rb.quantize),
                key_lock: Some(pad.key_lock),
            };
            engine.sampler_set(Some(slot), edit, None)?;
            out.loaded += 1;
        }
        out.sampler = engine.sampler();
        save(ctx, &out.sampler)?;
        Ok(out)
    }
}
