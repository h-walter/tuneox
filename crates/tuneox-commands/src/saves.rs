//! Write-behind saves for edits made on the decks (architecture "Latency
//! rules" 1): the deck changes at once and the library write happens on a
//! background thread, so a deck never waits for SQLite (e.g. behind an
//! import holding the write lock). A save that fails puts the decks back to
//! what the library holds and is reported.

use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Serialize;
use tuneox_audio::{Engine, MixerSettingsUpdate};
use tuneox_core::{BeatGrid, Cue, TrackId};
use tuneox_library::Library;

use crate::Result;

/// How long a background save waits for another connection's write lock
/// (an import holds it for seconds) before giving up.
const LOCK_WAIT: Duration = Duration::from_secs(60);

/// One library write from a deck command.
#[derive(Debug, Clone)]
pub enum Save {
    AddCue {
        track: TrackId,
        cue: Cue,
    },
    DeleteHotCue {
        track: TrackId,
        slot: u8,
    },
    DeleteMemoryCue {
        track: TrackId,
        start_us: i64,
        end_us: Option<i64>,
    },
    SetGain {
        track: TrackId,
        db: Option<f64>,
    },
    SetGrid {
        track: TrackId,
        grid: Option<BeatGrid>,
    },
}

impl Save {
    pub fn track(&self) -> TrackId {
        match *self {
            Save::AddCue { track, .. }
            | Save::DeleteHotCue { track, .. }
            | Save::DeleteMemoryCue { track, .. }
            | Save::SetGain { track, .. }
            | Save::SetGrid { track, .. } => track,
        }
    }

    pub(crate) fn apply(&self, library: &Library) -> tuneox_library::Result<()> {
        match self {
            Save::AddCue { track, cue } => library.add_cue(*track, cue),
            Save::DeleteHotCue { track, slot } => library.delete_hot_cue(*track, *slot).map(drop),
            Save::DeleteMemoryCue {
                track,
                start_us,
                end_us,
            } => library
                .delete_memory_cue(*track, *start_us, *end_us)
                .map(drop),
            Save::SetGain { track, db } => library.set_auto_gain(*track, *db).map(drop),
            Save::SetGrid { track, grid } => library.edit_beat_grid(*track, grid.as_ref()),
        }
    }

    fn describe(&self) -> String {
        let at = |us: i64| {
            format!(
                "{}:{:05.2}",
                us / 60_000_000,
                (us % 60_000_000) as f64 / 1e6
            )
        };
        match self {
            Save::AddCue { cue, .. } => match cue.hot_cue {
                Some(slot) => format!("hot cue {}", (b'A' + slot) as char),
                None => format!("memory cue at {}", at(cue.start_us)),
            },
            Save::DeleteHotCue { slot, .. } => {
                format!("deleting hot cue {}", (b'A' + slot) as char)
            }
            Save::DeleteMemoryCue { start_us, .. } => {
                format!("deleting the memory cue at {}", at(*start_us))
            }
            Save::SetGain { .. } => "the gain trim".to_string(),
            Save::SetGrid { .. } => "the beat grid edit".to_string(),
        }
    }
}

/// A deck edit the library couldn't save.
#[derive(Debug, Clone, Serialize)]
pub struct SaveFailure {
    pub track_id: TrackId,
    /// What wasn't saved, e.g. "hot cue B".
    pub what: String,
    pub error: String,
    /// Decks (1 or 2) put back to the track's saved cues, gain or grid.
    pub reset_decks: Vec<u8>,
}

/// The background saver. See the module docs.
pub struct Saver {
    queue: Option<Sender<Save>>,
    pending: Arc<(Mutex<usize>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    /// Starts a saver on its own connection to the library at `path`.
    /// Failed saves reset the decks of `engine` and go to `on_failure`.
    pub fn start(
        path: &Path,
        engine: Option<Engine>,
        on_failure: impl Fn(SaveFailure) + Send + 'static,
    ) -> Result<Self> {
        let mut library = Library::open(path)?;
        library.set_lock_wait(LOCK_WAIT)?;
        let (queue, saves) = mpsc::channel::<Save>();
        let pending = Arc::new((Mutex::new(0usize), Condvar::new()));
        let done = pending.clone();
        let thread = std::thread::Builder::new()
            .name("tuneox-saver".into())
            .spawn(move || {
                for save in saves {
                    if let Err(e) = save.apply(&library) {
                        let reset_decks = engine
                            .as_ref()
                            .map(|engine| reset(&library, engine, &save))
                            .unwrap_or_default();
                        on_failure(SaveFailure {
                            track_id: save.track(),
                            what: save.describe(),
                            error: e.to_string(),
                            reset_decks,
                        });
                    }
                    let (count, changed) = &*done;
                    *count.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
                    changed.notify_all();
                }
            })?;
        Ok(Self {
            queue: Some(queue),
            pending,
            thread: Some(thread),
        })
    }

    pub(crate) fn queue(&self, save: Save) {
        let (count, _) = &*self.pending;
        *count.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        if let Some(queue) = &self.queue
            && queue.send(save).is_err()
        {
            *count.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        }
    }

    /// Waits until every queued save is written (or has failed).
    pub fn flush(&self) {
        let (count, changed) = &*self.pending;
        let mut count = count.lock().unwrap_or_else(|e| e.into_inner());
        while *count > 0 {
            count = changed.wait(count).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Saver {
    /// Writes what's queued before going away.
    fn drop(&mut self) {
        self.queue.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Puts the decks holding the save's track back to what the library has.
fn reset(library: &Library, engine: &Engine, save: &Save) -> Vec<u8> {
    let track = save.track();
    let decks = engine.decks_with(track);
    if decks.is_empty() {
        return decks;
    }
    let ok = match save {
        Save::SetGain { .. } => {
            let db = library
                .track(track)
                .ok()
                .flatten()
                .and_then(|t| crate::decks::track_gain_db(library, track, &t.info).ok())
                .flatten()
                .unwrap_or(0.0);
            decks.iter().all(|&deck| {
                engine
                    .set_mixer(MixerSettingsUpdate {
                        deck: Some(deck),
                        auto_gain_db: Some(db),
                        ..Default::default()
                    })
                    .is_ok()
            })
        }
        Save::SetGrid { .. } => {
            let grid = library.beat_grid(track).ok().flatten();
            engine.set_grid(track, grid.as_ref()).is_ok()
        }
        _ => {
            let cues = library.cues(track).unwrap_or_default();
            engine.reset_cues(track, &cues).is_ok()
        }
    };
    if ok { decks } else { Vec::new() }
}
