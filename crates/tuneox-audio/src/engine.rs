//! The engine handle: what the command layer and the desktop app hold.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tuneox_core::{BeatGrid, Cue, TrackId};

use crate::core::{Control, Core, Garbage, MixerUpdate, Snapshot};
use crate::deck::{
    DECKS, HOT_CUES, HotCue, LoadedTrack, Loop, MAX_BPM, MAX_LOOP_BEATS, MAX_SAVED_MEMORY_CUES,
    MEMORY_CUES, MIN_BPM, MIN_LOOP_BEATS, MemoryTarget, ScrubPhase,
};
use crate::events::EventPump;
use crate::grid::Grid;
use crate::mixer::{AUTO_GAIN_MAX_DB, AUTO_GAIN_MIN_DB, MixerSettings};
use crate::output::{self, OutputChoice, OutputMessage};
use crate::pcm::TrackPcm;
use crate::preview::PreviewTrack;
use crate::state::{
    BendDirection, ChannelState, DeckState, EngineEvent, HotCueState, LoopState, MemoryCueState,
    MixerState, OutputInfo, PlayerStatus, PreviewState, SyncMode, SyncPhase,
};
use crate::{Error, Result};

/// Commands that can wait in the queue before the audio thread takes them.
/// How often automix checks the decks.
const AUTOMIX_TICK: Duration = Duration::from_millis(20);
const QUEUE: usize = 256;
/// How long a command waits for the audio thread to apply it.
const COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a command waits while the output device is still opening.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the event thread looks for changes.
pub(crate) const EVENT_POLL: Duration = Duration::from_millis(5);
/// Output rate of the offline engine unless told otherwise.
pub const OFFLINE_SAMPLE_RATE: u32 = 48_000;

/// Valid tempo fader ranges in percent (100 = WIDE).
pub const TEMPO_RANGES: [f64; 4] = [6.0, 10.0, 16.0, 100.0];

/// Quantize resolutions in beats (rekordbox EXPORT's "Quantize Beat Value":
/// 1/8, 1/4, 1/2, 1 beat).
pub const QUANTIZE_BEAT_VALUES: [f64; 4] = [0.125, 0.25, 0.5, 1.0];

/// Where a deck's audio comes from.
#[derive(Debug, Clone)]
pub enum Source {
    /// An audio file, decoded on a background thread.
    File(PathBuf),
    /// Interleaved samples in −1…1, e.g. generated audio in tests.
    Samples {
        sample_rate: u32,
        channels: usize,
        samples: Vec<f32>,
    },
}

/// A track to load onto a deck.
#[derive(Debug, Clone)]
pub struct LoadRequest {
    pub track_id: Option<TrackId>,
    pub source: Source,
    pub beat_grid: Option<BeatGrid>,
    /// Hot cues load onto pads A–P; memory cues and loops can be called
    /// with `memory_cue`.
    pub cues: Vec<Cue>,
    /// Used for a steady beat grid if the track has none.
    pub bpm: Option<f64>,
    /// Helps size decode storage for files that don't state their length.
    pub duration_secs: Option<f64>,
    /// The track's auto gain (rekordbox analyses one per track); 0 dB if
    /// `None`.
    pub auto_gain_db: Option<f32>,
}

/// A track for the browser's preview player.
#[derive(Debug, Clone)]
pub struct PreviewRequest {
    pub track_id: Option<TrackId>,
    pub source: Source,
    /// Where to start, in microseconds from the start of the track.
    pub position_us: i64,
    /// Helps size decode storage for files that don't state their length.
    pub duration_secs: Option<f64>,
    /// The track's auto gain; 0 dB if `None`.
    pub auto_gain_db: Option<f32>,
}

/// What a scrub command does (`deck_scrub`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrubAction {
    /// Hand on the record: a playing deck slows to a stop unless dragged.
    Start,
    /// Drag to a position.
    Move,
    /// Let go: play on if the deck was playing, else rest there.
    End,
}

/// The audio engine: four decks and a mixer. Cheap to clone; every clone
/// controls the same engine, which stops when the last one is dropped.
#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    output: Option<Mutex<mpsc::Sender<OutputMessage>>>,
    recording: Mutex<Option<crate::record::Writer>>,
    pub(crate) automix: Mutex<crate::automix::Automix>,
    /// The Ableton Link instance, once Link has been turned on.
    pub(crate) link: Mutex<Option<std::sync::Arc<rusty_link::AblLink>>>,
    pub(crate) dvs: Mutex<crate::dvs::EngineDvs>,
}

pub(crate) enum Clock {
    Real(Instant),
    /// Offline: time is what's been rendered.
    Virtual,
}

#[derive(Default)]
struct DeckMeta {
    load_id: u64,
    track_id: Option<TrackId>,
    path: Option<PathBuf>,
    pcm: Option<Arc<TrackPcm>>,
    stems: Option<Arc<crate::deck::Stems>>,
    has_grid: bool,
    /// The beat grid loaded with the track, or set by a grid edit since.
    beat_grid: Option<BeatGrid>,
    /// Colour and comment of the library cues loaded with the track, by
    /// [`HotCue::tag`] − 1. Strings stay here, off the audio thread.
    cue_meta: Vec<CueMeta>,
    /// The censor regions on the deck, as last set.
    censors: Vec<crate::CensorState>,
    censor_off: bool,
}

#[derive(Debug, Clone, Default)]
struct CueMeta {
    color: Option<u8>,
    comment: Option<String>,
}

/// A sample for a sampler slot.
pub struct SamplerRequest {
    pub track_id: Option<TrackId>,
    pub source: Source,
    /// The sample's BPM, for sync.
    pub bpm: Option<f64>,
    pub duration_secs: Option<f64>,
}

/// Audio for a drum slot: `beats` (up to 32) from `first_beat` seconds in,
/// at `bpm`.
pub struct DrumRequest {
    pub track_id: Option<TrackId>,
    pub source: Source,
    pub bpm: f64,
    pub first_beat: f64,
    pub beats: f64,
    /// What the slot shows, e.g. the track's title.
    pub label: String,
}

/// Where a drum slot's audio came from.
#[derive(
    Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct DrumSource {
    pub track_id: Option<TrackId>,
    pub path: Option<String>,
    pub label: String,
    /// Seconds into the audio where the loop starts.
    #[serde(default)]
    pub first_beat: f64,
    #[serde(default)]
    pub bpm: f64,
    #[serde(default)]
    pub beats: f64,
}

/// A deck's GROOVE CIRCUIT: the engine's state and each slot's source.
#[derive(Debug, Clone, PartialEq, serde::Serialize, schemars::JsonSchema)]
pub struct GrooveStatus {
    /// 1–4.
    pub deck: u8,
    #[serde(flatten)]
    pub state: crate::GrooveState,
    /// Slots 1–8 (A1–A4, B1–B4); null when empty.
    pub sources: Vec<Option<DrumSource>>,
}

#[derive(Default)]
struct SlotMeta {
    track_id: Option<TrackId>,
    path: Option<PathBuf>,
    bpm: Option<f64>,
    pcm: Option<Arc<TrackPcm>>,
}

#[derive(Default)]
pub(crate) struct PreviewMeta {
    pub load_id: u64,
    track_id: Option<TrackId>,
    path: Option<PathBuf>,
    pcm: Option<Arc<TrackPcm>>,
    gain_db: f32,
}

type EventHandler = Box<dyn Fn(&EngineEvent) + Send>;

pub(crate) struct Shared {
    pub core: Mutex<Core>,
    pub commands: Mutex<(u64, rtrb::Producer<(u64, Control)>)>,
    state: Mutex<triple_buffer::Output<Snapshot>>,
    garbage: Mutex<rtrb::Consumer<Garbage>>,
    decks: Mutex<[DeckMeta; DECKS]>,
    pub preview: Mutex<PreviewMeta>,
    sampler: Mutex<[SlotMeta; crate::SAMPLER_SLOTS]>,
    grooves: Mutex<[[Option<DrumSource>; crate::DRUM_SLOTS]; DECKS]>,
    pub clock: Clock,
    pub output_info: Mutex<Option<OutputInfo>>,
    /// Output latency the device last reported, in microseconds.
    pub latency_us: AtomicU64,
    handler: Mutex<Option<EventHandler>>,
    pump: Mutex<EventPump>,
    pub shutdown: AtomicBool,
    /// The audio callback (or the silent fallback) is running.
    pub output_ready: AtomicBool,
    /// The core's output rate, readable without touching the core (which
    /// only the audio thread may lock while a stream runs).
    pub device_rate: AtomicU32,
    /// The output to open (`set_output`).
    pub choice: Mutex<OutputChoice>,
    /// Timecode readings for DVS decks (also held by the core).
    pub dvs: Arc<crate::dvs::Bus>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing holding these locks can leave the data inconsistent.
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn new(device_rate: u32, clock: Clock) -> Arc<Self> {
        let (command_tx, command_rx) = rtrb::RingBuffer::new(QUEUE);
        // Room for everything the queued commands could replace.
        let (garbage_tx, garbage_rx) = rtrb::RingBuffer::new(QUEUE * 2 + 8);
        let (state_tx, state_rx) = triple_buffer::triple_buffer(&Snapshot::default());
        let core = Core::new(device_rate, command_rx, garbage_tx, state_tx);
        let dvs = core.dvs.clone();
        Arc::new(Self {
            dvs,
            core: Mutex::new(core),
            commands: Mutex::new((0, command_tx)),
            state: Mutex::new(state_rx),
            garbage: Mutex::new(garbage_rx),
            decks: Mutex::new(Default::default()),
            preview: Mutex::new(PreviewMeta::default()),
            sampler: Mutex::new(Default::default()),
            grooves: Mutex::new(Default::default()),
            clock,
            output_info: Mutex::new(None),
            latency_us: AtomicU64::new(0),
            handler: Mutex::new(None),
            pump: Mutex::new(EventPump::default()),
            shutdown: AtomicBool::new(false),
            output_ready: AtomicBool::new(false),
            device_rate: AtomicU32::new(device_rate),
            choice: Mutex::new(OutputChoice::default()),
        })
    }

    pub(crate) fn now_ms(&self) -> f64 {
        match self.clock {
            Clock::Real(origin) => origin.elapsed().as_secs_f64() * 1000.0,
            Clock::Virtual => lock(&self.core).rendered_ms(),
        }
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        *lock(&self.state).read()
    }

    pub(crate) fn collect_garbage(&self) {
        let mut garbage = lock(&self.garbage);
        while garbage.pop().is_ok() {}
    }

    /// Looks for state changes and sends events to the handler.
    pub(crate) fn pump_events(&self) -> Vec<EngineEvent> {
        let snapshot = self.snapshot();
        let decks = std::array::from_fn(|d| self.deck_state(&snapshot, d));
        let mixer = mixer_state(&snapshot.mixer);
        let preview = self.preview_state(&snapshot);
        let now = self.now_ms();
        let events = lock(&self.pump).poll(&snapshot, decks, mixer, preview, now);
        if !events.is_empty()
            && let Some(handler) = lock(&self.handler).as_ref()
        {
            for event in &events {
                handler(event);
            }
        }
        events
    }

    fn deck_state(&self, snapshot: &Snapshot, deck: usize) -> DeckState {
        let meta = lock(&self.decks);
        let meta = &meta[deck];
        let s = &snapshot.decks[deck];
        let mut state = DeckState::empty(deck as u8 + 1);
        let us = |seconds: f64| (seconds * 1e6).round() as i64;
        state.at_ms = snapshot.at_ms;
        state.tempo_percent = s.tempo_percent;
        state.tempo_range = s.tempo_range;
        state.sync_mode = s.sync;
        state.master = s.master;
        state.quantize = s.quantize;
        state.master_tempo = s.key_lock;
        state.key_shift = s.key_shift;
        state.stems = s.stems.then_some(s.stem_gains);
        state.slip = s.slip;
        state.reverse = s.reverse;
        state.slip_position_us = s.slip_position.map(us);
        state.loop_roll = s.rolling;
        state.braking = s.braking;
        state.censor_off = meta.censor_off;
        let Some(pcm) = meta.pcm.as_ref() else {
            return state;
        };
        state.track_id = meta.track_id;
        state.loading = !pcm.is_done();
        state.error = pcm.error().map(str::to_string);
        state.duration_us = us(pcm.duration_secs());
        if s.load_id != meta.load_id {
            // The audio thread hasn't taken the new track yet.
            state.loading = true;
            return state;
        }
        state.playing = s.playing;
        state.position_us = us(s.position);
        state.rate = s.rate;
        state.bpm = s.bpm;
        state.original_bpm = s.original_bpm;
        state.pitch_bend = match s.bend {
            b if b < 0 => Some(BendDirection::Back),
            b if b > 0 => Some(BendDirection::Forward),
            _ => None,
        };
        state.cue_us = s.cue.map(us);
        state.cue_hot_cue = s.cue_hot_cue;
        let loop_state = |lp: Loop, beats: Option<f64>| LoopState {
            start_us: us(lp.start),
            end_us: us(lp.end),
            beats,
        };
        state.active_loop = s.active_loop.map(|lp| loop_state(lp, s.active_loop_beats));
        state.last_loop = s.last_loop.map(|lp| loop_state(lp, s.last_loop_beats));
        state.loop_in_us = s.loop_in.map(us);
        state.scrubbing = s.scrubbing;
        state.censors = meta.censors.clone();
        // Colours and comments join the cues here, off the audio thread.
        let info = |cue: &HotCue| {
            (cue.tag as usize)
                .checked_sub(1)
                .and_then(|i| meta.cue_meta.get(i))
                .cloned()
                .unwrap_or_default()
        };
        state.memory_cues = s
            .memory_cues
            .iter()
            .flatten()
            .enumerate()
            .map(|(index, cue)| {
                let CueMeta { color, comment } = info(cue);
                MemoryCueState {
                    index: index as u8,
                    start_us: us(cue.start),
                    end_us: cue.end.map(us),
                    color,
                    comment,
                    active_loop: cue.active,
                }
            })
            .collect();
        state.hot_cues = s
            .hot_cues
            .iter()
            .enumerate()
            .filter_map(|(slot, cue)| {
                cue.map(|cue| {
                    let CueMeta { color, comment } = info(&cue);
                    HotCueState {
                        slot: slot as u8,
                        start_us: us(cue.start),
                        end_us: cue.end.map(us),
                        color,
                        comment,
                    }
                })
            })
            .collect();
        state
    }

    fn preview_state(&self, snapshot: &Snapshot) -> PreviewState {
        let meta = lock(&self.preview);
        let s = &snapshot.preview;
        let mut state = PreviewState::idle();
        state.at_ms = snapshot.at_ms;
        let Some(pcm) = meta.pcm.as_ref() else {
            return state;
        };
        state.track_id = meta.track_id;
        state.loading = !pcm.is_done();
        state.error = pcm.error().map(str::to_string);
        state.duration_us = (pcm.duration_secs() * 1e6).round() as i64;
        state.auto_gain_db = meta.gain_db;
        if s.load_id != meta.load_id {
            // The audio thread hasn't taken the new track yet.
            state.loading = true;
            return state;
        }
        state.playing = s.playing;
        state.position_us = (s.position * 1e6).round() as i64;
        state.rate = if s.playing && !s.stalled { 1.0 } else { 0.0 };
        state
    }
}

/// Hot cues by slot and memory cues in position order from library cues,
/// tagged with their index + 1 in the returned colour/comment table.
fn cue_tables(
    cues: &[Cue],
) -> (
    [Option<HotCue>; HOT_CUES],
    [Option<HotCue>; MEMORY_CUES],
    Vec<CueMeta>,
) {
    let mut meta = Vec::with_capacity(cues.len());
    let mut tagged = |c: &Cue| {
        meta.push(CueMeta {
            color: c.color,
            comment: c.comment.clone(),
        });
        let start = c.start_us.max(0) as f64 / 1e6;
        let end = c.end_us.map(|e| e as f64 / 1e6).filter(|&e| e > start);
        HotCue {
            start,
            end,
            tag: meta.len() as u32,
            active: c.active_loop && c.hot_cue.is_none() && end.is_some(),
        }
    };
    let mut hot_cues = [None; HOT_CUES];
    let mut memory: Vec<HotCue> = Vec::new();
    for c in cues {
        match c.hot_cue {
            Some(slot) if (slot as usize) < HOT_CUES => hot_cues[slot as usize] = Some(tagged(c)),
            Some(_) => {}
            None => memory.push(tagged(c)),
        }
    }
    memory.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut memory_cues = [None; MEMORY_CUES];
    for (slot, cue) in memory_cues.iter_mut().zip(memory) {
        *slot = Some(cue);
    }
    (hot_cues, memory_cues, meta)
}

/// Audio of `path` the engine already holds (decoded or decoding) on a deck
/// or in the preview player, so loading it again is instant.
fn already_decoded<'a>(
    path: Option<&std::path::Path>,
    sources: impl IntoIterator<Item = (&'a Option<PathBuf>, &'a Option<Arc<TrackPcm>>)>,
) -> Option<Arc<TrackPcm>> {
    let path = path?;
    sources.into_iter().find_map(|(p, pcm)| {
        pcm.as_ref()
            .filter(|pcm| p.as_deref() == Some(path) && !pcm.cancelled() && pcm.error().is_none())
            .cloned()
    })
}

/// Starts decoding a source (or wraps generated samples).
fn decode_source(source: &Source, duration_secs: Option<f64>) -> Arc<TrackPcm> {
    match source {
        Source::File(path) => {
            let pcm = Arc::new(TrackPcm::default());
            crate::decode::spawn(path.clone(), pcm.clone(), duration_secs);
            pcm
        }
        Source::Samples {
            sample_rate,
            channels,
            samples,
        } => Arc::new(TrackPcm::from_samples(*sample_rate, *channels, samples)),
    }
}

/// A deck cue as a library cue (no colour or comment: stored on the deck).
fn library_cue(cue: &HotCue, hot_cue: Option<u8>) -> Cue {
    let us = |seconds: f64| (seconds * 1e6).round() as i64;
    Cue {
        hot_cue,
        start_us: us(cue.start),
        end_us: cue.end.map(us),
        color: None,
        comment: None,
        active_loop: false,
    }
}

pub(crate) fn mixer_state(settings: &MixerSettings) -> MixerState {
    let channel = |deck: usize| {
        let c = settings.channels[deck];
        ChannelState {
            deck: deck as u8 + 1,
            volume: c.volume,
            eq_low: c.eq_db[0],
            eq_mid: c.eq_db[1],
            eq_high: c.eq_db[2],
            kill_low: c.kill[0],
            kill_mid: c.kill[1],
            kill_high: c.kill[2],
            auto_gain_db: c.auto_gain_db,
            color_fx: c.color_fx,
            color: c.color,
            cue: c.cue,
            deck_fx: c.deck_fx,
        }
    };
    MixerState {
        channels: std::array::from_fn(channel),
        crossfader: settings.crossfader,
        master_volume: settings.master_volume,
        beat_fx: settings.beat_fx,
        cue_mix: settings.cue_mix,
        phones_level: settings.phones_level,
        booth_level: settings.booth_level,
    }
}

impl Engine {
    /// Starts the engine on the default output device, on its own thread.
    /// Returns without waiting for the device to open; the first commands
    /// wait for it instead. If no device can be opened the engine runs
    /// silently on a timer (see [`OutputInfo::error`]) so decks still work.
    pub fn start() -> Result<Engine> {
        Self::start_with(OutputChoice::default())
    }

    /// Starts the engine on a chosen output (see [`Engine::set_output`]).
    pub fn start_with(choice: OutputChoice) -> Result<Engine> {
        let shared = Shared::new(OFFLINE_SAMPLE_RATE, Clock::Real(Instant::now()));
        *lock(&shared.choice) = choice;
        let (output, output_thread) = output::start(shared.clone())?;
        let events = std::thread::Builder::new()
            .name("tuneox-audio-events".into())
            .spawn({
                let shared = shared.clone();
                move || {
                    while !shared.shutdown.load(Ordering::Relaxed) {
                        std::thread::sleep(EVENT_POLL);
                        shared.pump_events();
                        shared.collect_garbage();
                    }
                }
            })
            .map_err(|e| Error::Output(format!("couldn't start the event thread: {e}")))?;
        let engine = Engine {
            inner: Arc::new(Inner {
                shared,
                threads: Mutex::new(vec![output_thread, events]),
                output: Some(Mutex::new(output)),
                recording: Mutex::new(None),
                automix: Mutex::default(),
                link: Mutex::default(),
                dvs: Mutex::default(),
            }),
        };
        // Automix's clock. Detached: it holds the engine only for a tick
        // and ends once the engine's gone.
        let weak = Arc::downgrade(&engine.inner);
        std::thread::Builder::new()
            .name("tuneox-automix".into())
            .spawn(move || {
                while let Some(inner) = weak.upgrade() {
                    Engine { inner }.automix_tick();
                    std::thread::sleep(AUTOMIX_TICK);
                }
            })
            .map_err(|e| Error::Output(format!("couldn't start the automix thread: {e}")))?;
        Ok(engine)
    }

    /// An engine without a device, for tests and offline rendering. Time
    /// only moves when [`Engine::render`] is called, and commands apply
    /// immediately.
    pub fn offline(sample_rate: u32) -> Engine {
        Engine {
            inner: Arc::new(Inner {
                shared: Shared::new(sample_rate, Clock::Virtual),
                threads: Mutex::new(Vec::new()),
                output: None,
                recording: Mutex::new(None),
                automix: Mutex::default(),
                link: Mutex::default(),
                dvs: Mutex::default(),
            }),
        }
    }

    pub(crate) fn is_offline(&self) -> bool {
        matches!(self.inner.shared.clock, Clock::Virtual)
    }

    /// Offline engine only: renders interleaved stereo into `out` and moves
    /// time forward by its length. Deck states afterwards describe the end
    /// of what was rendered.
    pub fn render(&self, out: &mut [f32]) {
        assert!(self.is_offline(), "render() is for offline engines");
        {
            let mut core = lock(&self.inner.shared.core);
            let at_ms = core.rendered_ms();
            core.render_interleaved(out, at_ms);
            let now = core.rendered_ms();
            core.update(now);
        }
        self.inner.shared.collect_garbage();
        self.automix_tick();
    }

    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.inner.shared
    }

    /// Offline engine: checks for changes and returns the events the
    /// realtime engine would have sent (also given to the event handler).
    pub fn poll_events(&self) -> Vec<EngineEvent> {
        self.inner.shared.pump_events()
    }

    /// Calls `handler` from the engine's event thread for every event.
    /// Replaces any previous handler.
    pub fn on_event(&self, handler: impl Fn(&EngineEvent) + Send + 'static) {
        *lock(&self.inner.shared.handler) = Some(Box::new(handler));
    }

    /// The engine clock in milliseconds, the time base of `at_ms`.
    pub fn now_ms(&self) -> f64 {
        self.inner.shared.now_ms()
    }

    /// The output sample rate.
    /// Starts recording the master to `path` (24-bit; AIFF for `.aif`/`.aiff`,
    /// else WAV).
    pub fn record_start(&self, path: &std::path::Path) -> Result<crate::Recording> {
        let mut recording = lock(&self.inner.recording);
        if let Some(writer) = recording.as_ref() {
            return Err(Error::InvalidInput(format!(
                "already recording to {}",
                writer.status().path
            )));
        }
        let (tap, writer) = crate::record::start(path, self.sample_rate())?;
        self.send(Control::Record(Some(tap)))?;
        let status = writer.status();
        *recording = Some(writer);
        Ok(status)
    }

    /// Stops recording and finishes the file.
    pub fn record_stop(&self) -> Result<crate::Recording> {
        let writer = lock(&self.inner.recording)
            .take()
            .ok_or_else(|| Error::InvalidInput("not recording".into()))?;
        self.send(Control::Record(None))?;
        Ok(writer.finish(false))
    }

    fn slot_index(slot: u8) -> Result<usize> {
        match slot {
            1..=16 => Ok(slot as usize - 1),
            _ => Err(Error::InvalidInput(format!(
                "sampler slots are 1–16, not {slot}"
            ))),
        }
    }

    /// Loads a sample into a slot (stopping it), or empties it with `None`.
    pub fn sampler_load(
        &self,
        slot: u8,
        request: Option<SamplerRequest>,
    ) -> Result<crate::SamplerState> {
        let index = Self::slot_index(slot)?;
        let shared = &self.inner.shared;
        let (pcm, bpm) = {
            let decks = lock(&shared.decks);
            let mut slots = lock(&shared.sampler);
            let meta = &mut slots[index];
            *meta = SlotMeta::default();
            if let Some(request) = request {
                let path = match &request.source {
                    Source::File(path) => Some(path.clone()),
                    Source::Samples { .. } => None,
                };
                let pcm = already_decoded(path.as_deref(), decks.iter().map(|d| (&d.path, &d.pcm)))
                    .unwrap_or_else(|| decode_source(&request.source, request.duration_secs));
                *meta = SlotMeta {
                    track_id: request.track_id,
                    path,
                    bpm: request.bpm,
                    pcm: Some(pcm),
                };
            }
            (meta.pcm.clone(), meta.bpm)
        };
        self.send(Control::SamplerLoad {
            slot: index,
            pcm,
            bpm,
        })?;
        Ok(self.sampler())
    }

    /// Plays a slot from the top (retriggering it if it's playing), or stops it.
    pub fn sampler_play(&self, slot: u8, play: bool) -> Result<crate::SamplerState> {
        let slot = Self::slot_index(slot)?;
        self.send(Control::SamplerPlay { slot, play })?;
        Ok(self.sampler())
    }

    /// Changes a slot's settings, and/or the sampler volume.
    pub fn sampler_set(
        &self,
        slot: Option<u8>,
        edit: crate::SlotEdit,
        volume: Option<f32>,
    ) -> Result<crate::SamplerState> {
        if edit.gain.into_iter().chain(volume).any(|v| !v.is_finite()) {
            return Err(Error::InvalidInput("sampler levels must be numbers".into()));
        }
        let slot = match slot {
            Some(slot) => {
                let index = Self::slot_index(slot)?;
                let mut settings = self.inner.shared.snapshot().sampler.slots[index].0;
                edit.apply(&mut settings);
                Some((index, settings))
            }
            None if !edit.is_empty() => {
                return Err(Error::InvalidInput("say which slot (1–16)".into()));
            }
            None => None,
        };
        self.send(Control::SamplerSet { slot, volume })?;
        Ok(self.sampler())
    }

    pub fn sampler(&self) -> crate::SamplerState {
        let snapshot = self.inner.shared.snapshot().sampler;
        let slots = lock(&self.inner.shared.sampler);
        crate::SamplerState {
            volume: snapshot.volume,
            slots: slots
                .iter()
                .enumerate()
                .filter(|(_, m)| m.pcm.is_some())
                .map(|(i, m)| crate::SamplerSlotState {
                    slot: i as u8 + 1,
                    track_id: m.track_id,
                    path: m.path.as_ref().map(|p| p.display().to_string()),
                    bpm: m.bpm,
                    settings: snapshot.slots[i].0,
                    playing: snapshot.slots[i].1,
                })
                .collect(),
        }
    }

    /// The sampler sequencer: pattern, transport and settings.
    pub fn sequencer(&self) -> crate::SequencerState {
        self.inner.shared.snapshot().sequencer.into()
    }

    /// Changes the sequencer: record (which also plays), play/stop, pattern
    /// length (1, 2 or 4 bars), quantize (0 = off, else 1/8, 1/4, 1/2 or 1
    /// beat), a slot's mute, or erases a slot's hits (`Some(Some(slot))`)
    /// or all of them (`Some(None)`). `None` leaves a setting alone.
    #[allow(clippy::too_many_arguments, reason = "one optional setting each")]
    pub fn sequencer_set(
        &self,
        recording: Option<bool>,
        playing: Option<bool>,
        bars: Option<u8>,
        quantize_beats: Option<f64>,
        mute: Option<(u8, bool)>,
        erase: Option<Option<u8>>,
    ) -> Result<crate::SequencerState> {
        check_bars(bars)?;
        if let Some(q) = quantize_beats
            && ![0.0, 0.125, 0.25, 0.5, 1.0].contains(&q)
        {
            return Err(Error::InvalidInput(format!(
                "quantize is 0 (off), 0.125, 0.25, 0.5 or 1 beat, not {q}"
            )));
        }
        let update = crate::sequencer::SequencerUpdate {
            recording,
            playing,
            bars,
            quantize_beats,
            mute: mute
                .map(|(slot, m)| Self::slot_index(slot).map(|i| (i, m)))
                .transpose()?,
            erase: match erase {
                Some(Some(slot)) => Some(Some(Self::slot_index(slot)?)),
                Some(None) => Some(None),
                None => None,
            },
        };
        self.send(Control::Sequencer(update))?;
        Ok(self.sequencer())
    }

    /// Replaces the sequencer's pattern (e.g. a saved one), keeping the
    /// transport as it is.
    pub fn sequencer_pattern(
        &self,
        bars: u8,
        steps: &[crate::SequencerStep],
    ) -> Result<crate::SequencerState> {
        check_bars(Some(bars))?;
        if steps.len() > crate::SEQUENCER_STEPS {
            return Err(Error::InvalidInput(format!(
                "a pattern holds at most {} hits",
                crate::SEQUENCER_STEPS
            )));
        }
        let mut pattern = crate::sequencer::Pattern {
            bars,
            len: steps.len(),
            ..Default::default()
        };
        for (to, s) in pattern.steps.iter_mut().zip(steps) {
            if !(s.beat >= 0.0 && s.beat < bars as f64 * 4.0) {
                return Err(Error::InvalidInput(format!(
                    "beat {} is outside a {bars}-bar pattern",
                    s.beat
                )));
            }
            *to = crate::sequencer::Step {
                slot: Self::slot_index(s.slot)? as u8,
                beat: s.beat as f32,
            };
        }
        self.send(Control::SequencerPattern(pattern))?;
        Ok(self.sequencer())
    }

    /// The recording in progress, if any.
    pub fn recording(&self) -> Option<crate::Recording> {
        lock(&self.inner.recording).as_ref().map(|w| w.status())
    }

    pub fn sample_rate(&self) -> u32 {
        self.inner.shared.device_rate.load(Ordering::Relaxed)
    }

    /// Switches output device, buffer size or sample rate. Playing decks
    /// keep going; the sound drops out for the moment the device takes to
    /// open.
    pub fn set_output(&self, choice: OutputChoice) -> Result<()> {
        let routing = choice.routing;
        let old = std::mem::replace(&mut *lock(&self.inner.shared.choice), choice.clone());
        self.send(Control::Routing(routing))?;
        // Only a new device, buffer or rate needs the stream reopened.
        let device_changed = OutputChoice { routing, ..old } != choice;
        if let Some(output) = &self.inner.output
            && device_changed
        {
            let _ = lock(output).send(OutputMessage::Reopen);
        }
        Ok(())
    }

    pub fn output(&self) -> Option<OutputInfo> {
        let shared = &self.inner.shared;
        let mut info = lock(&shared.output_info).clone()?;
        if info.device.is_some() {
            info.latency_ms = shared.latency_us.load(Ordering::Relaxed) as f64 / 1000.0;
        }
        Some(info)
    }

    /// Queues a command and waits until the audio thread has applied it.
    pub(crate) fn send(&self, control: Control) -> Result<()> {
        let shared = &self.inner.shared;
        let seq = {
            let mut commands = lock(&shared.commands);
            let seq = commands.0 + 1;
            commands.1.push((seq, control)).map_err(|_| Error::Busy)?;
            commands.0 = seq;
            seq
        };
        if self.is_offline() {
            let mut core = lock(&shared.core);
            let now = core.rendered_ms();
            core.update(now);
        } else {
            let started = Instant::now();
            while shared.snapshot().applied_seq < seq {
                let limit = if shared.output_ready.load(Ordering::Acquire) {
                    COMMAND_TIMEOUT
                } else {
                    STARTUP_TIMEOUT
                };
                if started.elapsed() > limit {
                    return Err(Error::NotResponding);
                }
                std::thread::sleep(Duration::from_micros(250));
            }
        }
        shared.collect_garbage();
        Ok(())
    }

    fn deck_index(deck: u8) -> Result<usize> {
        match deck {
            1..=4 => Ok(deck as usize - 1),
            _ => Err(Error::InvalidDeck(deck)),
        }
    }

    fn require_track(&self, deck: u8) -> Result<usize> {
        let index = Self::deck_index(deck)?;
        if lock(&self.inner.shared.decks)[index].pcm.is_none() {
            return Err(Error::NoTrack(deck));
        }
        Ok(index)
    }

    fn require_grid(&self, deck: u8) -> Result<usize> {
        let index = self.require_track(deck)?;
        if !lock(&self.inner.shared.decks)[index].has_grid {
            return Err(Error::NoBeatGrid(deck));
        }
        Ok(index)
    }

    /// The current state of deck 1–4.
    pub fn deck(&self, deck: u8) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        let shared = &self.inner.shared;
        Ok(shared.deck_state(&shared.snapshot(), index))
    }

    /// Peak meters and the master limiter's gain reduction.
    pub fn levels(&self) -> crate::mixer::Levels {
        self.inner.shared.snapshot().levels
    }

    pub fn mixer(&self) -> MixerState {
        mixer_state(&self.inner.shared.snapshot().mixer)
    }

    pub fn status(&self) -> PlayerStatus {
        let shared = &self.inner.shared;
        let snapshot = shared.snapshot();
        PlayerStatus {
            running: true,
            decks: std::array::from_fn(|d| shared.deck_state(&snapshot, d)),
            mixer: mixer_state(&snapshot.mixer),
            hot_cue_gate: snapshot.hot_cue_gate,
            smart_cue: snapshot.smart_cue,
            auto_cue: snapshot.auto_cue,
            auto_cue_level_db: snapshot.auto_cue_level_db,
            hot_cue_auto_load: snapshot.hot_cue_auto_load,
            quantize_beats: snapshot.quantize_beats,
            sync_phase: if snapshot.sync_bars {
                SyncPhase::Bar
            } else {
                SyncPhase::Beat
            },
            preview: shared.preview_state(&snapshot),
            output: self.output(),
        }
    }

    pub(crate) fn default_mixer_state() -> MixerState {
        mixer_state(&MixerSettings::default())
    }

    /// Loads a track onto a deck, parked at 0:00 with no cue and no loop.
    /// Returns at once; the track decodes in the background (`loading` in
    /// the state) and can play as soon as audio is available. Loading the
    /// track that's on the other deck reuses its decoded audio. If the
    /// deck was sync master, master passes to the other deck.
    pub fn load(&self, deck: u8, request: LoadRequest) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        let shared = &self.inner.shared;
        let grid = request
            .beat_grid
            .as_ref()
            .and_then(|g| Grid::from_beats(&g.beats))
            .or_else(|| request.bpm.and_then(|bpm| Grid::constant(0.0, bpm)));
        let (hot_cues, memory_cues, cue_meta) = cue_tables(&request.cues);

        let (pcm, load_id) = {
            let mut decks = lock(&shared.decks);
            let path = match &request.source {
                Source::File(path) => Some(path.clone()),
                Source::Samples { .. } => None,
            };
            let (pcm, preview_pcm) = {
                let preview = lock(&shared.preview);
                let sources = decks
                    .iter()
                    .map(|d| (&d.path, &d.pcm))
                    .chain([(&preview.path, &preview.pcm)]);
                let pcm = already_decoded(path.as_deref(), sources)
                    .unwrap_or_else(|| decode_source(&request.source, request.duration_secs));
                (pcm, preview.pcm.clone())
            };
            let others: Vec<_> = (0..DECKS)
                .filter(|&d| d != index)
                .filter_map(|d| decks[d].pcm.clone())
                .collect();
            let meta = &mut decks[index];
            if let Some(old) = meta.pcm.take()
                && !others.iter().any(|o| Arc::ptr_eq(o, &old))
                && !preview_pcm.as_ref().is_some_and(|o| Arc::ptr_eq(o, &old))
                && !Arc::ptr_eq(&old, &pcm)
            {
                old.cancel();
            }
            meta.load_id += 1;
            meta.track_id = request.track_id;
            meta.path = path;
            meta.pcm = Some(pcm.clone());
            meta.stems = None;
            meta.has_grid = grid.is_some();
            meta.beat_grid = request.beat_grid.clone();
            meta.cue_meta = cue_meta;
            meta.censors.clear();
            (pcm, meta.load_id)
        };

        self.send(Control::Load {
            deck: index,
            track: LoadedTrack {
                load_id,
                pcm,
                grid: grid.map(Box::new),
                hot_cues,
                memory_cues,
                gain_db: request.auto_gain_db.unwrap_or(0.0),
            },
        })?;
        self.deck(deck)
    }

    /// Waits until a deck's track has finished decoding (or failed).
    pub fn wait_until_loaded(&self, deck: u8, timeout: Duration) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        let started = Instant::now();
        loop {
            let pcm = lock(&self.inner.shared.decks)[index].pcm.clone();
            if pcm.is_none_or(|p| p.is_done()) {
                return self.deck(deck);
            }
            if started.elapsed() > timeout {
                return Err(Error::NotResponding);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Sends a command for a deck that has a track and returns its state.
    fn on_track(&self, deck: u8, control: impl FnOnce(usize) -> Control) -> Result<DeckState> {
        let index = self.require_track(deck)?;
        self.send(control(index))?;
        self.deck(deck)
    }

    /// Sends a command for a deck whose track has a beat grid (or BPM).
    fn on_grid(&self, deck: u8, control: impl FnOnce(usize) -> Control) -> Result<DeckState> {
        let index = self.require_grid(deck)?;
        self.send(control(index))?;
        self.deck(deck)
    }

    /// Plays a Release FX over `beats`, ending with the deck paused.
    pub fn release(&self, deck: u8, kind: crate::ReleaseFx, beats: f64) -> Result<DeckState> {
        let beats = beats.clamp(0.25, 16.0);
        self.on_track(deck, |deck| Control::Release { deck, kind, beats })
    }

    /// A deck's drum slots.
    pub fn groove(&self, deck: u8) -> Result<GrooveStatus> {
        let d = Self::deck_index(deck)?;
        Ok(GrooveStatus {
            deck,
            state: self.inner.shared.snapshot().grooves[d],
            sources: lock(&self.inner.shared.grooves)[d].to_vec(),
        })
    }

    fn drum_slot(slot: u8) -> Result<usize> {
        match slot {
            1..=8 => Ok(slot as usize - 1),
            _ => Err(Error::InvalidInput(format!(
                "drum slot must be 1–8 (A1–A4, B1–B4), not {slot}"
            ))),
        }
    }

    /// Loads (or with `None` empties) drum slot 1–8. A playing slot can't
    /// be replaced.
    pub fn groove_load(
        &self,
        deck: u8,
        slot: u8,
        request: Option<DrumRequest>,
    ) -> Result<GrooveStatus> {
        let d = Self::deck_index(deck)?;
        let i = Self::drum_slot(slot)?;
        if self.inner.shared.snapshot().grooves[d].slots[i].playing {
            return Err(Error::InvalidInput(format!(
                "drum slot {slot} is playing; stop it first"
            )));
        }
        let (pcm, start, bpm, beats, source) = match request {
            None => (None, 0.0, 0.0, 0.0, None),
            Some(r) => {
                if !(r.bpm.is_finite()
                    && r.bpm > 0.0
                    && r.first_beat.is_finite()
                    && r.first_beat >= 0.0)
                {
                    return Err(Error::InvalidInput(
                        "a drum loop needs a tempo and a first beat".into(),
                    ));
                }
                if !(r.beats >= 1.0 && r.beats <= crate::MAX_DRUM_BEATS) {
                    return Err(Error::InvalidInput(format!(
                        "a drum loop is 1 to 32 beats, not {}",
                        r.beats
                    )));
                }
                let path = match &r.source {
                    Source::File(path) => Some(path.clone()),
                    Source::Samples { .. } => None,
                };
                let pcm = {
                    let decks = lock(&self.inner.shared.decks);
                    already_decoded(path.as_deref(), decks.iter().map(|d| (&d.path, &d.pcm)))
                        .unwrap_or_else(|| decode_source(&r.source, None))
                };
                let source = DrumSource {
                    track_id: r.track_id,
                    path: path.map(|p| p.display().to_string()),
                    label: r.label,
                    first_beat: r.first_beat,
                    bpm: r.bpm,
                    beats: r.beats,
                };
                (Some(pcm), r.first_beat, r.bpm, r.beats, Some(source))
            }
        };
        lock(&self.inner.shared.grooves)[d][i] = source;
        self.send(Control::GrooveLoad {
            deck: d,
            slot: i,
            pcm,
            start,
            bpm,
            beats,
        })?;
        self.groove(deck)
    }

    /// Starts drum slot 1–8 locked to the deck's bars, or stops it. The deck
    /// must be playing with a beat grid.
    pub fn groove_play(&self, deck: u8, slot: u8, play: bool) -> Result<GrooveStatus> {
        let i = Self::drum_slot(slot)?;
        if play {
            self.require_grid(deck)?;
            if !self.groove(deck)?.state.slots[i].loaded {
                return Err(Error::InvalidInput(format!("drum slot {slot} is empty")));
            }
            if !self.deck(deck)?.playing {
                return Err(Error::InvalidInput(format!("deck {deck} isn't playing")));
            }
        }
        self.send(Control::GroovePlay {
            deck: Self::deck_index(deck)?,
            slot: i,
            play,
        })?;
        self.groove(deck)
    }

    /// The `beats` from the bar the deck's playhead is in, as interleaved
    /// stereo: the drums stem, or the whole track. Returns (sample rate,
    /// samples, BPM).
    pub fn groove_capture(
        &self,
        deck: u8,
        beats: usize,
        drums: bool,
    ) -> Result<(u32, Vec<f32>, f64)> {
        let d = self.require_grid(deck)?;
        let pos_us = self.deck(deck)?.position_us;
        let (pcm, grid) = {
            let decks = lock(&self.inner.shared.decks);
            let meta = &decks[d];
            let pcm = if drums {
                let Some(stems) = &meta.stems else {
                    return Err(Error::InvalidInput(format!(
                        "deck {deck} has no stems; run Separate stems first"
                    )));
                };
                stems[1].clone()
            } else {
                meta.pcm.clone().expect("a track")
            };
            (pcm, meta.beat_grid.clone().expect("a grid"))
        };
        let beats_at = &grid.beats;
        let bar = beats_at
            .iter()
            .rposition(|b| b.bar_position == 1 && b.time_us <= pos_us)
            .or_else(|| beats_at.iter().position(|b| b.bar_position == 1))
            .ok_or_else(|| Error::InvalidInput("the beat grid has no downbeats".into()))?;
        let bpm = beats_at[bar].bpm_centi as f64 / 100.0;
        let start = beats_at[bar].time_us as f64 / 1e6;
        let end = beats_at
            .get(bar + beats)
            .map_or(start + beats as f64 * 60.0 / bpm, |b| {
                b.time_us as f64 / 1e6
            });
        let rate = pcm.sample_rate();
        let (from, to) = ((start * rate as f64) as usize, (end * rate as f64) as usize);
        let readable = pcm.decoded_frames();
        if rate == 0 || to > readable {
            return Err(Error::InvalidInput(
                "that part of the track isn't decoded yet, or the track ends first".into(),
            ));
        }
        let samples = (from..to)
            .flat_map(|i| {
                let (l, r) = pcm.frame(i as i64, readable);
                [l, r]
            })
            .collect();
        // The loop is resampled to the deck's grid, so its tempo is what fits `beats` in it.
        Ok((rate, samples, beats as f64 * 60.0 / (end - start)))
    }

    /// Mode (switching stops the slots), DRUM SWAP GAIN and a slot's gain.
    pub fn groove_set(
        &self,
        deck: u8,
        mode: Option<crate::DrumMode>,
        gain: Option<f32>,
        slot_gain: Option<(u8, f32)>,
    ) -> Result<GrooveStatus> {
        let d = Self::deck_index(deck)?;
        let slot_gain = slot_gain
            .map(|(s, g)| Self::drum_slot(s).map(|i| (i, g)))
            .transpose()?;
        if gain
            .into_iter()
            .chain(slot_gain.map(|s| s.1))
            .any(|g| !g.is_finite())
        {
            return Err(Error::InvalidInput("gains must be numbers".into()));
        }
        self.send(Control::GrooveSet {
            deck: d,
            multi: mode.map(|m| m == crate::DrumMode::Multi),
            gain,
            slot_gain,
        })?;
        self.groove(deck)
    }

    /// DRUM ROLL (`Some(beats)`, 1/8–1) while held, `None` to let go.
    pub fn groove_roll(&self, deck: u8, beats: Option<f64>) -> Result<GrooveStatus> {
        if beats.is_some_and(|b| !(1.0 / 32.0..=4.0).contains(&b)) {
            return Err(Error::InvalidInput("a drum roll is 1/32 to 4 beats".into()));
        }
        self.send(Control::GrooveRoll {
            deck: Self::deck_index(deck)?,
            beats,
        })?;
        self.groove(deck)
    }

    /// DRUM FX: a Beat FX on the deck's drum slots while held.
    pub fn groove_fx(
        &self,
        deck: u8,
        fx: crate::BeatFx,
        beats: f32,
        on: bool,
    ) -> Result<GrooveStatus> {
        if !beats.is_finite() {
            return Err(Error::InvalidInput("beats must be a number".into()));
        }
        let beats = beats.clamp(crate::MIN_FX_BEATS, crate::MAX_FX_BEATS);
        self.send(Control::GrooveFx {
            deck: Self::deck_index(deck)?,
            fx,
            beats,
            on,
        })?;
        self.groove(deck)
    }

    /// The Merge FX units and their sound level.
    pub fn merge_fx(&self) -> crate::MergeFxState {
        self.inner.shared.snapshot().merge_fx
    }

    /// Merge FX `unit` (1 or 2): On starts `preset`'s build on its deck,
    /// which must be playing; Off releases it; Cancel drops it.
    pub fn merge_fx_action(
        &self,
        unit: u8,
        action: crate::MergeAction,
    ) -> Result<crate::MergeFxState> {
        let u = Self::merge_unit(unit)?;
        if let crate::MergeAction::On(p) = action {
            let deck = self.merge_fx().units[u].deck;
            if !self.deck(deck)?.playing {
                return Err(Error::InvalidInput(format!("deck {deck} isn't playing")));
            }
            let build = match p.build_sound {
                crate::BuildSound::Sampler { slot } => Some(slot),
                _ => None,
            };
            let drop = match p.drop {
                crate::DropSound::Sampler { slot } => Some(slot),
                _ => None,
            };
            for slot in build.into_iter().chain(drop) {
                if !(1..=crate::SAMPLER_SLOTS as u8).contains(&slot) {
                    return Err(Error::InvalidInput(format!(
                        "sampler slot must be 1–16, not {slot}"
                    )));
                }
            }
            if !p.build_beats.is_finite() || !p.release_beats.is_finite() {
                return Err(Error::InvalidInput("beats must be numbers".into()));
            }
            let p = crate::MergeFxPreset {
                build_beats: p
                    .build_beats
                    .clamp(crate::MIN_FX_BEATS, crate::MAX_FX_BEATS),
                release_beats: p.release_beats.clamp(0.25, 16.0),
                ..p
            };
            self.send(Control::MergeFx {
                unit: u,
                action: crate::MergeAction::On(p),
            })?;
        } else {
            self.send(Control::MergeFx { unit: u, action })?;
        }
        Ok(self.merge_fx())
    }

    /// Merge FX settings; `None` leaves one alone. A unit's deck is 1 or 3
    /// for unit 1, 2 or 4 for unit 2, and changes only while it's idle.
    pub fn merge_fx_set(
        &self,
        unit: Option<u8>,
        deck: Option<u8>,
        slot: Option<u8>,
        knob: Option<f32>,
        volume: Option<f32>,
    ) -> Result<crate::MergeFxState> {
        let u = unit.map(Self::merge_unit).transpose()?;
        if u.is_none() && (deck.is_some() || slot.is_some() || knob.is_some()) {
            return Err(Error::InvalidInput("say which unit (1 or 2)".into()));
        }
        let deck = match (u, deck) {
            (Some(u), Some(deck)) => {
                let d = Self::deck_index(deck)?;
                if d % 2 != u {
                    return Err(Error::InvalidInput(format!(
                        "unit {} plays on deck {} or {}, not {deck}",
                        u + 1,
                        u + 1,
                        u + 3
                    )));
                }
                Some(d)
            }
            _ => None,
        };
        if slot.is_some_and(|s| !(1..=4).contains(&s)) {
            return Err(Error::InvalidInput("slot must be 1–4".into()));
        }
        if [knob, volume].iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::InvalidInput(
                "knob and volume must be numbers".into(),
            ));
        }
        self.send(Control::MergeFxSet {
            unit: u,
            deck,
            slot,
            knob,
            volume,
        })?;
        Ok(self.merge_fx())
    }

    fn merge_unit(unit: u8) -> Result<usize> {
        match unit {
            1 | 2 => Ok(unit as usize - 1),
            _ => Err(Error::InvalidInput(format!(
                "unit must be 1 or 2, not {unit}"
            ))),
        }
    }

    pub fn play(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::Play)
    }

    pub fn pause(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::Pause)
    }

    /// The CUE button: see docs/specs/decks.md.
    pub fn cue(&self, deck: u8, press: bool) -> Result<DeckState> {
        self.on_track(deck, |deck| Control::Cue { deck, press })
    }

    /// Hot cue pad `slot` (0 = A … 7 = H).
    pub fn hot_cue(&self, deck: u8, slot: u8, press: bool) -> Result<DeckState> {
        if slot as usize >= HOT_CUES {
            return Err(Error::InvalidInput(format!(
                "hot cue slot must be 0–15 (A–P), not {slot}"
            )));
        }
        let slot = slot as usize;
        let state = self.on_track(deck, |deck| Control::HotCue { deck, slot, press })?;
        if press {
            // An empty pad stores a cue.
            self.share_cues(deck)?;
        }
        Ok(state)
    }

    /// Gives the other deck, if it holds the same track, this deck's hot and
    /// memory cues, so an edit on one shows on both (as rekordbox's players
    /// share a track's cues).
    fn share_cues(&self, deck: u8) -> Result<()> {
        let from = Self::deck_index(deck)?;
        let snapshot = self.inner.shared.snapshot().decks[from];
        let targets: Vec<(usize, u64)> = {
            let mut decks = lock(&self.inner.shared.decks);
            if decks[from].track_id.is_none() {
                return Ok(());
            }
            let (meta, track) = (decks[from].cue_meta.clone(), decks[from].track_id);
            let mut targets = Vec::new();
            for (d, other) in decks.iter_mut().enumerate() {
                if d != from && other.track_id == track {
                    other.cue_meta = meta.clone();
                    targets.push((d, other.load_id));
                }
            }
            targets
        };
        for (other, load_id) in targets {
            self.send(Control::SetCues {
                deck: other,
                load_id,
                hot_cues: snapshot.hot_cues,
                memory_cues: snapshot.memory_cues,
            })?;
        }
        Ok(())
    }

    /// Calls a memory cue or loop: jump there and pause.
    pub fn memory_cue(&self, deck: u8, target: MemoryCueTarget) -> Result<DeckState> {
        let index = self.require_track(deck)?;
        if let MemoryCueTarget::Index(i) = target {
            let count = self.inner.shared.snapshot().decks[index]
                .memory_cues
                .iter()
                .flatten()
                .count();
            if i as usize >= count {
                return Err(Error::InvalidInput(format!(
                    "deck {deck}'s track has {count} memory cues; there's no index {i}"
                )));
            }
        }
        let target = match target {
            MemoryCueTarget::Index(i) => MemoryTarget::Index(i as usize),
            MemoryCueTarget::Next => MemoryTarget::Next,
            MemoryCueTarget::Previous => MemoryTarget::Previous,
        };
        self.on_track(deck, |deck| Control::MemoryCue { deck, target })
    }

    /// Clears hot cue `slot` (0 = A … 7 = H). Returns the state and the cue
    /// that was there (as a library cue), or `None` if the pad was empty.
    pub fn hot_cue_delete(&self, deck: u8, slot: u8) -> Result<(DeckState, Option<Cue>)> {
        let index = self.require_track(deck)?;
        let removed = self.inner.shared.snapshot().decks[index]
            .hot_cues
            .get(slot as usize)
            .ok_or_else(|| {
                Error::InvalidInput(format!("hot cue slot must be 0–15 (A–P), not {slot}"))
            })?
            .map(|cue| library_cue(&cue, Some(slot)));
        let slot = slot as usize;
        self.send(Control::HotCueDelete { deck: index, slot })?;
        self.share_cues(deck)?;
        Ok((self.deck(deck)?, removed))
    }

    /// MEMORY: saves the active loop, else the last loop if it was set after
    /// the cue point, else the cue point, as a memory cue or loop. Returns
    /// the state and the cue added (as a library cue), or `None` if the same
    /// one was already there. Refused with nothing to save or when the track
    /// already has [`MAX_SAVED_MEMORY_CUES`].
    pub fn memory_cue_set(&self, deck: u8) -> Result<(DeckState, Option<Cue>)> {
        let index = self.require_track(deck)?;
        let snapshot = self.inner.shared.snapshot().decks[index];
        let candidate = snapshot.memory_candidate.ok_or_else(|| {
            Error::InvalidInput(format!(
                "deck {deck} has no cue point or loop to save: set a cue point or a loop first"
            ))
        })?;
        let existing: Vec<HotCue> = snapshot.memory_cues.iter().flatten().copied().collect();
        if existing.iter().any(|c| c.same_place(&candidate)) {
            return Ok((self.deck(deck)?, None));
        }
        if existing.len() >= MAX_SAVED_MEMORY_CUES {
            return Err(Error::InvalidInput(format!(
                "deck {deck}'s track already has {} memory cues, the most rekordbox allows; delete one first",
                existing.len()
            )));
        }
        self.send(Control::MemoryCueSet(index))?;
        self.share_cues(deck)?;
        Ok((self.deck(deck)?, Some(library_cue(&candidate, None))))
    }

    /// Puts `cues` on every deck holding `track`, replacing the hot and
    /// memory cues there. Used to undo deck edits the library couldn't save.
    pub fn reset_cues(&self, track: TrackId, cues: &[Cue]) -> Result<()> {
        let (hot_cues, memory_cues, cue_meta) = cue_tables(cues);
        let targets: Vec<(usize, u64)> = {
            let mut decks = lock(&self.inner.shared.decks);
            decks
                .iter_mut()
                .enumerate()
                .filter(|(_, d)| d.track_id == Some(track))
                .map(|(i, d)| {
                    d.cue_meta = cue_meta.clone();
                    (i, d.load_id)
                })
                .collect()
        };
        for (deck, load_id) in targets {
            self.send(Control::SetCues {
                deck,
                load_id,
                hot_cues,
                memory_cues,
            })?;
        }
        Ok(())
    }

    /// The beat grid on a deck, as loaded or last set by `set_grid`. `None`
    /// if the track has none (it may still beat-sync on its BPM).
    pub fn beat_grid(&self, deck: u8) -> Result<Option<BeatGrid>> {
        let index = Self::deck_index(deck)?;
        Ok(lock(&self.inner.shared.decks)[index].beat_grid.clone())
    }

    /// Puts `grid` on every deck holding `track` (`None` removes it). Returns
    /// those decks (1–4).
    pub fn set_grid(&self, track: TrackId, grid: Option<&BeatGrid>) -> Result<Vec<u8>> {
        let targets: Vec<(usize, u64)> = {
            let mut decks = lock(&self.inner.shared.decks);
            decks
                .iter_mut()
                .enumerate()
                .filter(|(_, d)| d.track_id == Some(track))
                .map(|(i, d)| {
                    d.beat_grid = grid.cloned();
                    d.has_grid = grid.is_some_and(|g| Grid::from_beats(&g.beats).is_some());
                    (i, d.load_id)
                })
                .collect()
        };
        for &(deck, load_id) in &targets {
            self.send(Control::SetGrid {
                deck,
                load_id,
                grid: grid.and_then(|g| Grid::from_beats(&g.beats)).map(Box::new),
            })?;
        }
        Ok(targets.iter().map(|&(i, _)| i as u8 + 1).collect())
    }

    /// The decks (1–4) holding `track`.
    pub fn decks_with(&self, track: TrackId) -> Vec<u8> {
        lock(&self.inner.shared.decks)
            .iter()
            .enumerate()
            .filter(|(_, d)| d.track_id == Some(track))
            .map(|(i, _)| i as u8 + 1)
            .collect()
    }

    /// Deletes memory cue `index` (position order, as in `memory_cues`).
    /// Returns the state and the cue removed (as a library cue).
    pub fn memory_cue_delete(&self, deck: u8, index: u8) -> Result<(DeckState, Cue)> {
        let d = self.require_track(deck)?;
        let snapshot = self.inner.shared.snapshot().decks[d];
        let mut cues = snapshot.memory_cues.iter().flatten();
        let count = cues.clone().count();
        let cue = cues.nth(index as usize).copied().ok_or_else(|| {
            Error::InvalidInput(format!(
                "deck {deck}'s track has {count} memory cues; there's no index {index}"
            ))
        })?;
        self.send(Control::MemoryCueDelete {
            deck: d,
            index: index as usize,
        })?;
        self.share_cues(deck)?;
        Ok((self.deck(deck)?, library_cue(&cue, None)))
    }

    /// Scrubs a deck like a record moved by hand: `Start` (optionally at a
    /// position), `Move` to a position, `End` (optionally at a final
    /// position). The audio follows smoothly (speed from the target over
    /// time, smoothed, no fades); on `End` the deck plays on if it was
    /// playing, else rests at the position.
    pub fn scrub(
        &self,
        deck: u8,
        action: ScrubAction,
        position_us: Option<i64>,
    ) -> Result<DeckState> {
        let seconds = position_us.map(|p| p.max(0) as f64 / 1e6);
        let phase = match action {
            ScrubAction::Start => ScrubPhase::Start,
            ScrubAction::Move => ScrubPhase::Move,
            ScrubAction::End => ScrubPhase::End,
        };
        self.on_track(deck, |deck| Control::Scrub {
            deck,
            phase,
            seconds,
        })
    }

    /// Previews a track from a position at its own auto gain, through the
    /// master output; any playing deck pauses. Previewing the same track
    /// again only moves the playhead. Returns at once while the file
    /// decodes; it plays as soon as the audio is there.
    pub fn preview_play(&self, request: PreviewRequest) -> Result<PreviewState> {
        let shared = &self.inner.shared;
        let gain_db = request
            .auto_gain_db
            .unwrap_or(0.0)
            .clamp(AUTO_GAIN_MIN_DB, AUTO_GAIN_MAX_DB);
        let seconds = request.position_us.max(0) as f64 / 1e6;
        let path = match &request.source {
            Source::File(path) => Some(path.clone()),
            Source::Samples { .. } => None,
        };
        let track = {
            let decks = lock(&shared.decks);
            let mut preview = lock(&shared.preview);
            let same = path.is_some()
                && preview.path == path
                && preview.track_id == request.track_id
                && preview.gain_db == gain_db
                && preview.pcm.as_ref().is_some_and(|p| p.error().is_none());
            if same {
                None
            } else {
                let pcm = {
                    let sources = decks
                        .iter()
                        .map(|d| (&d.path, &d.pcm))
                        .chain([(&preview.path, &preview.pcm)]);
                    already_decoded(path.as_deref(), sources)
                        .unwrap_or_else(|| decode_source(&request.source, request.duration_secs))
                };
                if let Some(old) = preview.pcm.take()
                    && !Arc::ptr_eq(&old, &pcm)
                    && !decks
                        .iter()
                        .any(|d| d.pcm.as_ref().is_some_and(|p| Arc::ptr_eq(p, &old)))
                {
                    old.cancel();
                }
                preview.load_id += 1;
                preview.track_id = request.track_id;
                preview.path = path;
                preview.pcm = Some(pcm.clone());
                preview.gain_db = gain_db;
                Some(PreviewTrack {
                    load_id: preview.load_id,
                    pcm,
                    gain_db,
                })
            }
        };
        self.send(Control::PreviewPlay { track, seconds })?;
        Ok(self.preview())
    }

    /// Stops the preview player (with a short fade).
    pub fn preview_stop(&self) -> Result<PreviewState> {
        self.send(Control::PreviewStop)?;
        Ok(self.preview())
    }

    /// The preview player's state.
    pub fn preview(&self) -> PreviewState {
        let shared = &self.inner.shared;
        shared.preview_state(&shared.snapshot())
    }

    /// Waits until the previewed track has finished decoding (or failed).
    pub fn wait_until_preview_loaded(&self, timeout: Duration) -> Result<PreviewState> {
        let started = Instant::now();
        loop {
            let pcm = lock(&self.inner.shared.preview).pcm.clone();
            if pcm.is_none_or(|p| p.is_done()) {
                return Ok(self.preview());
            }
            if started.elapsed() > timeout {
                return Err(Error::NotResponding);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn seek(&self, deck: u8, position_us: i64) -> Result<DeckState> {
        let seconds = position_us.max(0) as f64 / 1e6;
        self.on_track(deck, |deck| Control::Seek { deck, seconds })
    }

    pub fn beat_jump(&self, deck: u8, beats: f64) -> Result<DeckState> {
        if !beats.is_finite() {
            return Err(Error::InvalidInput("beats must be a number".into()));
        }
        self.on_grid(deck, |deck| Control::BeatJump { deck, beats })
    }

    /// Auto beat loop of `beats` beats (1/64–512); the same size again
    /// exits the loop.
    pub fn beat_loop(&self, deck: u8, beats: f64) -> Result<DeckState> {
        if !(MIN_LOOP_BEATS..=MAX_LOOP_BEATS).contains(&beats) {
            return Err(Error::InvalidInput(
                "loop length must be 1/64 to 512 beats".into(),
            ));
        }
        self.on_grid(deck, |deck| Control::BeatLoop { deck, beats })
    }

    pub fn loop_in(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::LoopIn)
    }

    pub fn loop_out(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::LoopOut)
    }

    pub fn reloop(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::Reloop)
    }

    /// Doubles or halves the active loop, anchored at loop-in.
    pub fn loop_resize(&self, deck: u8, double: bool) -> Result<DeckState> {
        self.on_track(deck, |deck| Control::LoopResize { deck, double })
    }

    pub fn loop_exit(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::LoopExit)
    }

    /// Refuses tempo changes on a deck that follows the sync master.
    fn check_tempo_is_free(&self, deck: u8, index: usize) -> Result<()> {
        let snapshot = self.inner.shared.snapshot();
        if snapshot.decks[index].following {
            return Err(Error::FollowsMaster {
                deck,
                master: if index == 0 { 2 } else { 1 },
            });
        }
        Ok(())
    }

    /// Tempo in percent, clamped to the deck's range and to 40–499 BPM.
    /// Refused while the deck follows a sync master.
    pub fn set_tempo(&self, deck: u8, percent: f64) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        if !percent.is_finite() {
            return Err(Error::InvalidInput("tempo must be a number".into()));
        }
        self.check_tempo_is_free(deck, index)?;
        self.send(Control::SetTempo {
            deck: index,
            percent,
        })?;
        self.deck(deck)
    }

    /// Sets the tempo by BPM, like typing it into rekordbox's BPM field. It
    /// must be within 40–499 BPM and reachable within the tempo range.
    pub fn set_bpm(&self, deck: u8, bpm: f64) -> Result<DeckState> {
        let index = self.require_grid(deck)?;
        self.check_tempo_is_free(deck, index)?;
        if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
            return Err(Error::InvalidInput(format!(
                "BPM must be between {MIN_BPM} and {MAX_BPM}"
            )));
        }
        let state = self.deck(deck)?;
        let original = state.original_bpm.ok_or(Error::NoBeatGrid(deck))?;
        let percent = (bpm / original - 1.0) * 100.0;
        if percent.abs() > state.tempo_range + 1e-9 {
            return Err(Error::InvalidInput(format!(
                "{bpm:.2} BPM is {percent:+.2} % from the track's {original:.2} BPM, outside the ±{} % tempo range",
                state.tempo_range
            )));
        }
        self.send(Control::SetTempo {
            deck: index,
            percent,
        })?;
        self.deck(deck)
    }

    /// Back to the track's own tempo (0 %). Refused while following a
    /// sync master.
    pub fn tempo_reset(&self, deck: u8) -> Result<DeckState> {
        self.set_tempo(deck, 0.0)
    }

    /// Tempo fader range: 6, 10, 16 or 100 (WIDE) percent.
    pub fn set_tempo_range(&self, deck: u8, range: f64) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        if !TEMPO_RANGES.contains(&range) {
            return Err(Error::InvalidInput(format!(
                "tempo range must be 6, 10, 16 or 100, not {range}"
            )));
        }
        self.send(Control::SetTempoRange { deck: index, range })?;
        self.deck(deck)
    }

    /// Pitch bend: speeds the deck up (`forward`) or slows it down by
    /// [`PITCH_BEND`] while pressed, playing only. On a beat-synced deck it
    /// drops sync to BPM only until sync is turned off and on again.
    pub fn pitch_bend(&self, deck: u8, direction: BendDirection, press: bool) -> Result<DeckState> {
        let direction = match direction {
            BendDirection::Back => -1,
            BendDirection::Forward => 1,
        };
        self.on_track(deck, |deck| Control::PitchBend {
            deck,
            direction,
            press,
        })
    }

    /// Sync on (`Beat`: tempo and phase, or `Bpm`: tempo only) or `Off`.
    pub fn sync(&self, deck: u8, mode: SyncMode) -> Result<DeckState> {
        let index = if mode == SyncMode::Off {
            Self::deck_index(deck)?
        } else {
            self.require_grid(deck)?
        };
        self.send(Control::Sync { deck: index, mode })?;
        self.deck(deck)
    }

    pub fn set_master(&self, deck: u8) -> Result<DeckState> {
        self.on_track(deck, Control::SetMaster)
    }

    /// Quantize for one deck.
    pub fn set_quantize(&self, deck: u8, on: bool) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        self.send(Control::Quantize { deck: index, on })?;
        self.deck(deck)
    }

    /// Master tempo (key lock) for one deck.
    pub fn set_master_tempo(&self, deck: u8, on: bool) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        self.send(Control::KeyLock { deck: index, on })?;
        self.deck(deck)
    }

    /// Attaches stems (vocals, drums, bass, other) to the track on a deck,
    /// decoding them in the background; `None` detaches them.
    pub fn deck_stems(&self, deck: u8, stems: Option<[Source; 4]>) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        let load_id = lock(&self.inner.shared.decks)[index].load_id;
        let stems = stems.map(|s| Arc::new(s.map(|source| decode_source(&source, None))));
        lock(&self.inner.shared.decks)[index].stems = stems.clone();
        self.send(Control::Stems {
            deck: index,
            load_id,
            stems,
        })?;
        self.deck(deck)
    }

    /// Levels (0–1) of a deck's stems: vocals, drums, bass, other.
    pub fn set_stem_gains(&self, deck: u8, gains: [f32; 4]) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        self.send(Control::StemGains {
            deck: index,
            gains: gains.map(|g| g.clamp(0.0, 1.0)),
        })?;
        self.deck(deck)
    }

    /// Key shift in semitones (−12…12) for one deck.
    pub fn set_key_shift(&self, deck: u8, semitones: i8) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        self.send(Control::KeyShift {
            deck: index,
            semitones: semitones.clamp(-12, 12),
        })?;
        self.deck(deck)
    }

    /// SLIP on or off for one deck.
    pub fn set_slip(&self, deck: u8, on: bool) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        self.send(Control::Slip { deck: index, on })?;
        self.deck(deck)
    }

    /// Puts `censors` (rekordbox's Active Censor regions) on every deck
    /// holding `track`, replacing what's there. Past [`crate::CENSORS`]
    /// regions are dropped.
    pub fn set_censors(&self, track: TrackId, censors: &[crate::CensorState]) -> Result<()> {
        let mut sorted = censors.to_vec();
        sorted.retain(|c| c.end_us > c.start_us);
        sorted.sort_by_key(|c| c.start_us);
        sorted.truncate(crate::deck::CENSORS);
        let mut table = [None; crate::deck::CENSORS];
        for (slot, c) in table.iter_mut().zip(&sorted) {
            *slot = Some(crate::deck::Censor {
                start: c.start_us as f64 / 1e6,
                end: c.end_us as f64 / 1e6,
                reverse: c.reverse,
            });
        }
        let targets: Vec<(usize, u64)> = {
            let mut decks = lock(&self.inner.shared.decks);
            decks
                .iter_mut()
                .enumerate()
                .filter(|(_, d)| d.track_id == Some(track))
                .map(|(i, d)| {
                    d.censors = sorted.clone();
                    (i, d.load_id)
                })
                .collect()
        };
        for (deck, load_id) in targets {
            self.send(Control::SetCensors {
                deck,
                load_id,
                censors: table,
            })?;
        }
        Ok(())
    }

    /// Censoring on (the default) or off for one deck.
    pub fn set_censor(&self, deck: u8, on: bool) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        lock(&self.inner.shared.decks)[index].censor_off = !on;
        self.send(Control::CensorOn { deck: index, on })?;
        self.deck(deck)
    }

    /// REV on or off for one deck.
    pub fn set_reverse(&self, deck: u8, on: bool) -> Result<DeckState> {
        let index = Self::deck_index(deck)?;
        self.send(Control::Reverse { deck: index, on })?;
        self.deck(deck)
    }

    /// Slows a playing deck to a stop over `seconds` (a spin-back throws
    /// it backwards first).
    pub fn brake(&self, deck: u8, seconds: f64, spin_back: bool) -> Result<DeckState> {
        let index = self.require_track(deck)?;
        if !seconds.is_finite() {
            return Err(Error::InvalidInput("brake time must be a number".into()));
        }
        self.send(Control::Brake {
            deck: index,
            seconds,
            spin_back,
        })?;
        self.deck(deck)
    }

    /// Loop roll: press starts (or resizes) a `beats` slip loop, release
    /// lets go where the track would have been.
    pub fn loop_roll(&self, deck: u8, beats: f64, press: bool) -> Result<DeckState> {
        let index = self.require_track(deck)?;
        if press {
            self.require_grid(deck)?;
            if !(MIN_LOOP_BEATS..=MAX_LOOP_BEATS).contains(&beats) {
                return Err(Error::InvalidInput(format!(
                    "a roll is {MIN_LOOP_BEATS} to {MAX_LOOP_BEATS} beats, not {beats}"
                )));
            }
        }
        self.send(Control::LoopRoll {
            deck: index,
            beats,
            press,
        })?;
        self.deck(deck)
    }

    /// SLICER pad `slice` (1–8) of a `length`-beat window (2–64): see
    /// [`crate::deck::Deck::slice`].
    pub fn slice(&self, deck: u8, length: f64, slice: u8, press: bool) -> Result<DeckState> {
        let index = self.require_track(deck)?;
        self.require_grid(deck)?;
        if !(1..=8).contains(&slice) {
            return Err(Error::InvalidInput(format!(
                "slice must be 1–8, not {slice}"
            )));
        }
        if !(2.0..=64.0).contains(&length) {
            return Err(Error::InvalidInput(format!(
                "the slicer covers 2 to 64 beats, not {length}"
            )));
        }
        self.send(Control::Slice {
            deck: index,
            length,
            index: slice as usize - 1,
            press,
        })?;
        self.deck(deck)
    }

    /// "Gate playback during Pause" for hot cues, all decks.
    pub fn set_hot_cue_gate(&self, on: bool) -> Result<PlayerStatus> {
        self.send(Control::HotCueGate(on))?;
        Ok(self.status())
    }

    /// rekordbox's Smart Cue, all decks: a hot cue press also moves the
    /// cue point there.
    pub fn set_smart_cue(&self, on: bool) -> Result<PlayerStatus> {
        self.send(Control::SmartCue(on))?;
        Ok(self.status())
    }

    /// Quantize resolution for all decks, in beats: one of
    /// [`QUANTIZE_BEAT_VALUES`] (rekordbox EXPORT's "Quantize Beat Value").
    /// With quantize on, cue set, loop in/out, hot cue store and auto loop
    /// starts snap to it, and hot cue jumps keep the phase at it. Beat jump
    /// sizes don't change.
    pub fn set_quantize_beats(&self, beats: f64) -> Result<PlayerStatus> {
        if !QUANTIZE_BEAT_VALUES.contains(&beats) {
            return Err(Error::InvalidInput(format!(
                "quantize value must be 0.125, 0.25, 0.5 or 1 beat, not {beats}"
            )));
        }
        self.send(Control::QuantizeBeats(beats))?;
        Ok(self.status())
    }

    /// What beat sync aligns: the beat (rekordbox) or the bar, downbeat to
    /// downbeat (a TuneOx extra; bar sync moves a deck at most half a bar).
    /// Where decks park on load (rekordbox's Auto Cue), and the level
    /// [`crate::AutoCue::FirstSound`] listens for in dBFS (−78…0); next loads.
    pub fn set_auto_cue(&self, mode: crate::AutoCue, level_db: f64) -> Result<PlayerStatus> {
        let level_db = if level_db.is_finite() {
            level_db.clamp(-78.0, 0.0)
        } else {
            crate::state::AUTO_CUE_LEVEL_DB
        };
        self.send(Control::AutoCue(mode, level_db))?;
        Ok(self.status())
    }

    /// Whether loading a track fills the pads with its hot cues; next loads.
    pub fn set_hot_cue_auto_load(&self, on: bool) -> Result<PlayerStatus> {
        self.send(Control::HotCueAutoLoad(on))?;
        Ok(self.status())
    }

    pub fn set_sync_phase(&self, phase: SyncPhase) -> Result<PlayerStatus> {
        self.send(Control::SyncBars(phase == SyncPhase::Bar))?;
        Ok(self.status())
    }

    /// Changes mixer settings. `deck` (1–4) is required with channel
    /// settings (volume, EQ, kills, auto gain).
    pub fn set_mixer(&self, update: MixerSettingsUpdate) -> Result<MixerState> {
        let deck = match update.deck {
            Some(deck) => Some(Self::deck_index(deck)?),
            None => None,
        };
        let per_deck = [
            update.volume,
            update.eq_low,
            update.eq_mid,
            update.eq_high,
            update.auto_gain_db,
            update.color,
        ]
        .iter()
        .any(Option::is_some)
            || update.color_fx.is_some()
            || update.cue.is_some()
            || update.deck_fx != crate::BeatFxUpdate::default()
            || [update.kill_low, update.kill_mid, update.kill_high]
                .iter()
                .any(Option::is_some);
        if per_deck && deck.is_none() {
            return Err(Error::InvalidInput(
                "say which deck (1–4) the channel settings are for".into(),
            ));
        }
        let finite = [
            update.volume,
            update.eq_low,
            update.eq_mid,
            update.eq_high,
            update.auto_gain_db,
            update.color,
            update.crossfader,
            update.master_volume,
            update.beat_fx.beats,
            update.beat_fx.level,
            update.deck_fx.beats,
            update.deck_fx.level,
            update.cue_mix,
            update.phones_level,
            update.booth_level,
        ];
        if finite.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::InvalidInput("mixer values must be numbers".into()));
        }
        self.send(Control::Mixer(MixerUpdate {
            deck,
            volume: update.volume,
            eq: [update.eq_low, update.eq_mid, update.eq_high],
            kill: [update.kill_low, update.kill_mid, update.kill_high],
            auto_gain_db: update.auto_gain_db,
            color_fx: update.color_fx,
            color: update.color,
            crossfader: update.crossfader,
            master_volume: update.master_volume,
            beat_fx: update.beat_fx,
            deck_fx: update.deck_fx,
            cue: update.cue,
            cue_mix: update.cue_mix,
            phones_level: update.phones_level,
            booth_level: update.booth_level,
        }))?;
        Ok(self.mixer())
    }
}

/// Which memory cue to call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryCueTarget {
    /// 0 = the earliest.
    Index(u8),
    /// The first one after the playhead.
    Next,
    /// The last one before the playhead.
    Previous,
}

/// Mixer changes; `None` leaves a setting alone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MixerSettingsUpdate {
    /// 1–4, for the channel settings below.
    pub deck: Option<u8>,
    pub volume: Option<f32>,
    pub eq_low: Option<f32>,
    pub eq_mid: Option<f32>,
    pub eq_high: Option<f32>,
    pub kill_low: Option<bool>,
    pub kill_mid: Option<bool>,
    pub kill_high: Option<bool>,
    pub auto_gain_db: Option<f32>,
    /// The channel's Sound Colour FX, and its knob (−1…1, 0 = off).
    pub color_fx: Option<crate::ColorFx>,
    pub color: Option<f32>,
    pub crossfader: Option<f32>,
    pub master_volume: Option<f32>,
    /// Beat FX changes.
    pub beat_fx: crate::BeatFxUpdate,
    /// The deck's own Beat FX (`channel` is ignored).
    pub deck_fx: crate::BeatFxUpdate,
    /// The channel's headphone CUE.
    pub cue: Option<bool>,
    /// Headphones: 0 = cue only, 1 = master only.
    pub cue_mix: Option<f32>,
    pub phones_level: Option<f32>,
    pub booth_level: Option<f32>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // A recording still going is finished, so the file plays.
        if let Some(writer) = lock(&self.recording).take() {
            writer.finish(true);
        }
        self.shared.shutdown.store(true, Ordering::Relaxed);
        if let Some(output) = &self.output {
            let _ = lock(output).send(OutputMessage::Stop);
        }
        for thread in lock(&self.threads).drain(..) {
            let _ = thread.join();
        }
        for meta in lock(&self.shared.decks).iter() {
            if let Some(pcm) = &meta.pcm {
                pcm.cancel();
            }
        }
        if let Some(pcm) = &lock(&self.shared.preview).pcm {
            pcm.cancel();
        }
    }
}

fn check_bars(bars: Option<u8>) -> Result<()> {
    match bars {
        None | Some(1 | 2 | 4) => Ok(()),
        Some(b) => Err(Error::InvalidInput(format!(
            "a pattern is 1, 2 or 4 bars, not {b}"
        ))),
    }
}
