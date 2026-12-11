//! Choosing the audio output: device, buffer size and sample rate. The
//! choice is kept in settings.json (`audioOutput`) and used whenever the
//! engine starts.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Map;
use tuneox_audio::{OutputChoice, OutputDevice, OutputInfo, OutputRouting};

use crate::{Command, Context, Effect, NoInput, Result};

const KEY: &str = "audioOutput";

/// The saved choice; the default output if none (or it doesn't parse).
pub(crate) fn saved(ctx: &Context) -> OutputChoice {
    crate::app_settings::read(ctx)
        .ok()
        .and_then(|s| s.get(KEY).cloned())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AudioDevicesOutput {
    /// Connected output devices.
    pub devices: Vec<OutputDevice>,
    /// What's chosen; fields left out follow the system default.
    pub choice: OutputChoice,
    /// The device in use, if the engine is running.
    pub output: Option<OutputInfo>,
}

pub struct ListAudioDevices;

impl Command for ListAudioDevices {
    const NAME: &'static str = "list_audio_devices";
    const DESCRIPTION: &'static str = "The connected audio output devices (with the sample rates and buffer sizes \
        each takes), which one is chosen, and the one in use.";
    const EFFECT: Effect = Effect::Read;
    type Input = NoInput;
    type Output = AudioDevicesOutput;

    fn run(ctx: &mut Context, _: NoInput) -> Result<AudioDevicesOutput> {
        Ok(AudioDevicesOutput {
            devices: tuneox_audio::output_devices(),
            choice: saved(ctx),
            output: ctx.running_engine().and_then(|e| e.output()),
        })
    }
}

pub struct SetAudioDevice;

impl Command for SetAudioDevice {
    const NAME: &'static str = "set_audio_device";
    const DESCRIPTION: &'static str = "Chooses the audio output: device (a name from list_audio_devices), \
        buffer_frames and sample_rate; leave one out for the system default. Saved, used from now on and at every \
        launch. A chosen device that's unplugged gives way to the default output until it's back. Returns the choice.";
    const EFFECT: Effect = Effect::Edit;
    type Input = OutputChoice;
    type Output = OutputChoice;

    fn run(ctx: &mut Context, choice: OutputChoice) -> Result<OutputChoice> {
        let value = serde_json::to_value(&choice).expect("JSON");
        crate::app_settings::write(ctx, Map::from_iter([(KEY.to_string(), value)]))?;
        if let Some(engine) = ctx.running_engine() {
            engine.set_output(choice.clone())?;
        }
        Ok(choice)
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct OutputRoutingOutput {
    pub routing: OutputRouting,
    /// How many outputs the device in use has, if the engine is running.
    pub outputs: Option<u16>,
}

pub struct SetOutputRouting;

impl Command for SetOutputRouting {
    const NAME: &'static str = "set_output_routing";
    const DESCRIPTION: &'static str = "Routes the audio to the output device's outputs (numbered from 1; a pair starting at n is n and n+1): `mode` internal (TuneOx mixes) or external (deck 1 unmixed on the `master` pair, deck 2 on the next, for a hardware mixer); `master` pair (default 1); `phones` pair for the headphones; `split_cue` (cue mono left, master mono right on the phones pair, or on the master pair without one); `booth` pair. Fields left out take their defaults. Saved with the audio device and used from now on.";
    const EFFECT: Effect = Effect::Edit;
    type Input = OutputRouting;
    type Output = OutputRoutingOutput;

    fn run(ctx: &mut Context, routing: OutputRouting) -> Result<OutputRoutingOutput> {
        let choice = OutputChoice {
            routing,
            ..saved(ctx)
        };
        SetAudioDevice::run(ctx, choice)?;
        Ok(OutputRoutingOutput {
            routing,
            outputs: ctx
                .running_engine()
                .and_then(|e| e.output())
                .map(|o| o.channels),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn audio_device_choice_is_saved_for_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        let none = run_json(&mut ctx, "list_audio_devices", json!({})).unwrap();
        assert_eq!(none["choice"]["device"], json!(null));
        let choice =
            json!({ "device": "Some Interface", "buffer_frames": 128, "sample_rate": 48000 });
        run_json(&mut ctx, "set_audio_device", choice.clone()).unwrap();
        // Another setting doesn't disturb it, and the next launch reads it.
        run_json(
            &mut ctx,
            "set_settings",
            json!({ "settings": { "zoom": 2 } }),
        )
        .unwrap();
        let ctx = Context::new(Library::open(&db).unwrap(), Some(db));
        let saved = serde_json::to_value(super::saved(&ctx)).unwrap();
        for key in ["device", "buffer_frames", "sample_rate"] {
            assert_eq!(saved[key], choice[key], "{key}");
        }
    }

    #[test]
    fn output_routing_is_saved_with_the_device() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let mut ctx = Context::new(Library::open(&db).unwrap(), Some(db.clone()));
        run_json(
            &mut ctx,
            "set_audio_device",
            json!({ "device": "Some Interface" }),
        )
        .unwrap();
        let out = run_json(
            &mut ctx,
            "set_output_routing",
            json!({ "phones": 3, "booth": 5 }),
        )
        .unwrap();
        assert_eq!(out["routing"]["master"], 1);
        let list = run_json(&mut ctx, "list_audio_devices", json!({})).unwrap();
        assert_eq!(list["choice"]["device"], "Some Interface");
        assert_eq!(list["choice"]["routing"]["phones"], 3);
        assert_eq!(list["choice"]["routing"]["booth"], 5);
        assert_eq!(list["choice"]["routing"]["mode"], "internal");
    }
}
