//! Performance pads: 16 pads per deck whose meaning depends on the pad mode
//! (hot cue, PAD FX, beat jump, beat loop, sampler, keyboard, key shift,
//! slicer, sequence call, stems), plus eight user modes where any pad does
//! anything. A pad is data (`PadAction`) that `pad_press` runs through the
//! same commands the UI, MIDI and CLI use. The pad editor needs no
//! controller here (it does in rekordbox). See docs/specs/performance-extras.md.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tuneox_audio::{BeatFx, ColorFx};

use crate::{ButtonAction, Command, Context, Effect, Error, NoInput, Result, run_json};

const PADS: usize = 16;
const MODES_KEY: &str = "padModes";
const FX_KEY: &str = "padFx";
const USER_MODES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    Up,
    Down,
    Sync,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stem {
    Vocals,
    Drums,
    Bass,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransportAction {
    PlayPause,
    Cue,
    Slip,
    Reverse,
    TempoReset,
}

/// What one pad does.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum PadAction {
    #[default]
    Empty,
    /// Hot cue 1–16 (A–P); 0 is the KEYBOARD mode's chosen cue. With a
    /// key, the deck is transposed by that many semitones first.
    HotCue {
        slot: u8,
        #[serde(default)]
        key: Option<i8>,
    },
    /// The deck's PAD FX `pad` (1–16) in `bank` (1–2): on while held.
    PadFx {
        bank: u8,
        pad: u8,
    },
    /// Jump by `beats` (negative: back).
    BeatJump {
        beats: f64,
    },
    /// An auto loop of `beats` from here; again to leave it.
    BeatLoop {
        beats: f64,
    },
    /// A slip loop of `beats` while held.
    Roll {
        beats: f64,
    },
    /// Plays sampler slot 1–16.
    Sampler {
        slot: u8,
    },
    /// Sets the key shift, −12…12.
    KeyShift {
        semitones: i8,
    },
    Key {
        action: KeyAction,
    },
    /// Plays the `pattern`-th saved sequencer pattern (1–8, in list order).
    SequenceCall {
        pattern: u8,
    },
    /// SLICER slice 1–8 while held.
    Slice {
        slice: u8,
    },
    /// Turns a stem off and on; solo plays only it (again: all of them).
    Stem {
        stem: Stem,
        #[serde(default)]
        solo: bool,
    },
    Transport {
        action: TransportAction,
    },
}

/// An effect a PAD FX pad plays on its deck.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "group")]
pub enum PadFxDef {
    /// The deck's own Beat FX.
    Beat {
        fx: BeatFx,
        beats: f32,
        level: f32,
        #[serde(default)]
        hold: bool,
    },
    /// The channel's Colour FX at `knob` (−1…1).
    Color {
        fx: ColorFx,
        knob: f32,
        #[serde(default)]
        hold: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PadMode {
    /// hot_cue, pad_fx1, pad_fx2, beat_jump, beat_loop, sampler, keyboard,
    /// key_shift, slicer, sequence_call, stems, or user1–user8.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub builtin: bool,
    pub pads: Vec<PadAction>,
}

fn pads(f: impl Fn(usize) -> PadAction) -> Vec<PadAction> {
    (0..PADS).map(f).collect()
}

fn of(list: &[PadAction]) -> Vec<PadAction> {
    pads(|i| list.get(i).copied().unwrap_or_default())
}

const BUILTIN: [(&str, &str); 11] = [
    ("hot_cue", "HOT CUE"),
    ("pad_fx1", "PAD FX 1"),
    ("pad_fx2", "PAD FX 2"),
    ("beat_jump", "BEAT JUMP"),
    ("beat_loop", "BEAT LOOP"),
    ("sampler", "SAMPLER"),
    ("keyboard", "KEYBOARD"),
    ("key_shift", "KEY SHIFT"),
    ("slicer", "SLICER"),
    ("sequence_call", "SEQ. CALL"),
    ("stems", "STEMS"),
];

fn builtin(id: &str) -> Option<Vec<PadAction>> {
    use PadAction::*;
    let p = |i: usize| i as u8 + 1;
    Some(match id {
        "hot_cue" => pads(|i| HotCue {
            slot: p(i),
            key: None,
        }),
        "pad_fx1" => pads(|i| PadFx { bank: 1, pad: p(i) }),
        "pad_fx2" => pads(|i| PadFx { bank: 2, pad: p(i) }),
        "beat_jump" => pads(|i| {
            let beats = 2f64.powi(i as i32 / 2);
            BeatJump {
                beats: if i % 2 == 0 { -beats } else { beats },
            }
        }),
        "beat_loop" => pads(|i| BeatLoop {
            beats: 2f64.powi(i as i32 - 6),
        }),
        "sampler" => pads(|i| Sampler { slot: p(i) }),
        // Top row up from the key, bottom row down to it.
        "keyboard" => pads(|i| HotCue {
            slot: 0,
            key: Some(if i < 8 { i as i8 } else { i as i8 - 16 }),
        }),
        "key_shift" => {
            let mut list = vec![
                Key {
                    action: KeyAction::Down,
                },
                Key {
                    action: KeyAction::Up,
                },
                Key {
                    action: KeyAction::Sync,
                },
                Key {
                    action: KeyAction::Reset,
                },
            ];
            list.extend(
                (-6..=6)
                    .filter(|s| *s != 0)
                    .map(|semitones| KeyShift { semitones }),
            );
            of(&list)
        }
        "slicer" => pads(|i| if i < 8 { Slice { slice: p(i) } } else { Empty }),
        "sequence_call" => pads(|i| {
            if i < 8 {
                SequenceCall { pattern: p(i) }
            } else {
                Empty
            }
        }),
        "stems" => {
            let stems = [
                self::Stem::Vocals,
                self::Stem::Drums,
                self::Stem::Bass,
                self::Stem::Other,
            ];
            pads(|i| match i {
                0..4 => PadAction::Stem {
                    stem: stems[i],
                    solo: false,
                },
                4..8 => PadAction::Stem {
                    stem: stems[i - 4],
                    solo: true,
                },
                _ => Empty,
            })
        }
        _ => return None,
    })
}

fn default_fx(bank: usize) -> Vec<PadFxDef> {
    use PadFxDef::*;
    let beat = |fx, beats, level| Beat {
        fx,
        beats,
        level,
        hold: false,
    };
    let color = |fx, knob| Color {
        fx,
        knob,
        hold: false,
    };
    if bank == 0 {
        vec![
            beat(BeatFx::Echo, 0.25, 0.6),
            beat(BeatFx::Echo, 0.5, 0.6),
            beat(BeatFx::Echo, 0.75, 0.6),
            beat(BeatFx::Echo, 1.0, 0.6),
            beat(BeatFx::Delay, 0.5, 0.5),
            beat(BeatFx::Delay, 1.0, 0.5),
            beat(BeatFx::Reverb, 1.0, 0.6),
            beat(BeatFx::Reverb, 1.0, 1.0),
            beat(BeatFx::Roll, 0.125, 1.0),
            beat(BeatFx::Roll, 0.25, 1.0),
            beat(BeatFx::Roll, 0.5, 1.0),
            beat(BeatFx::Roll, 1.0, 1.0),
            beat(BeatFx::Trans, 0.25, 1.0),
            beat(BeatFx::Trans, 0.5, 1.0),
            beat(BeatFx::Flanger, 2.0, 0.7),
            beat(BeatFx::Phaser, 4.0, 0.7),
        ]
    } else {
        vec![
            color(ColorFx::Filter, -0.4),
            color(ColorFx::Filter, -0.7),
            color(ColorFx::Filter, 0.4),
            color(ColorFx::Filter, 0.7),
            color(ColorFx::Space, 0.5),
            color(ColorFx::Space, 0.9),
            color(ColorFx::DubEcho, -0.6),
            color(ColorFx::DubEcho, 0.6),
            color(ColorFx::Noise, 0.5),
            color(ColorFx::Noise, -0.5),
            color(ColorFx::Crush, 0.4),
            color(ColorFx::Crush, 0.8),
            beat(BeatFx::Filter, 2.0, 0.8),
            beat(BeatFx::Filter, 4.0, 0.8),
            beat(BeatFx::Delay, 0.75, 0.5),
            beat(BeatFx::Echo, 2.0, 0.7),
        ]
    }
}

fn setting<T: for<'de> Deserialize<'de>>(ctx: &Context, key: &str) -> Result<Option<T>> {
    Ok(crate::app_settings::read(ctx)?
        .remove(key)
        .and_then(|v| serde_json::from_value(v).ok()))
}

fn save(ctx: &Context, key: &str, value: impl Serialize) -> Result<()> {
    let value = serde_json::to_value(value).expect("JSON");
    crate::app_settings::write(ctx, Map::from_iter([(key.to_string(), value)]))?;
    Ok(())
}

fn user_modes(ctx: &Context) -> Result<Vec<PadMode>> {
    let saved: Vec<PadMode> = setting(ctx, MODES_KEY)?.unwrap_or_default();
    Ok((1..=USER_MODES)
        .map(|n| {
            let id = format!("user{n}");
            saved.iter().find(|m| m.id == id).cloned().map_or_else(
                || PadMode {
                    id: id.clone(),
                    name: format!("USER {n}"),
                    builtin: false,
                    pads: of(&[]),
                },
                |m| PadMode {
                    pads: of(&m.pads),
                    builtin: false,
                    ..m
                },
            )
        })
        .collect())
}

fn all_modes(ctx: &Context) -> Result<Vec<PadMode>> {
    let mut modes: Vec<PadMode> = BUILTIN
        .iter()
        .map(|(id, name)| PadMode {
            id: (*id).into(),
            name: (*name).into(),
            builtin: true,
            pads: builtin(id).expect("built in"),
        })
        .collect();
    modes.extend(user_modes(ctx)?);
    Ok(modes)
}

/// PAD FX for decks 1–4, two banks of 16 each.
type Banks = Vec<[Vec<PadFxDef>; 2]>;

fn banks(ctx: &Context) -> Result<Banks> {
    let saved: Banks = setting(ctx, FX_KEY)?.unwrap_or_default();
    Ok((0..4)
        .map(|d| {
            std::array::from_fn(|b| {
                saved
                    .get(d)
                    .map(|banks| banks[b].clone())
                    .filter(|bank| bank.len() == PADS)
                    .unwrap_or_else(|| default_fx(b))
            })
        })
        .collect())
}

fn check(n: u8, max: u8, what: &str) -> Result<usize> {
    if (1..=max).contains(&n) {
        Ok(n as usize - 1)
    } else {
        Err(Error::InvalidInput(format!(
            "{what} must be 1–{max}, not {n}"
        )))
    }
}

// Commands ---------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PadPressInput {
    /// 1–4.
    pub deck: u8,
    /// A mode id from pad_modes, e.g. hot_cue, pad_fx1, slicer, user3.
    pub mode: String,
    /// 1–16.
    pub pad: u8,
    pub action: ButtonAction,
    /// KEYBOARD's hot cue, 1–16 (default 1, A).
    #[serde(default)]
    pub keyboard_cue: Option<u8>,
    /// SLICER's window in beats, 2–64 (default 8).
    #[serde(default)]
    pub slicer_beats: Option<f64>,
}

pub struct PadPress;

impl Command for PadPress {
    const NAME: &'static str = "pad_press";
    const DESCRIPTION: &'static str = "Presses or releases performance pad 1–16 of a deck in a pad mode (see pad_modes): runs that pad's action, e.g. a hot cue (held: gated by the hot cue settings), a PAD FX on while held, a beat jump or loop, a sampler slot, a hot cue transposed (keyboard), a key shift, a slicer slice while held, a saved sequence, a stem on/off. Returns what the action's command returned (null for an empty pad). Free (rekordbox's pad editor needs a supported controller).";
    const EFFECT: Effect = Effect::Edit;
    const PLAYER: bool = true;
    type Input = PadPressInput;
    type Output = Value;

    fn run(ctx: &mut Context, input: PadPressInput) -> Result<Value> {
        let pad = check(input.pad, PADS as u8, "pad")?;
        let mode = all_modes(ctx)?
            .into_iter()
            .find(|m| m.id == input.mode)
            .ok_or_else(|| Error::InvalidInput(format!("no pad mode {:?}", input.mode)))?;
        press(ctx, &input, mode.pads[pad])
    }
}

fn press(ctx: &mut Context, input: &PadPressInput, action: PadAction) -> Result<Value> {
    use PadAction::*;
    let deck = input.deck;
    let down = matches!(input.action, ButtonAction::Press);
    let edge = if down { "press" } else { "release" };
    match action {
        Empty => Ok(Value::Null),
        HotCue { slot, key } => {
            let slot = if slot == 0 {
                input.keyboard_cue.unwrap_or(1)
            } else {
                slot
            };
            let slot = check(slot, 16, "hot cue")?;
            if let (Some(semitones), true) = (key, down) {
                run_json(
                    ctx,
                    "deck_key_shift",
                    json!({ "deck": deck, "semitones": semitones }),
                )?;
            }
            run_json(
                ctx,
                "deck_hot_cue",
                json!({ "deck": deck, "slot": slot, "action": edge }),
            )
        }
        PadFx { bank, pad } => {
            let (b, p) = (check(bank, 2, "bank")?, check(pad, 16, "pad")?);
            let d = check(deck, 4, "deck")?;
            match banks(ctx)?[d][b][p] {
                PadFxDef::Beat {
                    fx,
                    beats,
                    level,
                    hold,
                } => {
                    let on = if hold {
                        let now = ctx.engine()?.mixer().channels[d].deck_fx;
                        if !down {
                            return Ok(Value::Null);
                        }
                        !(now.on && now.fx == fx)
                    } else {
                        down
                    };
                    run_json(
                        ctx,
                        "deck_fx_set",
                        json!({ "deck": deck, "fx": fx, "beats": beats, "level": level, "on": on }),
                    )
                }
                PadFxDef::Color { fx, knob, hold } => {
                    let on = if hold {
                        let now = ctx.engine()?.mixer().channels[d];
                        if !down {
                            return Ok(Value::Null);
                        }
                        !(now.color != 0.0 && now.color_fx == fx)
                    } else {
                        down
                    };
                    run_json(
                        ctx,
                        "fx_set_color",
                        json!({ "deck": deck, "fx": fx, "knob": if on { knob } else { 0.0 } }),
                    )
                }
            }
        }
        BeatJump { beats } if down => run_json(
            ctx,
            "deck_beat_jump",
            json!({ "deck": deck, "beats": beats }),
        ),
        BeatLoop { beats } if down => {
            run_json(ctx, "deck_loop", json!({ "deck": deck, "beats": beats }))
        }
        Roll { beats } => run_json(
            ctx,
            "deck_loop_roll",
            json!({ "deck": deck, "beats": beats, "action": edge }),
        ),
        Sampler { slot } if down => run_json(
            ctx,
            "sampler_play",
            json!({ "slot": slot, "action": "play" }),
        ),
        KeyShift { semitones } if down => run_json(
            ctx,
            "deck_key_shift",
            json!({ "deck": deck, "semitones": semitones }),
        ),
        Key {
            action: KeyAction::Sync,
        } if down => run_json(ctx, "deck_key_sync", json!({ "deck": deck })),
        Key { action } if down => {
            let now = ctx_deck(ctx, deck)?.key_shift;
            let semitones = match action {
                KeyAction::Up => (now + 1).min(12),
                KeyAction::Down => (now - 1).max(-12),
                _ => 0,
            };
            run_json(
                ctx,
                "deck_key_shift",
                json!({ "deck": deck, "semitones": semitones }),
            )
        }
        SequenceCall { pattern } if down => {
            let list = run_json(ctx, "sequencer_list", json!({}))?;
            let id = list["patterns"]
                .get(pattern as usize - 1)
                .and_then(|p| p["id"].as_i64())
                .ok_or_else(|| {
                    Error::InvalidInput(format!("there's no saved sequence {pattern}"))
                })?;
            run_json(ctx, "sequencer_load", json!({ "id": id }))?;
            run_json(ctx, "sequencer_set", json!({ "play": true }))
        }
        Slice { slice } => {
            let beats = input.slicer_beats.unwrap_or(8.0);
            run_json(
                ctx,
                "deck_slice",
                json!({ "deck": deck, "beats": beats, "slice": slice, "action": edge }),
            )
        }
        Stem { stem, solo } if down => {
            let gains = ctx_deck(ctx, deck)?
                .stems
                .ok_or_else(|| Error::InvalidInput(format!("deck {deck} isn't playing stems")))?;
            let i = stem as usize;
            let names = ["vocals", "drums", "bass", "other"];
            let alone = (0..4).all(|j| (gains[j] > 0.0) == (j == i));
            let levels: [f32; 4] = std::array::from_fn(|j| match (solo, alone) {
                (true, true) => 1.0,
                (true, false) => (j == i) as u8 as f32,
                (false, _) if j == i => {
                    if gains[j] > 0.0 {
                        0.0
                    } else {
                        1.0
                    }
                }
                (false, _) => gains[j],
            });
            let mut input = json!({ "deck": deck });
            for (name, level) in names.iter().zip(levels) {
                input[*name] = json!(level);
            }
            run_json(ctx, "deck_stem_set", input)
        }
        Transport { action } => match action {
            TransportAction::Cue => {
                run_json(ctx, "deck_cue", json!({ "deck": deck, "action": edge }))
            }
            _ if !down => Ok(Value::Null),
            TransportAction::PlayPause => {
                let name = if ctx_deck(ctx, deck)?.playing {
                    "deck_pause"
                } else {
                    "deck_play"
                };
                run_json(ctx, name, json!({ "deck": deck }))
            }
            TransportAction::Slip => {
                let on = !ctx_deck(ctx, deck)?.slip;
                run_json(ctx, "deck_slip", json!({ "deck": deck, "on": on }))
            }
            TransportAction::Reverse => {
                let on = !ctx_deck(ctx, deck)?.reverse;
                run_json(ctx, "deck_reverse", json!({ "deck": deck, "on": on }))
            }
            TransportAction::TempoReset => {
                run_json(ctx, "deck_tempo_reset", json!({ "deck": deck }))
            }
        },
        // Actions that only act on the press.
        _ => Ok(Value::Null),
    }
}

fn ctx_deck(ctx: &mut Context, deck: u8) -> Result<tuneox_audio::DeckState> {
    Ok(ctx.engine()?.deck(deck)?)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckSliceInput {
    /// 1–4.
    pub deck: u8,
    /// The slicer's window in beats, 2–64 (8 is usual).
    pub beats: f64,
    /// 1–8.
    pub slice: u8,
    pub action: ButtonAction,
}

pub struct DeckSlice;

impl Command for DeckSlice {
    const NAME: &'static str = "deck_slice";
    const DESCRIPTION: &'static str = "SLICER: the track's beat grid is cut into windows of `beats`, each split into 8 slices. While a slice (1–8) is held, that slice of the window the track is in loops, with the track running on underneath; on release it carries on where it got to. Needs a beat grid.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSliceInput;
    type Output = tuneox_audio::DeckState;

    fn run(ctx: &mut Context, input: DeckSliceInput) -> Result<tuneox_audio::DeckState> {
        let press = matches!(input.action, ButtonAction::Press);
        Ok(ctx
            .engine()?
            .slice(input.deck, input.beats, input.slice, press)?)
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PadModes {
    pub modes: Vec<PadMode>,
}

pub struct PadModesCommand;

impl Command for PadModesCommand {
    const NAME: &'static str = "pad_modes";
    const DESCRIPTION: &'static str = "The performance pad modes and what each of their 16 pads does: the built-in ones (hot_cue, pad_fx1, pad_fx2, beat_jump, beat_loop, sampler, keyboard, key_shift, slicer, sequence_call, stems) and user1–user8 (set with pad_mode_set).";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = PadModes;

    fn run(ctx: &mut Context, _: NoInput) -> Result<PadModes> {
        Ok(PadModes {
            modes: all_modes(ctx)?,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PadModeSetInput {
    /// user1–user8.
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Fill all 16 pads from a mode first (any id from pad_modes).
    #[serde(default)]
    pub template: Option<String>,
    /// Then set one pad, 1–16…
    #[serde(default)]
    pub pad: Option<u8>,
    /// …to this action.
    #[serde(default)]
    pub action: Option<PadAction>,
}

pub struct PadModeSet;

impl Command for PadModeSet {
    const NAME: &'static str = "pad_mode_set";
    const DESCRIPTION: &'static str = "Edits a user pad mode (user1–user8): rename it, fill it from a template mode, and/or set one pad (1–16) to an action: {type: empty | hot_cue (slot, key) | pad_fx (bank, pad) | beat_jump (beats) | beat_loop (beats) | roll (beats) | sampler (slot) | key_shift (semitones) | key (action: up|down|sync|reset) | sequence_call (pattern) | slice (slice) | stem (stem, solo) | transport (action: play_pause|cue|slip|reverse|tempo_reset)}. Saved in settings.json; user modes apply to every deck.";
    const EFFECT: Effect = Effect::Edit;
    type Input = PadModeSetInput;
    type Output = PadMode;

    fn run(ctx: &mut Context, input: PadModeSetInput) -> Result<PadMode> {
        let mut modes = user_modes(ctx)?;
        let mode = modes.iter_mut().find(|m| m.id == input.id).ok_or_else(|| {
            Error::InvalidInput(format!(
                "only user1–user8 can be edited, not {:?}",
                input.id
            ))
        })?;
        if let Some(name) = input
            .name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
        {
            mode.name = name;
        }
        if let Some(template) = &input.template {
            mode.pads = match builtin(template) {
                Some(pads) => pads,
                None => {
                    let all = all_modes(ctx)?;
                    all.into_iter()
                        .find(|m| &m.id == template)
                        .ok_or_else(|| Error::InvalidInput(format!("no pad mode {template:?}")))?
                        .pads
                }
            };
        }
        match (input.pad, input.action) {
            (Some(pad), Some(action)) => mode.pads[check(pad, PADS as u8, "pad")?] = action,
            (None, None) => {}
            _ => return Err(Error::InvalidInput("give both pad and action".into())),
        }
        let mode = mode.clone();
        save(ctx, MODES_KEY, &modes)?;
        Ok(mode)
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PadFxBanks {
    /// 1–4.
    pub deck: u8,
    /// Two banks of 16.
    pub banks: [Vec<PadFxDef>; 2],
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PadFxBankInput {
    /// 1–4.
    pub deck: u8,
}

pub struct PadFxBank;

impl Command for PadFxBank {
    const NAME: &'static str = "pad_fx_bank";
    const DESCRIPTION: &'static str = "A deck's PAD FX: two banks of 16 effects, each a Beat FX on the deck (fx, beats, level) or a Colour FX (fx, knob), on while the pad is held (or toggled, with hold).";
    const EFFECT: Effect = Effect::Read;
    type Input = PadFxBankInput;
    type Output = PadFxBanks;

    fn run(ctx: &mut Context, input: PadFxBankInput) -> Result<PadFxBanks> {
        let d = check(input.deck, 4, "deck")?;
        Ok(PadFxBanks {
            deck: input.deck,
            banks: banks(ctx)?.swap_remove(d),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PadFxSetInput {
    /// 1–4.
    pub deck: u8,
    /// 1–2.
    pub bank: u8,
    /// 1–16, with fx; or leave both out with reset.
    #[serde(default)]
    pub pad: Option<u8>,
    #[serde(default)]
    pub fx: Option<PadFxDef>,
    /// Put the bank back to TuneOx's defaults.
    #[serde(default)]
    pub reset: bool,
}

pub struct PadFxSet;

impl Command for PadFxSet {
    const NAME: &'static str = "pad_fx_set";
    const DESCRIPTION: &'static str = "Sets one PAD FX pad of a deck's bank: fx is {group: beat, fx, beats, level, hold} or {group: color, fx, knob, hold}. reset puts the bank back to the defaults. Saved in settings.json.";
    const EFFECT: Effect = Effect::Edit;
    type Input = PadFxSetInput;
    type Output = PadFxBanks;

    fn run(ctx: &mut Context, input: PadFxSetInput) -> Result<PadFxBanks> {
        let d = check(input.deck, 4, "deck")?;
        let b = check(input.bank, 2, "bank")?;
        let mut all = banks(ctx)?;
        if input.reset {
            all[d][b] = default_fx(b);
        }
        match (input.pad, input.fx) {
            (Some(pad), Some(fx)) => {
                let (beats, level, knob) = match fx {
                    PadFxDef::Beat { beats, level, .. } => (beats, level, 0.0),
                    PadFxDef::Color { knob, .. } => (1.0, 1.0, knob),
                };
                if ![beats, level, knob].iter().all(|v| v.is_finite()) {
                    return Err(Error::InvalidInput("PAD FX values must be numbers".into()));
                }
                all[d][b][check(pad, PADS as u8, "pad")?] = fx;
            }
            (None, None) => {}
            _ => return Err(Error::InvalidInput("give both pad and fx".into())),
        }
        save(ctx, FX_KEY, &all)?;
        Ok(PadFxBanks {
            deck: input.deck,
            banks: all.swap_remove(d),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &tempfile::TempDir) -> Context {
        let db = dir.path().join("library.db");
        Context::new(tuneox_library::Library::open(&db).unwrap(), Some(db))
            .with_engine(tuneox_audio::Engine::offline(48_000))
    }

    #[test]
    fn builtin_modes_have_sixteen_pads_and_user_modes_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&dir);
        let modes = PadModesCommand::run(&mut ctx, NoInput {}).unwrap().modes;
        assert_eq!(modes.len(), BUILTIN.len() + USER_MODES);
        assert!(modes.iter().all(|m| m.pads.len() == PADS));
        let jump = &modes.iter().find(|m| m.id == "beat_jump").unwrap().pads;
        assert_eq!(
            (jump[0], jump[15]),
            (
                PadAction::BeatJump { beats: -1.0 },
                PadAction::BeatJump { beats: 128.0 }
            )
        );
        let lp = &modes.iter().find(|m| m.id == "beat_loop").unwrap().pads;
        assert_eq!(
            (lp[0], lp[15]),
            (
                PadAction::BeatLoop { beats: 1.0 / 64.0 },
                PadAction::BeatLoop { beats: 512.0 }
            )
        );

        let set =
            |ctx: &mut Context, v: Value| PadModeSet::run(ctx, serde_json::from_value(v).unwrap());
        set(
            &mut ctx,
            json!({ "id": "user2", "name": "Mine", "template": "hot_cue" }),
        )
        .unwrap();
        let mode = set(&mut ctx, json!({ "id": "user2", "pad": 16, "action": { "type": "transport", "action": "play_pause" } })).unwrap();
        assert_eq!(mode.pads[0], PadAction::HotCue { slot: 1, key: None });
        assert_eq!(
            mode.pads[15],
            PadAction::Transport {
                action: TransportAction::PlayPause
            }
        );
        let saved = user_modes(&ctx).unwrap();
        assert_eq!(
            (saved[1].name.as_str(), saved[1].pads[15]),
            ("Mine", mode.pads[15])
        );
        assert!(
            set(&mut ctx, json!({ "id": "hot_cue", "name": "x" })).is_err(),
            "built-ins are fixed"
        );
    }

    #[test]
    fn pad_fx_banks_are_per_deck_and_pads_turn_them_on_while_held() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(&dir);
        let fx = json!({ "group": "beat", "fx": "trans", "beats": 0.5, "level": 0.9 });
        PadFxSet::run(
            &mut ctx,
            serde_json::from_value(json!({ "deck": 2, "bank": 1, "pad": 3, "fx": fx })).unwrap(),
        )
        .unwrap();
        let d1 = PadFxBank::run(&mut ctx, PadFxBankInput { deck: 1 }).unwrap();
        let d2 = PadFxBank::run(&mut ctx, PadFxBankInput { deck: 2 }).unwrap();
        assert_eq!(d1.banks[0][2], default_fx(0)[2]);
        assert!(matches!(
            d2.banks[0][2],
            PadFxDef::Beat {
                fx: BeatFx::Trans,
                ..
            }
        ));

        let press = |ctx: &mut Context, mode: &str, pad: u8, action: &str| {
            PadPress::run(
                ctx,
                serde_json::from_value(
                    json!({ "deck": 2, "mode": mode, "pad": pad, "action": action }),
                )
                .unwrap(),
            )
        };
        press(&mut ctx, "pad_fx1", 3, "press").unwrap();
        let on = ctx.engine().unwrap().mixer().channels[1].deck_fx;
        assert!(on.on && on.fx == BeatFx::Trans && on.beats == 0.5);
        press(&mut ctx, "pad_fx1", 3, "release").unwrap();
        assert!(!ctx.engine().unwrap().mixer().channels[1].deck_fx.on);
        // A Colour FX pad (bank 2) sets the knob while held.
        press(&mut ctx, "pad_fx2", 4, "press").unwrap();
        assert_eq!(ctx.engine().unwrap().mixer().channels[1].color, 0.7);
        press(&mut ctx, "pad_fx2", 4, "release").unwrap();
        assert_eq!(ctx.engine().unwrap().mixer().channels[1].color, 0.0);
        assert_eq!(
            press(&mut ctx, "slicer", 12, "press").unwrap(),
            Value::Null,
            "an empty pad"
        );
        assert!(press(&mut ctx, "nope", 1, "press").is_err());
    }
}
