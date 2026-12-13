//! DVS: decks driven by timecode vinyl or CDs (`dvs_enable`,
//! `dvs_calibrate`). The input routing (device, the input pair and
//! timecode per deck) is kept in settings.json (`dvs`); decks start in INT
//! mode at each launch.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use tuneox_audio::{DvsConfig, DvsDeckConfig, DvsMode, DvsStatus, Timecode};

use crate::{Command, Context, Effect, Error, NoInput, Result};

const KEY: &str = "dvs";

/// The saved routing, every deck in INT.
fn saved(ctx: &Context) -> DvsConfig {
    let mut config: DvsConfig = crate::app_settings::read(ctx)
        .ok()
        .and_then(|s| s.get(KEY).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    for d in &mut config.decks {
        d.mode = DvsMode::Internal;
    }
    config
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DvsEnableInput {
    /// Deck 1–4.
    pub deck: u8,
    /// internal (INT: the deck's own transport), relative (REL: the record
    /// sets speed and direction) or absolute (ABS: speed, direction and
    /// position; a needle drop jumps).
    pub mode: DvsMode,
    /// The control vinyl/CD: serato_2a (default), serato_2b, serato_cd,
    /// traktor_a, traktor_b, pioneer_a, pioneer_b. Default: as last set.
    #[serde(default)]
    pub timecode: Option<Timecode>,
    /// First input of the deck's stereo pair, from 1. Default: as last set,
    /// else deck 1 on inputs 1–2, deck 2 on 3–4, and so on.
    #[serde(default)]
    pub input: Option<u16>,
    /// Audio input device (a name from dvs_calibrate's input_devices).
    /// Default: as last set, else the system's default input.
    #[serde(default)]
    pub device: Option<String>,
}

pub struct DvsEnable;

impl Command for DvsEnable {
    const NAME: &'static str = "dvs_enable";
    const DESCRIPTION: &'static str = "Puts a deck in DVS mode, driven by timecode vinyl or CD on an audio input pair (rekordbox's INT / REL / ABS): relative takes speed and direction from the record, absolute also its position (a needle drop jumps), internal returns the deck to its own transport. Sets the timecode, the input pair and the input device for the deck too (saved for next time). Returns the DVS status with each deck's reading.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DvsEnableInput;
    type Output = DvsStatus;

    fn run(ctx: &mut Context, input: DvsEnableInput) -> Result<DvsStatus> {
        if !(1..=4).contains(&input.deck) {
            return Err(Error::InvalidInput(format!(
                "there are four decks, 1 to 4; there's no deck {}",
                input.deck
            )));
        }
        let mut config = match ctx.running_engine() {
            Some(engine) => engine.dvs_status().config,
            None => saved(ctx),
        };
        if input.device.is_some() {
            config.device = input.device;
        }
        let i = match config.decks.iter().position(|d| d.deck == input.deck) {
            Some(i) => i,
            None => {
                config.decks.push(DvsDeckConfig {
                    deck: input.deck,
                    mode: DvsMode::Internal,
                    timecode: Timecode::default(),
                    input: 2 * input.deck as u16 - 1,
                });
                config.decks.len() - 1
            }
        };
        let deck = &mut config.decks[i];
        deck.mode = input.mode;
        if let Some(timecode) = input.timecode {
            deck.timecode = timecode;
        }
        if let Some(n) = input.input {
            deck.input = n;
        }
        config.decks.sort_by_key(|d| d.deck);
        let status = ctx.engine()?.set_dvs(config.clone())?;
        let value = serde_json::to_value(&config).expect("JSON");
        crate::app_settings::write(ctx, Map::from_iter([(KEY.to_string(), value)]))?;
        Ok(status)
    }
}

/// An audio input device.
#[derive(Debug, Serialize, JsonSchema)]
pub struct InputDevice {
    pub name: String,
    /// How many inputs it has.
    pub inputs: u16,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct DvsCalibration {
    #[serde(flatten)]
    pub status: DvsStatus,
    /// Connected audio inputs.
    pub input_devices: Vec<InputDevice>,
}

pub struct DvsCalibrate;

impl Command for DvsCalibrate {
    const NAME: &'static str = "dvs_calibrate";
    const DESCRIPTION: &'static str = "Checks the DVS timecode signal on each deck in DVS mode: level (dBFS; about −20 to −6 is good), phase between the two channels (90° is right; far off means a miswired channel or a bad cartridge), decode quality (percent of bits read correctly; above 90 is clean), plus the speed and needle position decoded now. Also lists the audio inputs. Decoding adapts to the level by itself; use this to check the setup while the records play.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = DvsCalibration;

    fn run(ctx: &mut Context, _: NoInput) -> Result<DvsCalibration> {
        let status = match ctx.running_engine() {
            Some(engine) => engine.dvs_status(),
            None => DvsStatus {
                config: saved(ctx),
                device: None,
                sample_rate: None,
                decks: Vec::new(),
            },
        };
        Ok(DvsCalibration {
            status,
            input_devices: tuneox_audio::input_devices()
                .into_iter()
                .map(|(name, inputs)| InputDevice { name, inputs })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_audio::Engine;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn dvs_enable_sets_the_mode_and_keeps_the_routing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let engine = Engine::offline(48_000);
        let mut ctx =
            Context::new(Library::open(&db).unwrap(), Some(db.clone())).with_engine(engine.clone());
        let out = run_json(
            &mut ctx,
            "dvs_enable",
            json!({ "deck": 2, "mode": "absolute", "timecode": "pioneer_a" }),
        )
        .unwrap();
        assert_eq!(out["decks"][1]["mode"], "absolute");
        assert_eq!(out["decks"][0]["mode"], "internal");
        assert_eq!(out["config"]["decks"][0]["input"], 3);
        assert_eq!(out["config"]["decks"][0]["timecode"], "pioneer_a");
        let calibration = run_json(&mut ctx, "dvs_calibrate", json!({})).unwrap();
        assert_eq!(calibration["decks"][1]["mode"], "absolute");
        assert!(calibration["input_devices"].is_array());
        assert!(
            run_json(
                &mut ctx,
                "dvs_enable",
                json!({ "deck": 5, "mode": "relative" })
            )
            .is_err()
        );

        // Next launch: the routing is kept, the deck starts in INT.
        let ctx = Context::new(Library::open(&db).unwrap(), Some(db));
        let saved = super::saved(&ctx);
        assert_eq!(saved.decks[0].deck, 2);
        assert_eq!(saved.decks[0].input, 3);
        assert_eq!(saved.decks[0].mode, tuneox_audio::DvsMode::Internal);
    }

    #[test]
    fn link_status_without_an_engine_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db));
        let out = run_json(&mut ctx, "link_status", json!({})).unwrap();
        assert_eq!(out["enabled"], false);
        assert_eq!(out["quantum"], 4.0);
    }
}
