//! Every TuneOx operation as a typed command.
//!
//! The desktop app, the `tuneox` CLI and the MCP server are all thin front
//! ends over this registry, so anything one of them can do, all of them can
//! do. Each command has a JSON Schema for its input and output, a description
//! written for both people and LLMs, and an [`Effect`] class that front ends
//! use to decide what needs confirmation.

mod add_files;
mod analysis;
mod app_settings;
mod apple_music;
mod artwork;
mod audio_device;
mod automix;
mod backup;
mod censors;
mod change_sets;
mod cue_edit;
mod decks;
mod device_playlists;
mod devices;
mod duplicates;
mod dvs;
mod edit_tracks;
pub mod events;
mod explorer;
mod export_usb;
mod file_tags;
mod grid_edit;
mod groove;
mod group_playlists;
mod history;
pub mod host;
mod hot_cue_banks;
mod import_rekordbox;
mod library;
mod link;
mod link_export;
mod merge_fx;
pub mod midi;
mod missing;
mod my_tags;
mod pads;
mod phrase_detect;
mod player_settings;
mod playlist_files;
mod playlist_style;
mod playlists;
mod quality;
mod record;
mod related;
mod sampler;
mod saves;
mod sequencer;
pub(crate) mod stems;
mod stick_backup;
mod stick_cues;
mod stick_edits;
mod stick_home;
mod stick_manifest;
mod suggest;
mod trash;
mod undo;
mod vocals;
mod waveform;
// P3 file tools: format conversion (L08), split/normalize (Q02), EDIT mode (Z01).
mod convert;
mod edit_mode;
mod split;

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tuneox_audio::Engine;
use tuneox_library::Library;

pub use add_files::{
    AddFailure, AddFiles, AddFilesInput, AddFilesOutput, AddFolder, AddFolderInput,
    ConsolidateTracks, ConsolidateTracksInput, ConsolidateTracksOutput, ReplaceTrackFile,
    ReplaceTrackFileInput, ReplaceTrackFileOutput, ScanWatchFolders, SetWatchFolders,
    SetWatchFoldersInput, WatchFoldersOutput,
};
pub use analysis::{
    AnalysisStatus, AnalysisStatusInput, AnalysisStatusOutput, AnalyzeTracks, AnalyzeTracksInput,
    Analyzer, CancelAnalysis, SetAnalysisLock,
};
pub use app_settings::{GetSettings, SetSettings};
pub use apple_music::{ImportAppleMusic, ImportAppleMusicInput, ImportAppleMusicOutput};
pub use artwork::{
    ArtworkGroup, FindTracksWithoutArtwork, FindTracksWithoutArtworkInput,
    FindTracksWithoutArtworkOutput, GetArtwork, GetArtworkInput, GetArtworkOutput, SetArtwork,
    SetArtworkInput, SetArtworkOutput,
};
pub use audio_device::{ListAudioDevices, OutputRoutingOutput, SetAudioDevice, SetOutputRouting};
pub use automix::{
    AutomixSet, AutomixSetInput, AutomixStart, AutomixStartInput, AutomixStop, MixPointLink,
    MixPointLinkInput,
};
pub use backup::{BackupLibrary, RestoreLibrary};
pub use censors::{AddCensor, DeckCensor, ListCensors, RemoveCensor};
pub use change_sets::{
    ApplyChangeSet, ApplyChangeSetInput, ApplyChangeSetOutput, ChangeSetIdInput, ChangeSetOutput,
    ChangeSetSummary, DiscardChangeSet, GetChangeSet, ListChangeSets, ListChangeSetsInput,
    ListChangeSetsOutput, NOT_STAGEABLE, Preview, StageChanges, StageChangesInput, Step,
};
pub use convert::{AudioFormat, ConvertFiles, ConvertFilesInput, ConvertFilesOutput, Destination};
pub use cue_edit::{
    ConvertCues, ConvertCuesInput, ConvertCuesOutput, CopiedCues, CopyCues, CopyCuesInput,
    CopyCuesOutput, CueEditOutput, SetActiveLoop, SetActiveLoopInput, SetCueColor,
    SetCueColorInput, SetCueComment, SetCueCommentInput, SetCues, SetCuesInput,
};
pub use decks::{
    ButtonAction, DeckBeatJump, DeckBeatJumpInput, DeckBrake, DeckBrakeInput, DeckCue,
    DeckCueInput, DeckFxSet, DeckFxSetInput, DeckHotCue, DeckHotCueDelete, DeckHotCueDeleteInput,
    DeckHotCueInput, DeckInput, DeckKeyShift, DeckKeyShiftInput, DeckKeySync, DeckKeySyncOutput,
    DeckLoad, DeckLoadInput, DeckLoop, DeckLoopExit, DeckLoopIn, DeckLoopInput, DeckLoopOut,
    DeckLoopResize, DeckLoopResizeInput, DeckLoopRoll, DeckLoopRollInput, DeckMemoryCue,
    DeckMemoryCueDelete, DeckMemoryCueDeleteInput, DeckMemoryCueInput, DeckMemoryCueSet, DeckPause,
    DeckPitchBend, DeckPitchBendInput, DeckPlay, DeckReloop, DeckReverse, DeckScrub,
    DeckScrubInput, DeckSeek, DeckSeekInput, DeckSetBpm, DeckSetBpmInput, DeckSetMaster,
    DeckSetMasterTempo, DeckSetMasterTempoInput, DeckSetQuantize, DeckSetQuantizeInput,
    DeckSetTempo, DeckSetTempoInput, DeckSetTempoRange, DeckSetTempoRangeInput, DeckSlip,
    DeckSwitchInput, DeckSync, DeckSyncInput, DeckTempoReset, FxEnable, FxEnableInput, FxRelease,
    FxReleaseInput, FxSet, FxSetColor, FxSetColorInput, FxSetInput, GetPlayerStatus, LoopFactor,
    MemoryCueAction, MemoryCueStep, MemoryCueTargetInput, MixerSet, MixerSetCue, MixerSetCueInput,
    MixerSetInput, PlayerSetAutoCue, PlayerSetAutoCueInput, PlayerSetHotCueAutoLoad,
    PlayerSetHotCueGate, PlayerSetHotCueGateInput, PlayerSetQuantizeValue,
    PlayerSetQuantizeValueInput, PlayerSetSmartCue, PlayerSetSyncPhase, PlayerSetSyncPhaseInput,
    PreviewPlay, PreviewPlayInput, PreviewStop, ScrubActionInput, SyncType,
};
pub use device_playlists::*;
pub use devices::{
    CopyUsbTracks, CopyUsbTracksInput, Device, DeviceInput, ImportUsbTracks, ImportUsbTracksInput,
    ImportUsbTracksOutput, ListDevices, ListDevicesOutput, ReadUsbLibrary, ReadUsbLibraryOutput,
    UsbPlaylist,
};
pub use duplicates::{FindDuplicatePlaylists, FindDuplicateTracks, MergeDuplicateTracks};
pub use dvs::{DvsCalibrate, DvsCalibration, DvsEnable, DvsEnableInput, InputDevice};
pub use edit_mode::{
    ClearTrackEdit, EditSegment, GetTrackEdit, RenderEdit, RenderEditInput, RenderEditOutput,
    SetTrackEdit, SetTrackEditInput, TrackEdit, TrackEditOutput,
};
pub use edit_tracks::{UpdateTracks, UpdateTracksInput, UpdateTracksOutput};
pub use events::{SubscribeEvents, SubscribeEventsInput, SubscribeEventsOutput};
pub use explorer::{ListDirectory, PreviewFile};
pub use export_usb::{
    CancelExport, CancelExportOutput, ExportUsb, ExportUsbInput, ExportUsbOutput, SyncUsbSticks,
    SyncUsbSticksInput, SyncUsbSticksOutput, SyncedStick,
};
pub use file_tags::{
    Field, FileChange, FileFailure, ReadFileTags, ReadFileTagsInput, ReadFileTagsOutput,
    ReloadTags, ReloadTagsInput, ReloadTagsOutput, Values, WriteFileTags, WriteFileTagsInput,
    WriteFileTagsOutput,
};
pub use grid_edit::{
    GridDouble, GridEditOutput, GridHalve, GridSetBpm, GridSetBpmInput, GridSetDownbeat, GridShift,
    GridShiftBars, GridShiftInput, GridStretch, GridStretchInput, SetBeatGrid, SetBeatGridInput,
    SetBeatGridOutput,
};
pub use groove::{
    CaptureSource, DrumCapture, DrumCaptureInput, DrumDeckInput, DrumFx, DrumFxInput, DrumFxKind,
    DrumPreset, DrumPresetDelete, DrumPresetInput, DrumPresetList, DrumPresetLoad, DrumPresetSave,
    DrumPresetSlot, DrumPresets, DrumSet, DrumSetInput, DrumSlotLoad, DrumSlotLoadInput,
    DrumStatus, DrumSwap, DrumSwapInput, SwapAction,
};
pub use group_playlists::{GroupIntoPlaylists, GroupIntoPlaylistsInput, GroupIntoPlaylistsOutput};
pub use history::{
    GetHistory, GetHistoryInput, GetHistoryOutput, HistoryPlay, HistorySession, ImportUsbHistory,
    ImportUsbHistoryOutput, ListHistory, ListHistoryOutput,
};
pub use hot_cue_banks::{
    AddToHotCueBankList, AddToHotCueBankListInput, BankList, BankListsOutput, BankPad,
    CreateHotCueBankList, CreateHotCueBankListInput, DeckLoadHotCueBank, DeckLoadHotCueBankInput,
    EditHotCueBankListInput, ListHotCueBankLists, RemoveFromHotCueBankList,
};
pub use import_rekordbox::{
    ExportRekordboxXml, ImportCounts, ImportRekordbox, ImportRekordboxInput, ImportRekordboxXml,
    ImportReport,
};
pub use library::{
    GetBeatGrid, GetBeatGridInput, GetBeatGridOutput, GetPlaylist, GetPlaylistInput,
    GetPlaylistOutput, GetTagList, GetTrack, GetTrackInput, GetTrackOutput, GridSummary,
    LibrarySummary, LibrarySummaryOutput, ListPlaylists, ListPlaylistsOutput, ListTracks,
    ListTracksInput, ListTracksOutput, NoInput, SearchTracks, SearchTracksInput,
    SearchTracksOutput, SetTagList, SetTagListInput,
};
pub use link::{LinkEnable, LinkEnableInput, LinkStatusCommand};
pub use link_export::{
    Interface, LinkExportStart, LinkExportStartInput, LinkExportStatus, LinkExportStatusOutput,
    LinkExportStop, Player,
};
pub use merge_fx::{
    MergeFx, MergeFxAction, MergeFxInput, MergeFxSet, MergeFxSetInput, MergeFxSlot, MergeFxSlotSet,
    MergeFxSlotSetInput, MergeFxStatus, MergeFxStatusCommand, NamedPreset,
};
pub use midi::{ListMidiDevices, LoadControllerMapping, MidiLearn};
pub use missing::{AutoRelocate, ListMissingFiles, RelocateTracks};
pub use my_tags::{
    CreateMyTag, CreateMyTagInput, CreateMyTagOutput, DeleteMyTag, GetMyTagTracks,
    GetMyTagTracksInput, GetMyTagTracksOutput, GetTracksMyTags, ListMyTags, ListMyTagsOutput,
    MoveMyTag, MoveMyTagInput, MyTagIdInput, MyTagInfo, RenameMyTag, RenameMyTagInput, TagTracks,
    TagTracksInput, TrackMyTag, TracksMyTagsInput, TracksMyTagsOutput, UntagTracks,
};
pub use pads::{
    DeckSlice, DeckSliceInput, KeyAction, PadAction, PadFxBank, PadFxBankInput, PadFxBanks,
    PadFxDef, PadFxSet, PadFxSetInput, PadMode, PadModeSet, PadModeSetInput, PadModes,
    PadModesCommand, PadPress, PadPressInput, Stem, TransportAction,
};
pub use phrase_detect::{DetectPhrases, DetectPhrasesInput};
pub use player_settings::{GetPlayerSettings, SetPlayerSettings};
pub use playlist_files::{
    ExportPlaylistFile, ExportPlaylistFileInput, ExportPlaylistFileOutput, ImportM3u,
    ImportM3uInput, ImportM3uOutput, PlaylistFileFormat,
};
pub use playlist_style::{GetPlaylistArtwork, SetPlaylistColor};
pub use playlists::{
    AddToPlaylist, AddToPlaylistInput, CreatePlaylist, CreatePlaylistInput, CreateSmartPlaylist,
    DeletePlaylist, DeletePlaylistInput, DeletePlaylistOutput, GetSmartPlaylist, MergePlaylists,
    MergePlaylistsInput, MovePlaylist, MovePlaylistInput, PlaylistTracks, RemoveFromPlaylist,
    RemoveFromPlaylistInput, RenamePlaylist, RenamePlaylistInput, ReorderPlaylist,
    ReorderPlaylistInput, SetPlaylistTracks, SetPlaylistTracksInput, UpdateSmartPlaylist,
};
pub use quality::{
    CheckAudioQuality, CheckAudioQualityInput, CheckAudioQualityOutput, DismissTrackIssues,
    DismissTrackIssuesInput, DismissedIssue, FileQuality, ListTrackIssues, ListTrackIssuesOutput,
    Quality, TrackQuality,
};
pub use record::{RecordStart, RecordStartInput, RecordStatus, RecordStop};
pub use related::{RelatedTracks, SaveRelatedTracksRule};
pub use sampler::{
    SamplerAction, SamplerImportRekordbox, SamplerLoad, SamplerLoadInput, SamplerPlay,
    SamplerPlayInput, SamplerSet, SamplerSetInput, SamplerStatus,
};
pub use saves::{PendingSaves, Save, SaveFailure, Saver};
pub use sequencer::{
    PatternSlot, SequencerDelete, SequencerList, SequencerListOutput, SequencerLoad,
    SequencerPattern, SequencerPatternInput, SequencerSave, SequencerSaveInput, SequencerSet,
    SequencerSetInput, SequencerStatus, SlotMute,
};
pub use split::{
    NormalizeAudioFile, ProcessOptions, ProcessOutput, ProcessRecording, SplitAudioFile,
};
pub use stems::{DeckStemSet, SeparateStems, SetStemCue, SetStemCueInput, StemCue, StemsStatus};
pub use stick_backup::{BackupUsb, ListUsbBackups, RestoreUsb};
pub use stick_cues::{ImportUsbCues, ImportUsbCuesOutput};
pub use stick_edits::{SaveToStick, SaveToStickInput, SaveToStickOutput};
pub use stick_home::{Home, ImportUsbChanges, ImportUsbLibrary, ImportUsbLibraryOutput};
pub use suggest::{
    CueSuggestion, GenerateCues, GenerateCuesInput, GenerateCuesOutput, SuggestTracks,
    SuggestTracksInput,
};
pub use trash::{
    CountOutput, EmptyTrash, EmptyTrashInput, ListTrash, ListTrashOutput, RemoveTracks,
    RestoreFromTrash, TrackIdsInput, TrashedTrack,
};
pub use undo::{
    Edit, ListEditsInput, ListEditsOutput, ListHistoryOfEdits, Redo, StepInput, StepOutput, Undo,
};
pub use vocals::{
    DetectVocals, DetectVocalsInput, GetVocalRegions, GetVocalRegionsInput, VocalRegion,
    VocalRegionsOutput,
};
pub use waveform::{
    GetPhrases, GetPhrasesInput, GetPhrasesOutput, GetWaveform, GetWaveformInput,
    GetWaveformOutput, PhraseOut,
};
pub use waveform::{SetPhrases, SetPhrasesInput};

/// What running a command can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Only reads.
    Read,
    /// Changes the library in ways that can be undone.
    Edit,
    /// Deletes or overwrites data. Needs explicit confirmation.
    Destructive,
    /// Writes to a USB drive or other device. Needs explicit confirmation.
    DeviceWrite,
    /// Controls audio playback (decks, mixer, preview); doesn't change the
    /// library. A player command that can also save to the library (a hot
    /// cue stored from an empty pad, an A-GAIN trim) is `Edit` instead.
    Playback,
}

pub trait Command {
    /// snake_case name, used as the MCP tool name and `tuneox run` argument.
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    const EFFECT: Effect;
    /// Acts on the audio engine (decks, mixer, preview player), whatever
    /// its effect class. The desktop app runs these on their own context so
    /// library work (an import) never delays a deck.
    const PLAYER: bool = false;
    type Input: DeserializeOwned + JsonSchema;
    type Output: Serialize + JsonSchema;

    fn run(ctx: &mut Context, input: Self::Input) -> Result<Self::Output>;
}

/// Progress of a long-running command.
#[derive(Debug, Clone, Serialize)]
pub struct Progress<'a> {
    pub stage: &'a str,
    pub done: u64,
    pub total: u64,
}

/// What a command runs against.
pub struct Context {
    pub library: Library,
    /// Where the library lives on disk, if it isn't in memory.
    pub library_path: Option<PathBuf>,
    /// The folder TuneOx keeps its own copies of music in: added files go to
    /// its `Collection` subfolder. `~/Music/TuneOx` (or `TUNEOX_MUSIC_DIR`)
    /// for a library on disk; `None` for one in memory, which adds files
    /// where they are.
    pub music_folder: Option<PathBuf>,
    progress: Box<dyn FnMut(&Progress) + Send>,
    /// The audio engine, once a deck command has started it.
    engine: Option<Engine>,
    /// Background writer for deck edits; without one they save at once.
    saver: Option<Saver>,
    /// Background analysis; without one, analysis runs in the command.
    analyzer: Option<Analyzer>,
    /// Inside a change set being applied or previewed: commands aren't
    /// recorded one by one, the whole set is one edit.
    pub(crate) batch: bool,
}

impl Context {
    pub fn new(library: Library, library_path: Option<PathBuf>) -> Self {
        let music_folder = library_path.as_ref().and_then(|_| {
            std::env::var_os("TUNEOX_MUSIC_DIR")
                .map(PathBuf::from)
                .or_else(|| dirs::audio_dir().map(|d| d.join("TuneOx")))
        });
        Self {
            library,
            library_path,
            music_folder,
            progress: Box::new(|_| {}),
            engine: None,
            saver: None,
            analyzer: None,
            batch: false,
        }
    }

    /// Saves deck edits on `saver`'s thread instead of in the command (the
    /// desktop does this; the CLI and MCP server save before returning).
    pub fn with_saver(mut self, saver: Saver) -> Self {
        self.saver = Some(saver);
        self
    }

    /// Runs `analyze_tracks` on `analyzer`'s threads (the desktop does this).
    pub fn with_analyzer(mut self, analyzer: Analyzer) -> Self {
        self.analyzer = Some(analyzer);
        self
    }

    /// Writes a deck edit to the library: queued with a saver, else now.
    pub(crate) fn save(&mut self, save: Save) -> Result<()> {
        match &self.saver {
            Some(saver) => saver.queue(save),
            // A grid edit's command is already being recorded.
            None if matches!(save, Save::SetGrid { .. }) => save.apply(&self.library)?,
            None => save.apply_recorded(&self.library)?,
        }
        Ok(())
    }

    /// Waits for queued deck edits to reach the library.
    pub fn flush_saves(&self) {
        if let Some(saver) = &self.saver {
            saver.flush();
        }
    }

    /// The deck edits still on their way to the library, to wait for without
    /// holding this context.
    pub fn pending_saves(&self) -> Option<PendingSaves> {
        self.saver.as_ref().map(Saver::pending)
    }

    /// Waits for the deck edits queued for one track.
    pub fn flush_saves_for(&self, track: tuneox_core::TrackId) {
        if let Some(saver) = &self.saver {
            saver.flush_track(track);
        }
    }

    /// Uses `engine` for deck commands instead of opening the default audio
    /// output on first use: an offline engine in tests, or one shared with
    /// another context.
    pub fn with_engine(mut self, engine: Engine) -> Self {
        self.engine = Some(engine);
        self
    }

    /// The audio engine, started on the default output device the first
    /// time it's needed, so the CLI and MCP server only open a device when
    /// asked to play.
    pub fn engine(&mut self) -> Result<&Engine> {
        if self.engine.is_none() {
            let engine = Engine::start_with(audio_device::saved(self))?;
            sampler::restore(self, &engine);
            self.engine = Some(engine);
        }
        Ok(self.engine.as_ref().expect("just started"))
    }

    /// The audio engine if it's running.
    pub fn running_engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    pub fn on_progress(mut self, report: impl FnMut(&Progress) + Send + 'static) -> Self {
        self.set_progress(report);
        self
    }

    /// Replaces the progress handler, e.g. to route one call's progress to
    /// the client that made it.
    pub fn set_progress(&mut self, report: impl FnMut(&Progress) + Send + 'static) {
        self.progress = Box::new(report);
    }

    fn progress(&mut self, stage: &str, done: u64, total: u64) {
        (self.progress)(&Progress { stage, done, total });
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unknown command: {0}")]
    UnknownCommand(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error(transparent)]
    Library(#[from] tuneox_library::Error),
    #[error(transparent)]
    MasterDb(#[from] tuneox_pioneer::masterdb::Error),
    #[error(transparent)]
    Audio(#[from] tuneox_audio::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// A command's name, description, effect and schemas, as the CLI and MCP
/// server publish them.
#[derive(Debug, Clone, Serialize)]
pub struct CommandInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub effect: Effect,
    /// Acts on the audio engine (see [`Command::PLAYER`]).
    pub player: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

fn info<C: Command>() -> CommandInfo {
    CommandInfo {
        name: C::NAME,
        description: C::DESCRIPTION,
        effect: C::EFFECT,
        player: C::PLAYER,
        input_schema: schema::<C::Input>(),
        output_schema: schema::<C::Output>(),
    }
}

/// JSON Schema 2020-12 with every definition inlined: some MCP clients and
/// models handle `$ref` poorly.
fn schema<T: JsonSchema>() -> Value {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>();
    serde_json::to_value(schema).expect("schemas serialize")
}

fn validate<C: Command>(input: Value) -> Result<()> {
    let input = match input {
        Value::Null => Value::Object(Default::default()),
        other => other,
    };
    serde_json::from_value::<C::Input>(input)
        .map(|_| ())
        .map_err(|e| Error::InvalidInput(e.to_string()))
}

fn run_typed<C: Command>(ctx: &mut Context, input: Value) -> Result<Value> {
    let input = match input {
        Value::Null => Value::Object(Default::default()),
        other => other,
    };
    let input: C::Input =
        serde_json::from_value(input).map_err(|e| Error::InvalidInput(e.to_string()))?;
    // Every edit is recorded so it can be undone, whoever made it. Deck
    // commands save through their own path, which records (`Save`).
    let record = matches!(C::EFFECT, Effect::Edit | Effect::Destructive)
        && !ctx.batch
        && !C::PLAYER
        && !undo::UNRECORDED.contains(&C::NAME);
    // SAFETY: finished below, while `ctx.library` is still alive.
    let recording = if record {
        Some(unsafe { ctx.library.record() }?)
    } else {
        None
    };
    // What the decks show from the library, to update after the edit.
    let decks_before = match ctx.running_engine() {
        Some(engine) if C::EFFECT != Effect::Read && !C::PLAYER => {
            Some(decks::deck_views(engine, &ctx.library))
        }
        _ => None,
    };
    let output = C::run(ctx, input);
    if let (Some(before), Some(engine)) = (&decks_before, ctx.running_engine()) {
        decks::push_deck_views(engine, &ctx.library, before);
    }
    if let Some(recording) = recording {
        // New genres, keys and so on get their playlist, as part of the edit.
        ctx.library.refresh_smart_folders(true)?;
        // A command that failed part way still keeps what it changed undoable.
        ctx.library.finish(recording, C::NAME)?;
    }
    let output = output?;
    if C::EFFECT != Effect::Read {
        events::publish(C::NAME);
    }
    Ok(serde_json::to_value(output).expect("outputs serialize"))
}

macro_rules! registry {
    ($($command:ty),* $(,)?) => {
        /// Every command, in the order front ends should list them.
        pub fn catalog() -> Vec<CommandInfo> {
            vec![$(info::<$command>()),*]
        }

        /// Checks JSON input for a command without running it.
        pub fn validate_json(name: &str, input: Value) -> Result<()> {
            $(
                if name == <$command as Command>::NAME {
                    return validate::<$command>(input);
                }
            )*
            Err(Error::UnknownCommand(name.to_string()))
        }

        /// Runs a command by name with JSON input and returns JSON output.
        pub fn run_json(ctx: &mut Context, name: &str, input: Value) -> Result<Value> {
            $(
                if name == <$command as Command>::NAME {
                    return run_typed::<$command>(ctx, input);
                }
            )*
            Err(Error::UnknownCommand(name.to_string()))
        }
    };
}

registry![
    LibrarySummary,
    SubscribeEvents,
    ListPlaylists,
    GetPlaylist,
    CreatePlaylist,
    RenamePlaylist,
    MovePlaylist,
    DeletePlaylist,
    AddToPlaylist,
    RemoveFromPlaylist,
    ReorderPlaylist,
    MergePlaylists,
    GroupIntoPlaylists,
    SetPlaylistTracks,
    ImportM3u,
    ExportPlaylistFile,
    SearchTracks,
    ListTracks,
    GetTrack,
    GetBeatGrid,
    GetWaveform,
    GetPhrases,
    GetArtwork,
    ImportRekordbox,
    ImportRekordboxXml,
    ExportRekordboxXml,
    CreateSmartPlaylist,
    UpdateSmartPlaylist,
    GetSmartPlaylist,
    AddFiles,
    AddFolder,
    SetWatchFolders,
    ImportAppleMusic,
    ScanWatchFolders,
    ConsolidateTracks,
    ReplaceTrackFile,
    UpdateTracks,
    RemoveTracks,
    AnalyzeTracks,
    SetAnalysisLock,
    AnalysisStatus,
    CancelAnalysis,
    ListTrash,
    RestoreFromTrash,
    EmptyTrash,
    ListDevices,
    ReadUsbLibrary,
    ImportUsbTracks,
    CopyUsbTracks,
    ExportUsb,
    CancelExport,
    SyncUsbSticks,
    ImportUsbChanges,
    ImportUsbLibrary,
    GetPlayerSettings,
    SetPlayerSettings,
    GetSettings,
    SetSettings,
    ListAudioDevices,
    SetAudioDevice,
    SetOutputRouting,
    RecordStart,
    RecordStop,
    RecordStatus,
    LinkEnable,
    LinkStatusCommand,
    DvsEnable,
    DvsCalibrate,
    SamplerLoad,
    SamplerPlay,
    SamplerSet,
    SamplerStatus,
    SamplerImportRekordbox,
    SequencerSet,
    SequencerStatus,
    SequencerSave,
    SequencerLoad,
    SequencerList,
    SequencerDelete,
    MergeFx,
    MergeFxSet,
    MergeFxSlotSet,
    MergeFxStatusCommand,
    PadPress,
    PadModesCommand,
    PadModeSet,
    PadFxBank,
    PadFxSet,
    DeckSlice,
    DrumStatus,
    DrumSlotLoad,
    DrumCapture,
    DrumSwap,
    DrumSet,
    DrumFx,
    DrumPresetList,
    DrumPresetSave,
    DrumPresetLoad,
    DrumPresetDelete,
    GetVocalRegions,
    DetectVocals,
    AutomixStart,
    AutomixStop,
    MixPointLink,
    GenerateCues,
    GetTagList,
    SetTagList,
    SetStemCue,
    AutomixSet,
    ListMidiDevices,
    LoadControllerMapping,
    MidiLearn,
    SeparateStems,
    StemsStatus,
    DeckStemSet,
    SuggestTracks,
    SetPhrases,
    DetectPhrases,
    RelatedTracks,
    SaveRelatedTracksRule,
    ListMissingFiles,
    RelocateTracks,
    AutoRelocate,
    BackupLibrary,
    RestoreLibrary,
    FindDuplicateTracks,
    MergeDuplicateTracks,
    FindDuplicatePlaylists,
    CreateDevicePlaylist,
    RenameDevicePlaylist,
    MoveDevicePlaylist,
    DeleteDevicePlaylist,
    DeleteDeviceTracks,
    ClearDevice,
    AddToDevicePlaylist,
    RemoveFromDevicePlaylist,
    UndoDeviceEdit,
    SaveToStick,
    ImportUsbHistory,
    ListHistory,
    GetHistory,
    ListMyTags,
    GetMyTagTracks,
    GetTracksMyTags,
    CreateMyTag,
    RenameMyTag,
    MoveMyTag,
    DeleteMyTag,
    TagTracks,
    UntagTracks,
    Undo,
    Redo,
    ListHistoryOfEdits,
    ReadFileTags,
    WriteFileTags,
    ReloadTags,
    FindTracksWithoutArtwork,
    SetArtwork,
    CheckAudioQuality,
    ListTrackIssues,
    DismissTrackIssues,
    StageChanges,
    GetChangeSet,
    ListChangeSets,
    ApplyChangeSet,
    DiscardChangeSet,
    GridSetDownbeat,
    GridShift,
    GridSetBpm,
    GridDouble,
    GridHalve,
    GridStretch,
    GridShiftBars,
    SetBeatGrid,
    SetCueColor,
    SetCueComment,
    SetActiveLoop,
    SetCues,
    ConvertCues,
    CopyCues,
    ListHotCueBankLists,
    CreateHotCueBankList,
    AddToHotCueBankList,
    RemoveFromHotCueBankList,
    DeckLoadHotCueBank,
    ImportUsbCues,
    DeckLoad,
    DeckPlay,
    DeckPause,
    DeckCue,
    DeckHotCue,
    DeckHotCueDelete,
    DeckMemoryCue,
    DeckMemoryCueSet,
    DeckMemoryCueDelete,
    DeckSeek,
    DeckScrub,
    DeckBeatJump,
    DeckLoop,
    DeckLoopIn,
    DeckLoopOut,
    DeckReloop,
    DeckLoopResize,
    DeckLoopExit,
    DeckSetTempo,
    DeckSetBpm,
    DeckTempoReset,
    DeckSetTempoRange,
    DeckPitchBend,
    DeckSync,
    DeckSetMaster,
    DeckSetQuantize,
    DeckSetMasterTempo,
    DeckKeyShift,
    DeckKeySync,
    DeckSlip,
    DeckReverse,
    DeckBrake,
    DeckLoopRoll,
    PlayerSetHotCueGate,
    PlayerSetSmartCue,
    PlayerSetAutoCue,
    PlayerSetHotCueAutoLoad,
    PlayerSetQuantizeValue,
    PlayerSetSyncPhase,
    MixerSet,
    FxSetColor,
    FxSet,
    FxEnable,
    DeckFxSet,
    FxRelease,
    MixerSetCue,
    PreviewPlay,
    PreviewStop,
    GetPlayerStatus,
    ConvertFiles,
    SplitAudioFile,
    NormalizeAudioFile,
    ProcessRecording,
    GetTrackEdit,
    SetTrackEdit,
    ClearTrackEdit,
    RenderEdit,
    LinkExportStart,
    LinkExportStop,
    LinkExportStatus,
    ListCensors,
    AddCensor,
    RemoveCensor,
    DeckCensor,
    SetPlaylistColor,
    GetPlaylistArtwork,
    ListDirectory,
    PreviewFile,
    BackupUsb,
    ListUsbBackups,
    RestoreUsb,
];
