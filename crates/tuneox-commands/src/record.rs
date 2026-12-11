//! Recording the master (`record_start` / `record_stop`).

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Deserialize;
use tuneox_audio::Recording;

use crate::{Command, Context, Effect, Error, NoInput, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordStartInput {
    /// Where to record (`.wav`, or `.aif`/`.aiff` for AIFF). Default: the
    /// next free `Recording N.wav` in the TuneOx music folder's `Recordings`.
    #[serde(default)]
    pub path: Option<PathBuf>,
}

pub struct RecordStart;

impl Command for RecordStart {
    const NAME: &'static str = "record_start";
    const DESCRIPTION: &'static str = "Starts recording the master output (after the master volume and limiter) to a 24-bit WAV, or AIFF for an .aif/.aiff path. Without a path: the next free 'Recording N.wav' in ~/Music/TuneOx/Recordings. record_stop finishes the file.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = RecordStartInput;
    type Output = Recording;

    fn run(ctx: &mut Context, input: RecordStartInput) -> Result<Recording> {
        let path = match input.path {
            Some(path) => path,
            None => {
                let folder = ctx
                    .music_folder
                    .clone()
                    .ok_or_else(|| Error::InvalidInput("say where to record (path)".into()))?
                    .join("Recordings");
                (1..)
                    .map(|n| folder.join(format!("Recording {n}.wav")))
                    .find(|p| !p.exists())
                    .expect("a free name")
            }
        };
        Ok(ctx.engine()?.record_start(&path)?)
    }
}

pub struct RecordStop;

impl Command for RecordStop {
    const NAME: &'static str = "record_stop";
    const DESCRIPTION: &'static str = "Stops recording and finishes the file. Returns its path and length, frames lost if the disk couldn't keep up, and why writing stopped early (a full disk), if it did.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = Recording;

    fn run(ctx: &mut Context, _: NoInput) -> Result<Recording> {
        Ok(ctx.engine()?.record_stop()?)
    }
}

pub struct RecordStatus;

impl Command for RecordStatus {
    const NAME: &'static str = "record_status";
    const DESCRIPTION: &'static str = "The recording in progress (path, seconds so far), or null.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = Option<Recording>;

    fn run(ctx: &mut Context, _: NoInput) -> Result<Option<Recording>> {
        Ok(ctx.running_engine().and_then(|e| e.recording()))
    }
}
