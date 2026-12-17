//! GROOVE CIRCUIT: per deck, eight drum loop slots (banks A and B) that play
//! locked to the deck's bars. SINGLE swaps the track's drums for one loop,
//! MULTI layers them. Loops come from library tracks or are captured from a
//! deck (its drums stem or the whole mix) into WAV files. Presets keep all
//! eight slots. See docs/specs/performance-extras.md Part 3.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tuneox_audio::{BeatFx, DrumMode, DrumRequest, DrumSource, GrooveStatus, Source};
use tuneox_core::TrackId;

use crate::{ButtonAction, Command, Context, Effect, Error, NoInput, Result};

const PRESETS_KEY: &str = "drumPresets";

fn status(ctx: &mut Context, deck: u8) -> Result<GrooveStatus> {
    Ok(ctx.engine()?.groove(deck)?)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumDeckInput {
    /// 1–4.
    pub deck: u8,
}

pub struct DrumStatus;

impl Command for DrumStatus {
    const NAME: &'static str = "drum_status";
    const DESCRIPTION: &'static str = "A deck's GROOVE CIRCUIT: the mode (single: one loop replaces the track's drums stem; multi: loops add), the drum swap gain, the roll and drum FX held, and slots 1–8 (A1–A4, B1–B4) with what's loaded, their gain and whether they play.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = DrumDeckInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumDeckInput) -> Result<GrooveStatus> {
        status(ctx, input.deck)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumSlotLoadInput {
    /// 1–4.
    pub deck: u8,
    /// 1–8: A1–A4, B1–B4.
    pub slot: u8,
    /// A library track: the loop starts on its first downbeat.
    #[serde(default)]
    pub track_id: Option<TrackId>,
    /// An audio file instead, e.g. a captured loop; needs `bpm`.
    #[serde(default)]
    pub path: Option<String>,
    /// The file's tempo.
    #[serde(default)]
    pub bpm: Option<f64>,
    /// Seconds into the file where the loop starts (default 0).
    #[serde(default)]
    pub first_beat: Option<f64>,
    /// The loop's length, 1–32 beats (default 32 for a track, 16 for a file).
    #[serde(default)]
    pub beats: Option<f64>,
}

pub struct DrumSlotLoad;

impl Command for DrumSlotLoad {
    const NAME: &'static str = "drum_slot_load";
    const DESCRIPTION: &'static str = "Loads a drum loop into a deck's GROOVE CIRCUIT slot (1–8: A1–A4, B1–B4): a library track (up to 32 beats from its first downbeat, by its beat grid) or an audio file with its bpm (e.g. one drum_capture made). With neither, empties the slot. A playing slot can't be replaced.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DrumSlotLoadInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumSlotLoadInput) -> Result<GrooveStatus> {
        let request = match (input.track_id, input.path) {
            (Some(_), Some(_)) => {
                return Err(Error::InvalidInput(
                    "give a track_id or a path, not both".into(),
                ));
            }
            (None, None) => None,
            (Some(id), None) => {
                let (info, path) = crate::decks::track_file(ctx, id)?;
                let grid = ctx.library.beat_grid(id)?.unwrap_or_default();
                let downbeat =
                    grid.beats
                        .iter()
                        .find(|b| b.bar_position == 1)
                        .ok_or_else(|| {
                            Error::InvalidInput(format!(
                                "\"{}\" has no beat grid; analyze it first",
                                info.title
                            ))
                        })?;
                Some(DrumRequest {
                    track_id: Some(id),
                    source: Source::File(path),
                    bpm: downbeat.bpm_centi as f64 / 100.0,
                    first_beat: downbeat.time_us as f64 / 1e6,
                    beats: input.beats.unwrap_or(32.0),
                    label: info.title,
                })
            }
            (None, Some(path)) => {
                let path = PathBuf::from(path);
                if !path.is_file() {
                    return Err(Error::NotFound(path.display().to_string()));
                }
                let bpm = input
                    .bpm
                    .ok_or_else(|| Error::InvalidInput("a file needs its bpm".into()))?;
                Some(DrumRequest {
                    track_id: None,
                    label: path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    source: Source::File(path),
                    bpm,
                    first_beat: input.first_beat.unwrap_or(0.0),
                    beats: input.beats.unwrap_or(16.0),
                })
            }
        };
        Ok(ctx.engine()?.groove_load(input.deck, input.slot, request)?)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSource {
    /// The deck's drums stem (needs separated stems).
    #[default]
    Drums,
    /// The whole track.
    Mix,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumCaptureInput {
    /// 1–4.
    pub deck: u8,
    /// The slot (1–8) the loop goes into.
    pub slot: u8,
    /// 4, 8, 16 or 32.
    pub beats: u8,
    #[serde(default)]
    pub source: CaptureSource,
}

pub struct DrumCapture;

impl Command for DrumCapture {
    const NAME: &'static str = "drum_capture";
    const DESCRIPTION: &'static str = "Captures 4, 8, 16 or 32 beats from the bar a deck is playing (its drums stem, or the whole mix) as a WAV in the music folder's \"Drum Loops\", and loads it into a GROOVE CIRCUIT slot (1–8) of that deck.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = DrumCaptureInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumCaptureInput) -> Result<GrooveStatus> {
        if ![4, 8, 16, 32].contains(&input.beats) {
            return Err(Error::InvalidInput(format!(
                "capture 4, 8, 16 or 32 beats, not {}",
                input.beats
            )));
        }
        let drums = matches!(input.source, CaptureSource::Drums);
        let engine = ctx.engine()?;
        let (rate, samples, bpm) =
            engine.groove_capture(input.deck, input.beats as usize, drums)?;
        let deck = engine.deck(input.deck)?;
        let title = deck
            .track_id
            .and_then(|id| ctx.library.track(id).ok().flatten())
            .map(|t| t.info.title)
            .unwrap_or_else(|| "Deck".into());
        let folder = ctx
            .music_folder
            .clone()
            .unwrap_or_else(std::env::temp_dir)
            .join("Drum Loops");
        std::fs::create_dir_all(&folder)?;
        let safe: String = title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == ' ' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let mut path = folder.join(format!("{} {} beats.wav", safe.trim(), input.beats));
        for n in 2.. {
            if !path.exists() {
                break;
            }
            path = folder.join(format!("{} {} beats {n}.wav", safe.trim(), input.beats));
        }
        std::fs::write(&path, wav(rate, &samples))?;
        let label = format!("{title} · {}", input.beats);
        Ok(ctx.engine()?.groove_load(
            input.deck,
            input.slot,
            Some(DrumRequest {
                track_id: None,
                source: Source::File(path),
                bpm,
                first_beat: 0.0,
                beats: input.beats as f64,
                label,
            }),
        )?)
    }
}

/// 16-bit stereo PCM WAV from interleaved samples.
fn wav(rate: u32, samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SwapAction {
    Play,
    Stop,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumSwapInput {
    /// 1–4.
    pub deck: u8,
    /// 1–8: A1–A4, B1–B4.
    pub slot: u8,
    pub action: SwapAction,
}

pub struct DrumSwap;

impl Command for DrumSwap {
    const NAME: &'static str = "drum_swap";
    const DESCRIPTION: &'static str = "Plays a GROOVE CIRCUIT slot (1–8) locked to the deck's bars, or stops it. In single mode it replaces the track's drums stem and stops the other slots; in multi it adds (A and B of the same number don't play together). The deck must be playing with a beat grid; slots stop when it pauses or reverses.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DrumSwapInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumSwapInput) -> Result<GrooveStatus> {
        let play = matches!(input.action, SwapAction::Play);
        Ok(ctx.engine()?.groove_play(input.deck, input.slot, play)?)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumSetInput {
    /// 1–4.
    pub deck: u8,
    /// Switching stops the slots.
    #[serde(default)]
    pub mode: Option<DrumMode>,
    /// DRUM SWAP GAIN, 0–1: the level of all slots.
    #[serde(default)]
    pub gain: Option<f32>,
    /// A slot (1–8) whose gain `slot_gain` sets.
    #[serde(default)]
    pub slot: Option<u8>,
    /// 0–1.
    #[serde(default)]
    pub slot_gain: Option<f32>,
}

pub struct DrumSet;

impl Command for DrumSet {
    const NAME: &'static str = "drum_set";
    const DESCRIPTION: &'static str = "Sets a deck's GROOVE CIRCUIT mode (single or multi; switching stops the slots), its drum swap gain, and/or one slot's gain (slot + slot_gain, 0–1).";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DrumSetInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumSetInput) -> Result<GrooveStatus> {
        let slot_gain = match (input.slot, input.slot_gain) {
            (Some(s), Some(g)) => Some((s, g)),
            (None, None) => None,
            _ => {
                return Err(Error::InvalidInput(
                    "give slot and slot_gain together".into(),
                ));
            }
        };
        Ok(ctx
            .engine()?
            .groove_set(input.deck, input.mode, input.gain, slot_gain)?)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DrumFxKind {
    /// Repeats the last `beats` of the loops.
    Roll,
    /// A Beat FX (`fx`) on the loops.
    Fx,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumFxInput {
    /// 1–4.
    pub deck: u8,
    pub kind: DrumFxKind,
    /// For kind fx (default echo).
    #[serde(default)]
    pub fx: Option<BeatFx>,
    /// Roll: 1/32–4. FX: the effect's beats.
    pub beats: f64,
    pub action: ButtonAction,
}

pub struct DrumFx;

impl Command for DrumFx {
    const NAME: &'static str = "drum_fx";
    const DESCRIPTION: &'static str = "DRUM ROLL and DRUM FX for a deck's GROOVE CIRCUIT, on while held (press, then release): roll repeats `beats` of the playing loops; fx puts a Beat FX on the loops only.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DrumFxInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumFxInput) -> Result<GrooveStatus> {
        let on = matches!(input.action, ButtonAction::Press);
        let engine = ctx.engine()?;
        Ok(match input.kind {
            DrumFxKind::Roll => engine.groove_roll(input.deck, on.then_some(input.beats))?,
            DrumFxKind::Fx => engine.groove_fx(
                input.deck,
                input.fx.unwrap_or(BeatFx::Echo),
                input.beats as f32,
                on,
            )?,
        })
    }
}

// Presets ------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DrumPresetSlot {
    pub source: DrumSource,
    pub gain: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DrumPreset {
    pub name: String,
    /// Slots 1–8; null when empty.
    pub slots: Vec<Option<DrumPresetSlot>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DrumPresets {
    pub presets: Vec<DrumPreset>,
}

fn presets(ctx: &Context) -> Vec<DrumPreset> {
    crate::app_settings::read(ctx)
        .ok()
        .and_then(|mut m| m.remove(PRESETS_KEY))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn save_presets(ctx: &Context, list: &[DrumPreset]) -> Result<DrumPresets> {
    let value: Value = serde_json::to_value(list).expect("JSON");
    crate::app_settings::write(ctx, Map::from_iter([(PRESETS_KEY.to_string(), value)]))?;
    Ok(DrumPresets {
        presets: list.to_vec(),
    })
}

pub struct DrumPresetList;

impl Command for DrumPresetList {
    const NAME: &'static str = "drum_preset_list";
    const DESCRIPTION: &'static str = "The saved GROOVE CIRCUIT presets: each keeps all eight slots' loops and gains, and loads on any deck.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = DrumPresets;

    fn run(ctx: &mut Context, _: NoInput) -> Result<DrumPresets> {
        Ok(DrumPresets {
            presets: presets(ctx),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrumPresetInput {
    /// 1–4 (not needed to delete).
    #[serde(default)]
    pub deck: Option<u8>,
    pub name: String,
}

fn need_deck(input: &DrumPresetInput) -> Result<u8> {
    input
        .deck
        .ok_or_else(|| Error::InvalidInput("give a deck".into()))
}

pub struct DrumPresetSave;

impl Command for DrumPresetSave {
    const NAME: &'static str = "drum_preset_save";
    const DESCRIPTION: &'static str = "Saves a deck's eight GROOVE CIRCUIT slots (their loops and gains) as a preset under `name`, replacing one of the same name.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = DrumPresetInput;
    type Output = DrumPresets;

    fn run(ctx: &mut Context, input: DrumPresetInput) -> Result<DrumPresets> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(Error::InvalidInput("give the preset a name".into()));
        }
        let g = status(ctx, need_deck(&input)?)?;
        let slots = g
            .sources
            .into_iter()
            .zip(g.state.slots)
            .map(|(source, s)| {
                source.map(|source| DrumPresetSlot {
                    source,
                    gain: s.gain,
                })
            })
            .collect();
        let mut list = presets(ctx);
        list.retain(|p| p.name != name);
        list.push(DrumPreset { name, slots });
        save_presets(ctx, &list)
    }
}

pub struct DrumPresetLoad;

impl Command for DrumPresetLoad {
    const NAME: &'static str = "drum_preset_load";
    const DESCRIPTION: &'static str = "Loads a GROOVE CIRCUIT preset into a deck's eight slots, stopping them first. Slots whose loop has gone stay empty.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DrumPresetInput;
    type Output = GrooveStatus;

    fn run(ctx: &mut Context, input: DrumPresetInput) -> Result<GrooveStatus> {
        let deck = need_deck(&input)?;
        let preset = presets(ctx)
            .into_iter()
            .find(|p| p.name == input.name)
            .ok_or_else(|| Error::NotFound(format!("drum preset \"{}\"", input.name)))?;
        let engine = ctx.engine()?;
        for slot in 1..=tuneox_audio::DRUM_SLOTS as u8 {
            engine.groove_play(deck, slot, false)?;
        }
        for (i, saved) in preset
            .slots
            .iter()
            .enumerate()
            .take(tuneox_audio::DRUM_SLOTS)
        {
            let slot = i as u8 + 1;
            let request = saved.as_ref().and_then(|s| {
                let path = PathBuf::from(s.source.path.as_ref()?);
                path.is_file().then(|| DrumRequest {
                    track_id: s.source.track_id,
                    source: Source::File(path),
                    bpm: s.source.bpm,
                    first_beat: s.source.first_beat,
                    beats: s.source.beats,
                    label: s.source.label.clone(),
                })
            });
            engine.groove_load(deck, slot, request)?;
            if let Some(s) = saved {
                engine.groove_set(deck, None, None, Some((slot, s.gain)))?;
            }
        }
        Ok(engine.groove(deck)?)
    }
}

pub struct DrumPresetDelete;

impl Command for DrumPresetDelete {
    const NAME: &'static str = "drum_preset_delete";
    const DESCRIPTION: &'static str =
        "Deletes a saved GROOVE CIRCUIT preset by name. The loop files stay.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DrumPresetInput;
    type Output = DrumPresets;

    fn run(ctx: &mut Context, input: DrumPresetInput) -> Result<DrumPresets> {
        let mut list = presets(ctx);
        let before = list.len();
        list.retain(|p| p.name != input.name);
        if list.len() == before {
            return Err(Error::NotFound(format!("drum preset \"{}\"", input.name)));
        }
        save_presets(ctx, &list)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::run_json;

    use super::*;

    fn ctx() -> (tempfile::TempDir, Context) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(tuneox_library::Library::open(&db).unwrap(), Some(db))
            .with_engine(tuneox_audio::Engine::offline(48_000));
        ctx.music_folder = Some(dir.path().join("Music"));
        (dir, ctx)
    }

    #[test]
    fn loops_load_from_files_and_presets_bring_them_back() {
        let (dir, mut ctx) = ctx();
        // Two seconds of a tone: 4 beats at 120.
        let samples: Vec<f32> = (0..96_000)
            .flat_map(|i| [(i as f32 * 0.05).sin() * 0.3; 2])
            .collect();
        let file = dir.path().join("loop.wav");
        std::fs::write(&file, wav(48_000, &samples)).unwrap();
        let path = file.display().to_string();

        let err = run_json(
            &mut ctx,
            "drum_slot_load",
            json!({ "deck": 1, "slot": 1, "path": path }),
        );
        assert!(err.is_err(), "a file needs its bpm");
        let out = run_json(
            &mut ctx,
            "drum_slot_load",
            json!({ "deck": 1, "slot": 6, "path": path, "bpm": 120.0, "beats": 4 }),
        )
        .unwrap();
        assert_eq!(out["slots"][5]["loaded"], true);
        assert_eq!(out["sources"][5]["label"], "loop");
        run_json(
            &mut ctx,
            "drum_set",
            json!({ "deck": 1, "mode": "multi", "slot": 6, "slot_gain": 0.5 }),
        )
        .unwrap();
        assert!(
            run_json(
                &mut ctx,
                "drum_swap",
                json!({ "deck": 1, "slot": 6, "action": "play" })
            )
            .is_err(),
            "no track on the deck"
        );

        run_json(
            &mut ctx,
            "drum_preset_save",
            json!({ "deck": 1, "name": "Breaks" }),
        )
        .unwrap();
        let out = run_json(
            &mut ctx,
            "drum_preset_load",
            json!({ "deck": 3, "name": "Breaks" }),
        )
        .unwrap();
        assert_eq!(out["slots"][5]["loaded"], true);
        assert_eq!(out["slots"][5]["gain"], 0.5);
        assert_eq!(out["slots"][0]["loaded"], false);
        let list = run_json(&mut ctx, "drum_preset_list", json!({})).unwrap();
        assert_eq!(list["presets"][0]["name"], "Breaks");
        run_json(&mut ctx, "drum_preset_delete", json!({ "name": "Breaks" })).unwrap();
        assert!(
            run_json(
                &mut ctx,
                "drum_preset_load",
                json!({ "deck": 1, "name": "Breaks" })
            )
            .is_err()
        );
    }
}
