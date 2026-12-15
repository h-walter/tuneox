//! Recording the master (`record_start` / `record_stop`).

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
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
    const DESCRIPTION: &'static str =
        "The recording in progress (path, seconds so far, free_bytes left on its disk), or null.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = Option<RecordingStatus>;

    fn run(ctx: &mut Context, _: NoInput) -> Result<Option<RecordingStatus>> {
        Ok(ctx
            .running_engine()
            .and_then(|e| e.recording())
            .map(|recording| RecordingStatus {
                free_bytes: Path::new(&recording.path).parent().and_then(free_bytes),
                recording,
            }))
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RecordingStatus {
    #[serde(flatten)]
    pub recording: Recording,
    /// Space left on the recording's disk, so the app can warn before it fills.
    pub free_bytes: Option<u64>,
}

/// Bytes free to this user on the disk holding `dir`.
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a valid C string and a buffer statvfs fills on success.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::unnecessary_cast)] // the field types differ between OSes
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn free_space_is_read() {
        let dir = tempfile::tempdir().unwrap();
        assert!(super::free_bytes(dir.path()).unwrap() > 0);
        assert_eq!(super::free_bytes(&dir.path().join("nope")), None);
    }
}
