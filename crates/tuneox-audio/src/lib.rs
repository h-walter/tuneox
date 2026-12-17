//! The TuneOx audio engine: four decks and a mixer, like rekordbox's DUAL
//! PLAYER, plus the browser's preview player.
//!
//! # Threads
//!
//! - **Audio thread** (cpal's callback, on the output thread's stream): runs
//!   the [`core`] DSP: applies queued commands, renders the decks with
//!   cubic resampling (and scrubbing) and the preview voice, applies sync and
//!   the mixer. It never allocates, locks, logs or does I/O.
//! - **Output thread** (`tuneox-audio-out`): opens the default device and
//!   owns the stream, reopening it if the device goes away, or drives the
//!   core silently on a timer when there's no device.
//! - **Event thread** (`tuneox-audio-events`): every 5 ms turns the latest
//!   state into events (on change, and ~20 Hz while playing) and frees
//!   replaced tracks.
//! - **Decoder threads** (`tuneox-decode`, one per load): decode a file into
//!   a [`pcm::TrackPcm`] the audio thread can already play from.
//! - **Callers** (any thread) hold an [`Engine`]: commands go into a
//!   lock-free queue and the call returns once the audio thread has applied
//!   them (within one device buffer), with the resulting [`DeckState`].
//!
//! The offline engine ([`Engine::offline`]) runs the same core on the
//! caller's thread, with time advanced by [`Engine::render`], for tests.

mod analyze;
mod automix;
mod core;
mod deck;
mod decode;
mod dvs;
mod engine;
mod events;
mod file;
mod fx;
mod grid;
mod groove;
mod key_detect;
mod key_lock;
mod link;
mod merge_fx;
mod mixer;
mod output;
mod pcm;
mod preview;
mod quality;
mod record;
mod sampler;
mod sequencer;
mod state;
mod tempo;
mod vocal;

#[cfg(test)]
mod tests;

pub use analyze::{
    Analysis, BassLevels, COLUMNS_PER_SECOND, analyze_file, bass_levels, vocal_frames,
};
pub use automix::{
    AutomixSettings, AutomixState, MixLink, MixMarks, TEMPO_RETURN_SECS, Transition,
};
pub use core::BeatFxUpdate;
pub use deck::{
    CENSORS, MAX_BPM, MAX_LOOP_BEATS, MAX_SAVED_MEMORY_CUES, MIN_BPM, MIN_LOOP_BEATS, PITCH_BEND,
};
pub use decode::{Audio, decode_file, embedded_artwork, mp3_lead_in_frames, read_tags};
pub use dvs::{
    Decoder as TimecodeDecoder, DvsConfig, DvsDeckConfig, DvsDeckStatus, DvsMode, DvsReading,
    DvsStatus, Timecode, input_devices, signal as timecode_signal,
};
pub use engine::SamplerRequest;
pub use engine::{DrumRequest, DrumSource, GrooveStatus};
pub use engine::{
    Engine, LoadRequest, MemoryCueTarget, MixerSettingsUpdate, OFFLINE_SAMPLE_RATE, PreviewRequest,
    QUANTIZE_BEAT_VALUES, ScrubAction, Source, TEMPO_RANGES,
};
pub use file::{write_aac, write_mp3, write_pcm};
pub use fx::{BeatFx, BeatFxSettings, ColorFx, FxChannel, MAX_FX_BEATS, MIN_FX_BEATS, ReleaseFx};
pub use groove::{DRUM_SLOTS, DrumMode, DrumSlotState, GrooveState, MAX_DRUM_BEATS};
pub use key_detect::DetectedKey;
pub use link::{LINK_QUANTUM, LinkStatus};
pub use merge_fx::{
    BuildSound, DropSound, MERGE_FX_UNITS, MergeAction, MergeFxPhase, MergeFxPreset, MergeFxState,
    MergeFxUnitState,
};
pub use mixer::Levels;
pub use mixer::{AUTO_GAIN_MAX_DB, AUTO_GAIN_MIN_DB, EQ_KILL_DB, EQ_MAX_DB};
pub use output::{MixerMode, OutputChoice, OutputDevice, OutputRouting, output_devices};
pub use quality::{Bandwidth, bandwidth};
pub use record::Recording;
pub use sampler::{
    SAMPLER_SLOTS, SamplerMode, SamplerSlotState, SamplerState, SlotEdit, SlotSettings,
};
pub use sequencer::{SEQUENCER_STEPS, SequencerState, SequencerStep};
pub use state::{
    AUTO_CUE_LEVEL_DB, AutoCue, BendDirection, CensorState, ChannelState, DeckEvent, DeckState,
    EngineEvent, HotCueState, LoopState, MemoryCueState, MixerState, OutputInfo, PlayerStatus,
    PreviewEvent, PreviewState, SyncMode, SyncPhase,
};
pub use tempo::Tempo;
pub use vocal::{VocalFrames, detect_vocal_beats, runs as vocal_runs, vocal_beats};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there are four decks, 1 to 4; there's no deck {0}")]
    InvalidDeck(u8),
    #[error("deck {0} has no track loaded")]
    NoTrack(u8),
    #[error("the track on deck {0} has no beat grid or BPM")]
    NoBeatGrid(u8),
    #[error(
        "deck {deck} is synced to the master, deck {master}: change the tempo on deck {master} or turn sync off on deck {deck}"
    )]
    FollowsMaster { deck: u8, master: u8 },
    #[error("{0}")]
    InvalidInput(String),
    #[error("the audio engine is busy; try again")]
    Busy,
    #[error("the audio engine isn't responding")]
    NotResponding,
    #[error("audio output: {0}")]
    Output(String),
}

pub type Result<T> = std::result::Result<T, Error>;
