//! Choosing the audio output: device, buffer size and sample rate. The
//! choice is kept in settings.json (`audioOutput`) and used whenever the
//! engine starts.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Map;
use tuneox_audio::{OutputChoice, OutputDevice, OutputInfo};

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
        assert_eq!(serde_json::to_value(super::saved(&ctx)).unwrap(), choice);
    }
}
