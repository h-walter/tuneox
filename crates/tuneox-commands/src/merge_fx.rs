//! Merge FX commands: a whole transition from one control (paid in rekordbox;
//! free here). Two units play the four preset slots, kept in `settings.json`.
//! See docs/specs/performance-extras.md.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use tuneox_audio::{
    BeatFx, BuildSound, DropSound, MergeAction, MergeFxPreset, MergeFxState, ReleaseFx,
};

use crate::{Command, Context, Effect, Error, NoInput, Result};

const KEY: &str = "mergeFxSlots";
const SLOTS: usize = 4;

/// TuneOx's own presets, and which one each slot starts with.
const FACTORY: [(&str, MergeFxPreset); 8] = [
    (
        "Noise Riser",
        p(
            BeatFx::Filter,
            1.0,
            BuildSound::Riser,
            ReleaseFx::EchoOut,
            1.0,
            DropSound::Impact,
        ),
    ),
    (
        "Echo Riser",
        p(
            BeatFx::Echo,
            0.5,
            BuildSound::Riser,
            ReleaseFx::EchoOut,
            2.0,
            DropSound::Impact,
        ),
    ),
    (
        "Uplift Brake",
        p(
            BeatFx::Flanger,
            2.0,
            BuildSound::Uplifter,
            ReleaseFx::VinylBrake,
            2.0,
            DropSound::Impact,
        ),
    ),
    (
        "Uplift Spin",
        p(
            BeatFx::Phaser,
            4.0,
            BuildSound::Uplifter,
            ReleaseFx::Backspin,
            1.0,
            DropSound::Impact,
        ),
    ),
    (
        "Siren Roll",
        p(
            BeatFx::Roll,
            0.5,
            BuildSound::Siren,
            ReleaseFx::EchoOut,
            1.0,
            DropSound::Impact,
        ),
    ),
    (
        "Siren Brake",
        p(
            BeatFx::Reverb,
            1.0,
            BuildSound::Siren,
            ReleaseFx::VinylBrake,
            4.0,
            DropSound::None,
        ),
    ),
    (
        "Reverb Wash",
        p(
            BeatFx::Reverb,
            1.0,
            BuildSound::None,
            ReleaseFx::EchoOut,
            4.0,
            DropSound::None,
        ),
    ),
    (
        "Trans Cut",
        p(
            BeatFx::Trans,
            0.25,
            BuildSound::Riser,
            ReleaseFx::Backspin,
            2.0,
            DropSound::Impact,
        ),
    ),
];
const SLOT_DEFAULTS: [usize; SLOTS] = [0, 2, 4, 6];

const fn p(
    build_fx: BeatFx,
    build_beats: f32,
    build_sound: BuildSound,
    release_fx: ReleaseFx,
    release_beats: f32,
    drop: DropSound,
) -> MergeFxPreset {
    MergeFxPreset {
        build_fx,
        build_beats,
        build_sound,
        release_fx,
        release_beats,
        drop,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MergeFxSlot {
    /// 1–4.
    pub slot: u8,
    pub name: String,
    pub preset: MergeFxPreset,
    /// Protected from changes until unlocked.
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct NamedPreset {
    pub name: String,
    pub preset: MergeFxPreset,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct MergeFxStatus {
    #[serde(flatten)]
    pub state: MergeFxState,
    pub slots: Vec<MergeFxSlot>,
    /// The built-in presets a slot can take or be reset to.
    pub factory: Vec<NamedPreset>,
}

fn default_slot(i: usize) -> MergeFxSlot {
    let (name, preset) = FACTORY[SLOT_DEFAULTS[i]];
    MergeFxSlot {
        slot: i as u8 + 1,
        name: name.into(),
        preset,
        locked: false,
    }
}

fn slots(ctx: &Context) -> Result<Vec<MergeFxSlot>> {
    let saved: Vec<MergeFxSlot> = crate::app_settings::read(ctx)?
        .remove(KEY)
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    Ok((0..SLOTS)
        .map(|i| {
            saved
                .iter()
                .find(|s| s.slot as usize == i + 1)
                .cloned()
                .unwrap_or_else(|| default_slot(i))
        })
        .collect())
}

fn status(ctx: &mut Context) -> Result<MergeFxStatus> {
    let slots = slots(ctx)?;
    Ok(MergeFxStatus {
        state: ctx.engine()?.merge_fx(),
        slots,
        factory: FACTORY
            .iter()
            .map(|(name, preset)| NamedPreset {
                name: (*name).into(),
                preset: *preset,
            })
            .collect(),
    })
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MergeFxAction {
    On,
    Off,
    Cancel,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeFxInput {
    /// 1 (deck 1 or 3) or 2 (deck 2 or 4).
    pub unit: u8,
    pub action: MergeFxAction,
}

pub struct MergeFx;

impl Command for MergeFx {
    const NAME: &'static str = "merge_fx";
    const DESCRIPTION: &'static str = "Plays a Merge FX transition on a unit's deck with its chosen slot's preset (merge_fx_set picks the deck, slot and knob). on: the build starts, an effect on the deck plus a rising sound, both driven by the knob; the deck must be playing. off: the preset's Release FX starts (on the next beat with quantize on), the deck stops at its end and the drop plays. cancel: back to dry, no release or drop. A hot cue pressed during the release saves the mix: the deck plays on and there's no drop. Free (paid in rekordbox).";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = MergeFxInput;
    type Output = MergeFxStatus;

    fn run(ctx: &mut Context, input: MergeFxInput) -> Result<MergeFxStatus> {
        let action = match input.action {
            MergeFxAction::On => {
                let unit = input.unit.clamp(1, 2) as usize - 1;
                let slot = ctx.engine()?.merge_fx().units[unit].slot;
                let preset = slots(ctx)?[slot as usize - 1].preset;
                MergeAction::On(preset)
            }
            MergeFxAction::Off => MergeAction::Off,
            MergeFxAction::Cancel => MergeAction::Cancel,
        };
        ctx.engine()?.merge_fx_action(input.unit, action)?;
        status(ctx)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeFxSetInput {
    /// 1 or 2, for deck, slot and knob.
    #[serde(default)]
    pub unit: Option<u8>,
    /// Unit 1: deck 1 or 3; unit 2: deck 2 or 4. Changes only while the unit is idle.
    #[serde(default)]
    pub deck: Option<u8>,
    /// The preset slot it plays, 1–4.
    #[serde(default)]
    pub slot: Option<u8>,
    /// 0–1: the build effect's level and the rising sound's intensity.
    #[serde(default)]
    pub knob: Option<f32>,
    /// Level of the build and drop sounds, 0–1 (both units).
    #[serde(default)]
    pub sample_volume: Option<f32>,
}

pub struct MergeFxSet;

impl Command for MergeFxSet {
    const NAME: &'static str = "merge_fx_set";
    const DESCRIPTION: &'static str = "Sets a Merge FX unit's deck (unit 1: 1 or 3; unit 2: 2 or 4), preset slot (1–4) and knob (0–1), or the build and drop sounds' level (sample_volume, 0–1). Left out, a setting doesn't change. The knob goes back to 0 at the drop or on cancel.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = MergeFxSetInput;
    type Output = MergeFxStatus;

    fn run(ctx: &mut Context, input: MergeFxSetInput) -> Result<MergeFxStatus> {
        ctx.engine()?.merge_fx_set(
            input.unit,
            input.deck,
            input.slot,
            input.knob,
            input.sample_volume,
        )?;
        status(ctx)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeFxSlotSetInput {
    /// 1–4.
    pub slot: u8,
    /// Take a built-in preset by name (see merge_fx_status's factory list).
    #[serde(default)]
    pub factory: Option<String>,
    /// Or set the parts directly.
    #[serde(default)]
    pub preset: Option<MergeFxPreset>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    /// Back to the slot's original preset.
    #[serde(default)]
    pub reset: bool,
}

pub struct MergeFxSlotSet;

impl Command for MergeFxSlotSet {
    const NAME: &'static str = "merge_fx_slot_set";
    const DESCRIPTION: &'static str = "Changes a Merge FX preset slot (1–4): a built-in preset by name (factory), its parts (preset: build_fx, build_beats, build_sound {kind: none|riser|uplifter|siren|sampler, slot}, release_fx, release_beats, drop {kind: none|impact|sampler, slot}), its name, its lock, or reset to the slot's original. A locked slot only takes unlocking. Saved in settings.json.";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = MergeFxSlotSetInput;
    type Output = MergeFxStatus;

    fn run(ctx: &mut Context, input: MergeFxSlotSetInput) -> Result<MergeFxStatus> {
        let i = match input.slot {
            1..=4 => input.slot as usize - 1,
            n => return Err(Error::InvalidInput(format!("slot must be 1–4, not {n}"))),
        };
        let mut all = slots(ctx)?;
        let slot = &mut all[i];
        // Unlocking comes before the changes, locking after them.
        let locked = input.locked.unwrap_or(slot.locked);
        let changes = input.reset
            || input.factory.is_some()
            || input.preset.is_some()
            || input.name.is_some();
        if changes && slot.locked && locked {
            return Err(Error::InvalidInput(format!(
                "slot {} is locked",
                input.slot
            )));
        }
        if input.reset {
            *slot = default_slot(i);
        }
        if let Some(name) = &input.factory {
            let (found, preset) = FACTORY
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name.trim()))
                .ok_or_else(|| {
                    Error::InvalidInput(format!("no built-in Merge FX called {name:?}"))
                })?;
            slot.name = (*found).into();
            slot.preset = *preset;
        }
        if let Some(preset) = input.preset {
            slot.preset = preset;
        }
        if let Some(name) = input
            .name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
        {
            slot.name = name;
        }
        slot.locked = locked;
        let value = serde_json::to_value(&all).expect("JSON");
        crate::app_settings::write(ctx, Map::from_iter([(KEY.to_string(), value)]))?;
        status(ctx)
    }
}

pub struct MergeFxStatusCommand;

impl Command for MergeFxStatusCommand {
    const NAME: &'static str = "merge_fx_status";
    const DESCRIPTION: &'static str = "The Merge FX units (deck, slot, knob, phase: idle, building, waiting for the beat or releasing; dropping while the drop sounds), the sound level, the four preset slots and the built-in presets.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = MergeFxStatus;

    fn run(ctx: &mut Context, _: NoInput) -> Result<MergeFxStatus> {
        status(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_start_from_the_factory_and_save_locks_and_resets() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(tuneox_library::Library::open(&db).unwrap(), Some(db))
            .with_engine(tuneox_audio::Engine::offline(48_000));
        let status = MergeFxStatusCommand::run(&mut ctx, NoInput {}).unwrap();
        assert_eq!(status.slots.len(), 4);
        assert_eq!(status.slots[1].name, "Uplift Brake");

        let set = |ctx: &mut Context, json: serde_json::Value| {
            MergeFxSlotSet::run(ctx, serde_json::from_value(json).unwrap())
        };
        set(
            &mut ctx,
            serde_json::json!({"slot": 2, "factory": "trans cut", "locked": true}),
        )
        .unwrap();
        let saved = slots(&ctx).unwrap();
        assert_eq!(
            (saved[1].name.as_str(), saved[1].locked),
            ("Trans Cut", true)
        );
        assert!(
            set(&mut ctx, serde_json::json!({"slot": 2, "reset": true})).is_err(),
            "locked"
        );
        assert!(set(&mut ctx, serde_json::json!({"slot": 1, "factory": "nope"})).is_err());
        set(
            &mut ctx,
            serde_json::json!({"slot": 2, "locked": false, "reset": true}),
        )
        .unwrap();
        assert_eq!(slots(&ctx).unwrap()[1], default_slot(1));
    }
}
