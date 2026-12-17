//! The DSP core: four decks, sync and the mixer. It runs on the audio thread
//! (or the caller's thread for the offline engine) and talks to the rest of
//! the engine only through lock-free queues and a triple buffer:
//!
//! - commands arrive on an `rtrb` queue, applied at the start of each block;
//! - state leaves as a [`Snapshot`] written to a triple buffer once per block;
//! - replaced tracks go back on a "garbage" queue so they're freed off the
//!   audio thread.
//!
//! Nothing here allocates, locks, logs or does I/O once constructed.

use std::sync::Arc;

use rtrb::{Consumer, Producer};

use crate::deck::{
    DECKS, Deck, HOT_CUES, HotCue, LoadedTrack, Loop, MAX_BPM, MEMORY_CUES, MIN_BPM, MemoryTarget,
    ScrubPhase, SyncMode,
};
use crate::grid::{BEATS_PER_BAR, Grid, wrap_phase, wrap_to};
use crate::mixer::{
    AUTO_GAIN_MAX_DB, AUTO_GAIN_MIN_DB, EQ_KILL_DB, EQ_MAX_DB, Mixer, MixerSettings,
};
use crate::pcm::TrackPcm;
use crate::preview::{PreviewTrack, PreviewVoice};

/// Frames rendered per snapshot; device buffers are split into blocks of at
/// most this size.
pub(crate) const MAX_BLOCK: usize = 1024;
/// Frames between sync/tempo updates within a block.
const SUB_BLOCK: usize = 64;

/// Phase errors larger than this jump the synced deck into phase at once.
const SYNC_SNAP_SECONDS: f64 = 0.010;
/// Phase errors smaller than this are left alone (millisecond-rounded grids
/// jitter by about this much).
const SYNC_DEADBAND_SECONDS: f64 = 0.0005;
/// Time constant for pulling a synced deck back into phase.
const SYNC_CORRECTION_SECONDS: f64 = 0.5;
/// Most the phase correction may bend the tempo.
const SYNC_MAX_CORRECTION: f64 = 0.01;

// `allow`, not `expect`: with SetCues about as big as Load the lint may not fire.
#[allow(
    clippy::large_enum_variant,
    reason = "boxing a load or cue set would free the box on the audio thread; queue slots are preallocated"
)]
pub(crate) enum Control {
    Load {
        deck: usize,
        track: LoadedTrack,
    },
    Play(usize),
    Pause(usize),
    /// Attaches (or detaches) stems to the track loaded as `load_id`.
    Stems {
        deck: usize,
        load_id: u64,
        stems: Option<Arc<crate::deck::Stems>>,
    },
    StemGains {
        deck: usize,
        gains: [f32; 4],
    },
    Routing(crate::OutputRouting),
    SamplerLoad {
        slot: usize,
        pcm: Option<Arc<TrackPcm>>,
        bpm: Option<f64>,
    },
    SamplerPlay {
        slot: usize,
        play: bool,
    },
    SamplerSet {
        slot: Option<(usize, crate::SlotSettings)>,
        volume: Option<f32>,
    },
    Sequencer(crate::sequencer::SequencerUpdate),
    SequencerPattern(crate::sequencer::Pattern),
    /// Starts (Some) or stops recording the master.
    Record(Option<crate::record::Tap>),
    /// Joins (Some) or leaves the Ableton Link session.
    Link(Option<crate::link::LinkHandle>),
    Release {
        deck: usize,
        kind: crate::ReleaseFx,
        beats: f64,
    },
    GrooveLoad {
        deck: usize,
        slot: usize,
        pcm: Option<Arc<TrackPcm>>,
        start: f64,
        bpm: f64,
        beats: f64,
    },
    GroovePlay {
        deck: usize,
        slot: usize,
        play: bool,
    },
    GrooveSet {
        deck: usize,
        multi: Option<bool>,
        gain: Option<f32>,
        slot_gain: Option<(usize, f32)>,
    },
    GrooveRoll {
        deck: usize,
        beats: Option<f64>,
    },
    GrooveFx {
        deck: usize,
        fx: crate::BeatFx,
        beats: f32,
        on: bool,
    },
    MergeFx {
        unit: usize,
        action: crate::MergeAction,
    },
    MergeFxSet {
        unit: Option<usize>,
        deck: Option<usize>,
        slot: Option<u8>,
        knob: Option<f32>,
        volume: Option<f32>,
    },
    Cue {
        deck: usize,
        press: bool,
    },
    HotCue {
        deck: usize,
        slot: usize,
        press: bool,
    },
    MemoryCue {
        deck: usize,
        target: MemoryTarget,
    },
    HotCueDelete {
        deck: usize,
        slot: usize,
    },
    MemoryCueSet(usize),
    /// Replaces a deck's hot and memory cues, e.g. with the library's after
    /// a save failed. Ignored if the deck has loaded another track since.
    SetCues {
        deck: usize,
        load_id: u64,
        hot_cues: [Option<HotCue>; HOT_CUES],
        memory_cues: [Option<HotCue>; MEMORY_CUES],
    },
    MemoryCueDelete {
        deck: usize,
        index: usize,
    },
    /// Replaces a deck's censor regions. Ignored if the deck has loaded
    /// another track since.
    SetCensors {
        deck: usize,
        load_id: u64,
        censors: [Option<crate::deck::Censor>; crate::deck::CENSORS],
    },
    CensorOn {
        deck: usize,
        on: bool,
    },
    /// Replaces a deck's beat grid, e.g. after a grid edit. Ignored if the
    /// deck has loaded another track since.
    SetGrid {
        deck: usize,
        load_id: u64,
        grid: Option<Box<Grid>>,
    },
    Scrub {
        deck: usize,
        phase: ScrubPhase,
        seconds: Option<f64>,
    },
    /// Plays the preview voice from `seconds`; with a track, that one.
    PreviewPlay {
        track: Option<PreviewTrack>,
        seconds: f64,
    },
    PreviewStop,
    Seek {
        deck: usize,
        seconds: f64,
    },
    BeatJump {
        deck: usize,
        beats: f64,
    },
    BeatLoop {
        deck: usize,
        beats: f64,
    },
    LoopIn(usize),
    LoopOut(usize),
    Reloop(usize),
    LoopResize {
        deck: usize,
        double: bool,
    },
    LoopExit(usize),
    SetTempo {
        deck: usize,
        percent: f64,
    },
    SetTempoRange {
        deck: usize,
        range: f64,
    },
    PitchBend {
        deck: usize,
        direction: i8,
        press: bool,
    },
    Sync {
        deck: usize,
        mode: SyncMode,
    },
    SetMaster(usize),
    KeyLock {
        deck: usize,
        on: bool,
    },
    KeyShift {
        deck: usize,
        semitones: i8,
    },
    Slip {
        deck: usize,
        on: bool,
    },
    Reverse {
        deck: usize,
        on: bool,
    },
    Brake {
        deck: usize,
        seconds: f64,
        spin_back: bool,
    },
    LoopRoll {
        deck: usize,
        beats: f64,
        press: bool,
    },
    Slice {
        deck: usize,
        length: f64,
        index: usize,
        press: bool,
    },
    Quantize {
        deck: usize,
        on: bool,
    },
    HotCueGate(bool),
    SmartCue(bool),
    AutoCue(crate::AutoCue, f64),
    HotCueAutoLoad(bool),
    /// Quantize resolution in beats, all decks.
    QuantizeBeats(f64),
    /// Beat sync aligns bars (true) or beats.
    SyncBars(bool),
    Mixer(MixerUpdate),
}

/// Changes to the mixer; `None` leaves a setting alone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MixerUpdate {
    /// Deck (0 or 1) that the channel settings apply to.
    pub deck: Option<usize>,
    pub volume: Option<f32>,
    /// low, mid, high in dB.
    pub eq: [Option<f32>; 3],
    /// low, mid, high kills.
    pub kill: [Option<bool>; 3],
    pub auto_gain_db: Option<f32>,
    pub color_fx: Option<crate::ColorFx>,
    pub color: Option<f32>,
    pub crossfader: Option<f32>,
    pub master_volume: Option<f32>,
    pub beat_fx: BeatFxUpdate,
    /// The deck's own Beat FX (`channel` is ignored).
    pub deck_fx: BeatFxUpdate,
    pub cue: Option<bool>,
    pub cue_mix: Option<f32>,
    pub phones_level: Option<f32>,
    pub booth_level: Option<f32>,
}

/// Beat FX changes; `None` leaves a setting alone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BeatFxUpdate {
    pub fx: Option<crate::BeatFx>,
    pub beats: Option<f32>,
    pub level: Option<f32>,
    pub on: Option<bool>,
    pub channel: Option<crate::FxChannel>,
}

impl BeatFxUpdate {
    fn apply(self, fx: &mut crate::BeatFxSettings) {
        if let Some(kind) = self.fx {
            fx.fx = kind;
        }
        if let Some(beats) = self.beats {
            fx.beats = beats.clamp(crate::MIN_FX_BEATS, crate::MAX_FX_BEATS);
        }
        if let Some(level) = self.level {
            fx.level = level.clamp(0.0, 1.0);
        }
        if let Some(on) = self.on {
            fx.on = on;
        }
        if let Some(channel) = self.channel {
            fx.channel = channel;
        }
    }
}

/// Things to free off the audio thread.
#[expect(dead_code, reason = "held only so they're dropped by the event thread")]
pub(crate) enum Garbage {
    Track(Arc<TrackPcm>),
    Stems(Arc<crate::deck::Stems>),
    Grid(Box<Grid>),
    Link(#[allow(dead_code, reason = "only dropped")] crate::link::LinkHandle),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct DeckSnapshot {
    pub load_id: u64,
    pub playing: bool,
    pub position: f64,
    pub rate: f64,
    pub tempo_percent: f64,
    pub tempo_range: f64,
    pub bpm: Option<f64>,
    pub original_bpm: Option<f64>,
    pub sync: SyncMode,
    pub master: bool,
    /// Takes its tempo from the master (so its own tempo can't change).
    pub following: bool,
    pub quantize: bool,
    pub key_lock: bool,
    pub key_shift: i8,
    pub stems: bool,
    pub stem_gains: [f32; 4],
    pub slip: bool,
    pub reverse: bool,
    pub slip_position: Option<f64>,
    pub rolling: bool,
    pub braking: bool,
    pub bend: i8,
    pub cue: Option<f64>,
    pub cue_hot_cue: Option<u8>,
    pub active_loop: Option<Loop>,
    pub active_loop_beats: Option<f64>,
    pub last_loop: Option<Loop>,
    pub last_loop_beats: Option<f64>,
    pub loop_in: Option<f64>,
    pub scrubbing: bool,
    pub hot_cues: [Option<HotCue>; HOT_CUES],
    pub memory_cues: [Option<HotCue>; MEMORY_CUES],
    /// What MEMORY would save now.
    pub memory_candidate: Option<HotCue>,
    pub jumps: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PreviewSnapshot {
    pub load_id: u64,
    pub playing: bool,
    pub stalled: bool,
    pub position: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub decks: [DeckSnapshot; DECKS],
    pub preview: PreviewSnapshot,
    pub mixer: MixerSettings,
    pub levels: crate::mixer::Levels,
    pub sampler: crate::sampler::SamplerSnapshot,
    pub sequencer: crate::sequencer::SequencerSnapshot,
    pub merge_fx: crate::MergeFxState,
    pub grooves: [crate::GrooveState; DECKS],
    pub hot_cue_gate: bool,
    pub smart_cue: bool,
    pub auto_cue: crate::AutoCue,
    pub auto_cue_level_db: f64,
    pub hot_cue_auto_load: bool,
    pub quantize_beats: f64,
    pub sync_bars: bool,
    /// The master deck's bar phase against the Link session's, in beats,
    /// while Link is on and the master plays.
    pub link_phase_error: Option<f64>,
    /// Sequence number of the last command applied.
    pub applied_seq: u64,
    /// Engine clock when `decks[_].position` is heard.
    pub at_ms: f64,
}

pub(crate) struct Core {
    decks: [Deck; DECKS],
    preview: PreviewVoice,
    mixer: Mixer,
    master: Option<usize>,
    /// "Gate playback during Pause" for hot cues (off by default).
    hot_cue_gate: bool,
    /// rekordbox's Smart Cue (off by default): a hot cue press also moves
    /// the cue point there.
    smart_cue: bool,
    auto_cue: crate::AutoCue,
    auto_cue_level_db: f64,
    hot_cue_auto_load: bool,
    /// Beat sync aligns the bar, not just the beat (a TuneOx extra).
    sync_bars: bool,
    device_rate: f64,
    commands: Consumer<(u64, Control)>,
    garbage: Producer<Garbage>,
    state: triple_buffer::Input<Snapshot>,
    applied_seq: u64,
    /// Left/right for each deck, then the preview voice.
    voice_buffers: [[f32; SUB_BLOCK]; 2 * DECKS + 2],
    block: Box<[f32]>,
    /// The cue bus and the unmixed decks for the same frames.
    cue_block: Box<[f32]>,
    deck_block: Box<[f32]>,
    /// Where each signal goes on the device.
    pub(crate) routing: crate::OutputRouting,
    recorder: Option<crate::record::Tap>,
    sampler: crate::sampler::Sampler,
    sequencer: crate::sequencer::Sequencer,
    merge: [crate::merge_fx::Unit; crate::MERGE_FX_UNITS],
    merge_volume: f32,
    grooves: [crate::groove::Groove; DECKS],
    frames_rendered: u64,
    link: crate::link::LinkSync,
    /// Timecode readings for decks in DVS mode.
    pub(crate) dvs: Arc<crate::dvs::Bus>,
    dvs_modes: [crate::dvs::DvsMode; DECKS],
    /// Speed set by the record this block, for decks in DVS mode.
    dvs_speed: [Option<f64>; DECKS],
}

impl Core {
    pub(crate) fn new(
        device_rate: u32,
        commands: Consumer<(u64, Control)>,
        garbage: Producer<Garbage>,
        state: triple_buffer::Input<Snapshot>,
    ) -> Self {
        let mut core = Self {
            decks: std::array::from_fn(|_| Deck::default()),
            preview: PreviewVoice::default(),
            mixer: Mixer::new(device_rate as f64),
            master: None,
            hot_cue_gate: false,
            smart_cue: false,
            auto_cue: crate::AutoCue::Off,
            auto_cue_level_db: crate::state::AUTO_CUE_LEVEL_DB,
            hot_cue_auto_load: true,
            sync_bars: false,
            device_rate: device_rate as f64,
            commands,
            garbage,
            state,
            applied_seq: 0,
            voice_buffers: [[0.0; SUB_BLOCK]; 2 * DECKS + 2],
            block: vec![0.0; MAX_BLOCK * 2].into_boxed_slice(),
            cue_block: vec![0.0; MAX_BLOCK * 2].into_boxed_slice(),
            deck_block: vec![0.0; MAX_BLOCK * 2 * DECKS].into_boxed_slice(),
            routing: crate::OutputRouting::default(),
            recorder: None,
            sampler: Default::default(),
            sequencer: Default::default(),
            merge: std::array::from_fn(crate::merge_fx::Unit::new),
            merge_volume: 0.8,
            grooves: std::array::from_fn(|_| crate::groove::Groove::new(device_rate as f32)),
            frames_rendered: 0,
            link: Default::default(),
            dvs: Default::default(),
            dvs_modes: Default::default(),
            dvs_speed: [None; DECKS],
        };
        core.publish(0.0);
        core
    }

    pub(crate) fn device_rate(&self) -> u32 {
        self.device_rate as u32
    }

    /// Changes the output rate, e.g. for a new device. Not for the audio
    /// thread: call it while no stream is running.
    pub(crate) fn set_device_rate(&mut self, rate: u32) {
        self.device_rate = rate as f64;
        self.mixer.set_sample_rate(rate as f64);
        for g in &mut self.grooves {
            g.fx = crate::fx::BeatUnit::new(rate as f32);
        }
    }

    /// Engine clock for the offline engine: time rendered so far.
    pub(crate) fn rendered_ms(&self) -> f64 {
        self.frames_rendered as f64 / self.device_rate * 1000.0
    }

    /// Applies queued commands and publishes the resulting state.
    pub(crate) fn update(&mut self, at_ms: f64) {
        self.process_commands();
        for deck in 0..DECKS {
            let was = self.dvs_modes[deck];
            self.dvs_speed[deck] = crate::dvs::drive(&self.dvs, deck, &mut self.decks[deck], was);
            self.dvs_modes[deck] = self.dvs.mode(deck);
        }
        self.link.step(&mut self.decks, self.master, at_ms);
        self.update_rates();
        self.publish(at_ms);
    }

    /// Renders up to [`MAX_BLOCK`] frames heard from `at_ms` on and returns
    /// them as interleaved stereo.
    pub(crate) fn render_block(&mut self, frames: usize, at_ms: f64) -> &[f32] {
        let frames = frames.min(MAX_BLOCK);
        self.update(at_ms);
        let mut start = 0;
        while start < frames {
            let n = (frames - start).min(SUB_BLOCK);
            if start > 0 {
                self.update_rates();
            }
            let rate = self.device_rate;
            self.merge_tick(n as u32);
            self.groove_tick();
            let groove_from: [Option<f64>; DECKS] = std::array::from_fn(|d| {
                self.grooves[d]
                    .active()
                    .then(|| bar_aligned_beat(&self.decks[d]))
                    .flatten()
            });
            let clock = self.sequencer_clock();
            let beat_from = clock.and_then(|d| bar_aligned_beat(&self.decks[d]));
            let (voices, preview) = self.voice_buffers.split_at_mut(2 * DECKS);
            for (deck, [l, r]) in self.decks.iter_mut().zip(voices.as_chunks_mut::<2>().0) {
                deck.render(&mut l[..n], &mut r[..n], rate);
                deck.tick_release(n as u32);
            }
            // Drum slots join their deck, so its fader and FX apply.
            for (d, from) in groove_from.iter().enumerate() {
                if let (Some(from), Some(to)) = (*from, bar_aligned_beat(&self.decks[d])) {
                    let bpm = self.decks[d]
                        .original_bpm()
                        .map(|b| b * self.decks[d].nominal_rate);
                    let (l, r) = voices[2 * d..2 * d + 2].split_at_mut(1);
                    self.grooves[d].render(&mut l[0][..n], &mut r[0][..n], from, to, rate, bpm);
                }
            }
            // Merge FX sounds join their deck, so its fader and FX apply.
            for unit in &mut self.merge {
                let d = unit.deck;
                let speed = self.decks[d].bend_factor().abs();
                let (l, r) = voices[2 * d..2 * d + 2].split_at_mut(1);
                unit.render(
                    &mut l[0][..n],
                    &mut r[0][..n],
                    rate,
                    self.merge_volume,
                    speed,
                );
            }
            let (lp, rp) = preview.split_at_mut(1);
            let (lp, rp) = (&mut lp[0][..n], &mut rp[0][..n]);
            lp.fill(0.0);
            rp.fill(0.0);
            self.preview.render(lp, rp, rate);
            for i in 0..n {
                let at = 2 * DECKS * (start + i);
                for d in 0..DECKS {
                    self.deck_block[at + 2 * d] = voices[2 * d][i];
                    self.deck_block[at + 2 * d + 1] = voices[2 * d + 1][i];
                }
            }
            let bpm = |d: &Deck| d.original_bpm().map(|b| b * d.nominal_rate);
            // The sync master's tempo, else the first deck that has one.
            let master_bpm = self
                .master
                .and_then(|m| bpm(&self.decks[m]))
                .or_else(|| self.decks.iter().find_map(bpm));
            let beats = beat_from.zip(clock.and_then(|d| bar_aligned_beat(&self.decks[d])));
            self.sequencer
                .advance(beats, master_bpm, n, rate, &mut self.sampler);
            self.sampler
                .start_pending(beats, self.decks[0].quantize_beats, n);
            self.sampler.render(lp, rp, rate, master_bpm);
            let mut bpms = [None; DECKS + 1];
            for (b, d) in bpms.iter_mut().zip(&self.decks) {
                *b = bpm(d);
            }
            bpms[DECKS] = master_bpm;
            let decks: [(&[f32], &[f32]); DECKS] =
                std::array::from_fn(|d| (&voices[2 * d][..n], &voices[2 * d + 1][..n]));
            self.mixer.process(
                &decks,
                bpms,
                (lp, rp),
                &mut self.block[2 * start..2 * (start + n)],
            );
            self.cue_block[2 * start..2 * (start + n)].copy_from_slice(&self.mixer.cue[..2 * n]);
            if let Some(finished) = self.preview.take_finished() {
                self.discard(Garbage::Track(finished));
            }
            start += n;
        }
        self.frames_rendered += frames as u64;
        if let Some(tap) = &mut self.recorder {
            tap.push(&self.block[..2 * frames]);
        }
        &self.block[..2 * frames]
    }

    /// Frame `i` of the last rendered block, on every bus.
    pub(crate) fn buses(&self, i: usize) -> crate::output::Buses {
        let s = &self.mixer.settings;
        let d = &self.deck_block[2 * DECKS * i..2 * DECKS * (i + 1)];
        crate::output::Buses {
            master: [self.block[2 * i], self.block[2 * i + 1]],
            cue: [self.cue_block[2 * i], self.cue_block[2 * i + 1]],
            decks: std::array::from_fn(|k| [d[2 * k], d[2 * k + 1]]),
            cue_mix: s.cue_mix,
            phones_level: s.phones_level,
            booth_level: s.booth_level,
        }
    }

    /// Fills interleaved stereo `out`, the first frame heard at `at_ms`.
    pub(crate) fn render_interleaved(&mut self, out: &mut [f32], at_ms: f64) {
        let ms_per_frame = 1000.0 / self.device_rate;
        let mut done = 0;
        for chunk in out.chunks_mut(MAX_BLOCK * 2) {
            let frames = chunk.len() / 2;
            let block = self.render_block(frames, at_ms + done as f64 * ms_per_frame);
            chunk[..frames * 2].copy_from_slice(block);
            done += frames;
        }
    }

    fn process_commands(&mut self) {
        while let Ok((seq, control)) = self.commands.pop() {
            let was_playing = self.decks.each_ref().map(|d| d.play_latched);
            let was_moving = self.decks.each_ref().map(|d| d.moving());
            self.apply(control);
            for (deck, was) in was_playing.into_iter().enumerate() {
                if !was && self.decks[deck].play_latched {
                    self.on_started(deck);
                }
            }
            if was_moving
                .into_iter()
                .zip(&self.decks)
                .any(|(was, d)| !was && d.moving())
            {
                // One output: a deck starting to play stops the preview, as
                // the preview pauses the decks.
                self.stop_preview();
            }
            self.applied_seq = seq;
        }
    }

    fn apply(&mut self, control: Control) {
        match control {
            Control::Load { deck, track } => {
                let gain_db = track.gain_db;
                let (pcm, grid) = self.decks[deck].load(track);
                if let Some(stems) = self.decks[deck].stems.take() {
                    self.discard(Garbage::Stems(stems));
                }
                self.decks[deck].after_load(
                    self.auto_cue,
                    self.auto_cue_level_db,
                    self.hot_cue_auto_load,
                );
                if let Some(pcm) = pcm {
                    self.discard(Garbage::Track(pcm));
                }
                if let Some(grid) = grid {
                    self.discard(Garbage::Grid(grid));
                }
                self.mixer.settings.channels[deck].auto_gain_db =
                    gain_db.clamp(AUTO_GAIN_MIN_DB, AUTO_GAIN_MAX_DB);
                self.on_track_changed(deck);
            }
            Control::Play(deck) => {
                if self.decks[deck].loaded() {
                    self.decks[deck].play();
                }
            }
            Control::Pause(deck) => self.decks[deck].pause(),
            Control::Stems {
                deck,
                load_id,
                stems,
            } => {
                let d = &mut self.decks[deck];
                let stems = if d.load_id == load_id { stems } else { None };
                if let Some(old) = std::mem::replace(&mut d.stems, stems) {
                    self.discard(Garbage::Stems(old));
                }
            }
            Control::StemGains { deck, gains } => self.decks[deck].stem_gains = gains,
            Control::Routing(routing) => self.routing = routing,
            Control::SamplerLoad { slot, pcm, bpm } => {
                let s = &mut self.sampler.slots[slot];
                s.playing = false;
                s.bpm = bpm;
                if let Some(old) = std::mem::replace(&mut s.pcm, pcm) {
                    self.discard(Garbage::Track(old));
                }
            }
            Control::SamplerPlay { slot, play } => {
                self.sampler.play(slot, play);
                if play && self.sampler.slots[slot].pcm.is_some() {
                    self.sequencer.hit(slot);
                }
            }
            Control::Sequencer(update) => self.sequencer.update(update),
            Control::SequencerPattern(pattern) => self.sequencer.set_pattern(pattern),
            Control::SamplerSet { slot, volume } => {
                if let Some((slot, settings)) = slot {
                    self.sampler.slots[slot].settings = settings;
                }
                if let Some(volume) = volume {
                    self.sampler.volume = volume.clamp(0.0, 1.0);
                }
            }
            // The old tap only lets go of the ring; the writer frees it.
            Control::Record(tap) => self.recorder = tap,
            Control::Link(handle) => {
                if let Some(old) = self.link.set(handle) {
                    self.discard(Garbage::Link(old));
                }
            }
            Control::Release { deck, kind, beats } => {
                self.start_release(deck, kind, beats);
            }
            Control::MergeFx { unit, action } => self.merge_action(unit, action),
            Control::GrooveLoad {
                deck,
                slot,
                pcm,
                start,
                bpm,
                beats,
            } => {
                let s = &mut self.grooves[deck].slots[slot];
                s.playing = false;
                let old = std::mem::replace(&mut s.pcm, pcm);
                (s.start, s.bpm, s.beats) = (start, bpm, beats);
                if s.gain == 0.0 {
                    s.gain = 1.0;
                }
                if let Some(old) = old {
                    self.discard(Garbage::Track(old));
                }
            }
            Control::GroovePlay { deck, slot, play } => self.grooves[deck].play(slot, play),
            Control::GrooveSet {
                deck,
                multi,
                gain,
                slot_gain,
            } => {
                let g = &mut self.grooves[deck];
                if let Some(multi) = multi.filter(|m| *m != g.multi) {
                    g.multi = multi;
                    g.stop_all();
                }
                if let Some(gain) = gain {
                    g.gain = gain.clamp(0.0, 1.0);
                }
                if let Some((slot, gain)) = slot_gain {
                    g.slots[slot].gain = gain.clamp(0.0, 1.0);
                }
            }
            Control::GrooveRoll { deck, beats } => {
                let beat = bar_aligned_beat(&self.decks[deck]);
                self.grooves[deck].set_roll(beats, beat);
            }
            Control::GrooveFx {
                deck,
                fx,
                beats,
                on,
            } => self.grooves[deck].set_fx(fx, beats, on),
            Control::MergeFxSet {
                unit,
                deck,
                slot,
                knob,
                volume,
            } => {
                if let Some(volume) = volume {
                    self.merge_volume = volume.clamp(0.0, 1.0);
                }
                if let Some(m) = unit.and_then(|u| self.merge.get_mut(u)) {
                    if let Some(deck) = deck.filter(|_| m.phase == crate::MergeFxPhase::Idle) {
                        m.deck = deck;
                    }
                    if let Some(slot) = slot {
                        m.slot = slot;
                    }
                    if let Some(knob) = knob {
                        m.knob = knob.clamp(0.0, 1.0);
                        if m.phase != crate::MergeFxPhase::Idle {
                            self.mixer.settings.channels[m.deck].deck_fx.level = m.knob;
                        }
                    }
                }
            }
            Control::Cue { deck, press } => {
                if press {
                    self.decks[deck].cue_press();
                } else {
                    self.decks[deck].cue_release();
                }
            }
            Control::HotCue { deck, slot, press } => {
                if press {
                    // A hot cue saves the mix: no stop, no drop.
                    for u in 0..crate::MERGE_FX_UNITS {
                        let m = &self.merge[u];
                        if m.deck == deck
                            && matches!(
                                m.phase,
                                crate::MergeFxPhase::Waiting | crate::MergeFxPhase::Releasing
                            )
                        {
                            self.merge_abort(u);
                        }
                    }
                    self.decks[deck].hot_cue_press(slot, self.hot_cue_gate, self.smart_cue);
                } else {
                    self.decks[deck].hot_cue_release(slot);
                }
            }
            Control::MemoryCue { deck, target } => self.decks[deck].memory_cue_call(target),
            Control::HotCueDelete { deck, slot } => self.decks[deck].hot_cue_delete(slot),
            Control::MemoryCueSet(deck) => self.decks[deck].memory_cue_set(),
            Control::SetCues {
                deck,
                load_id,
                hot_cues,
                memory_cues,
            } => {
                let deck = &mut self.decks[deck];
                if deck.load_id == load_id {
                    deck.hot_cues = hot_cues;
                    deck.memory_cues = memory_cues;
                }
            }
            Control::MemoryCueDelete { deck, index } => self.decks[deck].memory_cue_delete(index),
            Control::SetCensors {
                deck,
                load_id,
                censors,
            } => {
                if self.decks[deck].load_id == load_id {
                    self.decks[deck].censors = censors;
                }
            }
            Control::CensorOn { deck, on } => self.decks[deck].censor_on = on,
            Control::SetGrid {
                deck,
                load_id,
                grid,
            } => {
                let unused = if self.decks[deck].load_id == load_id {
                    std::mem::replace(&mut self.decks[deck].grid, grid)
                } else {
                    grid
                };
                if let Some(grid) = unused {
                    self.discard(Garbage::Grid(grid));
                }
            }
            Control::Scrub {
                deck,
                phase,
                seconds,
            } => {
                if self.decks[deck].loaded() {
                    self.decks[deck].scrub(phase, seconds);
                }
            }
            Control::PreviewPlay { track, seconds } => {
                // Previewing pauses any deck that's playing (rekordbox).
                for deck in &mut self.decks {
                    if deck.moving() {
                        deck.pause();
                    }
                }
                if let Some(old) = self.preview.play(track, seconds) {
                    self.discard(Garbage::Track(old));
                }
            }
            Control::PreviewStop => self.stop_preview(),
            Control::Seek { deck, seconds } => self.decks[deck].seek(seconds),
            Control::BeatJump { deck, beats } => self.decks[deck].beat_jump(beats),
            Control::BeatLoop { deck, beats } => self.decks[deck].beat_loop(beats),
            Control::LoopIn(deck) => self.decks[deck].loop_in(),
            Control::LoopOut(deck) => self.decks[deck].loop_out(),
            Control::Reloop(deck) => self.decks[deck].reloop(),
            Control::LoopResize { deck, double } => self.decks[deck].loop_resize(double),
            Control::LoopExit(deck) => self.decks[deck].loop_exit(),
            Control::SetTempo { deck, percent } => {
                // The handle refuses this for a following deck; this guards
                // against a race with a master change.
                if !self.following(deck) {
                    self.decks[deck].set_tempo(percent);
                }
            }
            Control::SetTempoRange { deck, range } => self.decks[deck].set_tempo_range(range),
            Control::PitchBend {
                deck,
                direction,
                press,
            } => {
                let bending = self.decks[deck].pitch_bend(direction, press);
                if bending && self.following(deck) && self.decks[deck].sync == SyncMode::Beat {
                    // Nudging a beat-synced deck moves its phase on purpose:
                    // keep the tempo, stop pulling the phase back.
                    self.decks[deck].sync = SyncMode::Bpm;
                }
            }
            Control::Sync { deck, mode } => self.set_sync(deck, mode),
            Control::SetMaster(deck) => {
                if self.decks[deck].loaded() {
                    self.make_master(deck);
                }
            }
            Control::Quantize { deck, on } => self.decks[deck].quantize = on,
            Control::KeyLock { deck, on } => self.decks[deck].key_lock = on,
            Control::KeyShift { deck, semitones } => {
                self.decks[deck].key_shift = semitones.clamp(-12, 12)
            }
            Control::Slip { deck, on } => self.decks[deck].set_slip(on),
            Control::Reverse { deck, on } => self.decks[deck].set_reverse(on),
            Control::Brake {
                deck,
                seconds,
                spin_back,
            } => self.decks[deck].brake(seconds, spin_back),
            Control::LoopRoll { deck, beats, press } => self.decks[deck].loop_roll(beats, press),
            Control::Slice {
                deck,
                length,
                index,
                press,
            } => self.decks[deck].slice(length, index, press),
            Control::HotCueGate(on) => self.hot_cue_gate = on,
            Control::SmartCue(on) => self.smart_cue = on,
            Control::AutoCue(mode, level_db) => {
                self.auto_cue = mode;
                self.auto_cue_level_db = level_db;
            }
            Control::HotCueAutoLoad(on) => self.hot_cue_auto_load = on,
            Control::QuantizeBeats(beats) => {
                for deck in &mut self.decks {
                    deck.quantize_beats = beats;
                }
            }
            Control::SyncBars(on) => self.sync_bars = on,
            Control::Mixer(update) => self.update_mixer(update),
        }
    }

    fn stop_preview(&mut self) {
        if let Some(old) = self.preview.stop() {
            self.discard(Garbage::Track(old));
        }
    }

    fn discard(&mut self, garbage: Garbage) {
        if let Err(rtrb::PushError::Full(garbage)) = self.garbage.push(garbage) {
            // Never free on the audio thread; a full queue means the engine
            // handle is gone, so leaking is harmless.
            std::mem::forget(garbage);
        }
    }

    /// The first deck to start playing becomes master.
    fn on_started(&mut self, deck: usize) {
        if self.master.is_none_or(|m| !self.decks[m].loaded()) {
            self.make_master(deck);
        }
    }

    /// Another loaded deck to take over as master: a playing one first.
    fn other_master(&self, deck: usize) -> Option<usize> {
        let others = || (0..DECKS).filter(move |&d| d != deck && self.decks[d].loaded());
        others()
            .find(|&d| self.decks[d].play_latched)
            .or_else(|| others().next())
    }

    /// The master's track was replaced: master passes to another deck.
    fn on_track_changed(&mut self, deck: usize) {
        if self.master == Some(deck) {
            self.master = None;
            if let Some(other) = self.other_master(deck) {
                // It was following the old track: keep the tempo it had.
                let d = &mut self.decks[other];
                if d.sync != SyncMode::Off {
                    d.tempo_percent = ((d.nominal_rate - 1.0) * 100.0).clamp(-100.0, 100.0);
                }
                self.master = Some(other);
            }
        }
    }

    /// Sync on (beat or BPM): follow the master. If there's no master yet,
    /// the other deck becomes master if it's playing, otherwise this one.
    /// Sync off keeps the tempo sync chose.
    fn set_sync(&mut self, deck: usize, mode: SyncMode) {
        if mode == SyncMode::Off {
            self.keep_synced_tempo(deck);
            self.decks[deck].sync = SyncMode::Off;
            return;
        }
        self.decks[deck].sync = mode;
        if self.master.is_none_or(|m| !self.decks[m].loaded()) {
            let playing = self
                .other_master(deck)
                .filter(|&d| self.decks[d].play_latched);
            self.make_master(playing.unwrap_or(deck));
        }
    }

    fn make_master(&mut self, deck: usize) {
        if self.master != Some(deck) {
            self.keep_synced_tempo(deck);
            self.master = Some(deck);
        }
    }

    /// A deck that stops following the master keeps the tempo sync gave it
    /// rather than jumping back to its fader.
    fn keep_synced_tempo(&mut self, deck: usize) {
        if self.following(deck) {
            let d = &mut self.decks[deck];
            d.tempo_percent = ((d.nominal_rate - 1.0) * 100.0).clamp(-100.0, 100.0);
        }
    }

    /// Whether `deck` takes its tempo from the master.
    fn following(&self, deck: usize) -> bool {
        self.decks[deck].sync != SyncMode::Off
            && self.decks[deck].grid.is_some()
            && self.master.is_some_and(|m| {
                m != deck && self.decks[m].loaded() && self.decks[m].grid.is_some()
            })
    }

    fn update_mixer(&mut self, update: MixerUpdate) {
        let settings = &mut self.mixer.settings;
        if let Some(deck) = update.deck.filter(|&d| d < DECKS) {
            let channel = &mut settings.channels[deck];
            if let Some(volume) = update.volume {
                channel.volume = volume.clamp(0.0, 1.0);
            }
            for (band, db) in update.eq.into_iter().enumerate() {
                if let Some(db) = db {
                    channel.eq_db[band] = db.clamp(EQ_KILL_DB, EQ_MAX_DB);
                }
            }
            for (band, kill) in update.kill.into_iter().enumerate() {
                if let Some(kill) = kill {
                    channel.kill[band] = kill;
                }
            }
            if let Some(db) = update.auto_gain_db {
                channel.auto_gain_db = db.clamp(AUTO_GAIN_MIN_DB, AUTO_GAIN_MAX_DB);
            }
            if let Some(fx) = update.color_fx {
                channel.color_fx = fx;
            }
            if let Some(knob) = update.color {
                channel.color = knob.clamp(-1.0, 1.0);
            }
            if let Some(cue) = update.cue {
                channel.cue = cue;
            }
            update.deck_fx.apply(&mut channel.deck_fx);
        }
        if let Some(x) = update.crossfader {
            settings.crossfader = x.clamp(-1.0, 1.0);
        }
        if let Some(volume) = update.master_volume {
            settings.master_volume = volume.clamp(0.0, 1.0);
        }
        for (value, setting) in [
            (update.cue_mix, &mut settings.cue_mix),
            (update.phones_level, &mut settings.phones_level),
            (update.booth_level, &mut settings.booth_level),
        ] {
            if let Some(v) = value {
                *setting = v.clamp(0.0, 1.0);
            }
        }
        update.beat_fx.apply(&mut settings.beat_fx);
    }

    /// Starts a Release FX of `beats` at the deck's tempo; returns its
    /// length in frames (0 if the deck isn't playing).
    fn start_release(&mut self, deck: usize, kind: crate::ReleaseFx, beats: f64) -> u32 {
        let d = &mut self.decks[deck];
        let bpm = d.original_bpm().filter(|b| *b > 0.0).unwrap_or(120.0) * d.nominal_rate;
        let beat = 60.0 / bpm * self.device_rate;
        d.start_release(kind, (beats * beat) as u32);
        let Some(release) = d.release else {
            return 0;
        };
        if kind == crate::ReleaseFx::EchoOut {
            let tail = (beats + crate::fx::ECHO_OUT_TAIL_BEATS) * beat;
            self.mixer.channels[deck].release.echo_out(tail as u32);
        }
        release.total
    }

    fn merge_action(&mut self, u: usize, action: crate::MergeAction) {
        use crate::{MergeAction, MergeFxPhase};
        let d = self.merge[u].deck;
        match action {
            MergeAction::On(preset) if self.merge[u].phase == MergeFxPhase::Idle => {
                let m = &mut self.merge[u];
                m.preset = Some(preset);
                m.phase = MergeFxPhase::Building;
                m.start_build(preset.build_sound);
                self.mixer.settings.channels[d].deck_fx = crate::BeatFxSettings {
                    fx: preset.build_fx,
                    beats: preset.build_beats,
                    level: m.knob,
                    on: true,
                    channel: crate::FxChannel::Master,
                };
                if let crate::BuildSound::Sampler { slot } = preset.build_sound {
                    self.sampler.play(slot as usize - 1, true);
                }
            }
            MergeAction::Off if self.merge[u].phase == MergeFxPhase::Building => {
                let deck = &self.decks[d];
                if deck.quantize && deck.grid.is_some() && deck.moving() {
                    self.merge[u].phase = MergeFxPhase::Waiting;
                    self.merge[u].last_beat = None;
                } else {
                    self.merge_release(u);
                }
            }
            MergeAction::Cancel if self.merge[u].phase != MergeFxPhase::Idle => self.merge_abort(u),
            _ => {}
        }
    }

    fn merge_release(&mut self, u: usize) {
        let Some(preset) = self.merge[u].preset else {
            return;
        };
        let frames = self.start_release(
            self.merge[u].deck,
            preset.release_fx,
            preset.release_beats as f64,
        );
        let m = &mut self.merge[u];
        m.phase = crate::MergeFxPhase::Releasing;
        m.release_left = frames;
        m.release_total = frames;
    }

    /// Ends the build: its effect, its sound and the knob.
    fn merge_end_build(&mut self, u: usize) {
        let m = &mut self.merge[u];
        m.stop_build();
        m.phase = crate::MergeFxPhase::Idle;
        m.knob = 0.0;
        self.mixer.settings.channels[m.deck].deck_fx.on = false;
        if let Some(crate::BuildSound::Sampler { slot }) = m.preset.map(|p| p.build_sound) {
            self.sampler.play(slot as usize - 1, false);
        }
    }

    /// Cancel, or a hot cue during the release: the deck plays on.
    fn merge_abort(&mut self, u: usize) {
        let deck = self.merge[u].deck;
        if self.merge[u].phase != crate::MergeFxPhase::Building {
            self.decks[deck].release = None;
        }
        self.merge_end_build(u);
    }

    fn merge_drop(&mut self, u: usize) {
        self.merge_end_build(u);
        let Some(drop) = self.merge[u].preset.map(|p| p.drop) else {
            return;
        };
        self.merge[u].start_drop(drop);
        if let crate::DropSound::Sampler { slot } = drop {
            self.sampler.trigger(slot as usize - 1, 0);
        }
    }

    /// Stops drum slots a deck can no longer keep in time with (paused,
    /// reversed, no grid, a manual loop without quantize), and in SINGLE
    /// mutes the deck's drums stem while a slot plays.
    fn groove_tick(&mut self) {
        for d in 0..DECKS {
            let deck = &mut self.decks[d];
            let g = &mut self.grooves[d];
            let lost = !deck.moving()
                || deck.reverse
                || deck.grid.is_none()
                || deck
                    .active_loop
                    .is_some_and(|lp| lp.beats.is_none() && !deck.quantize);
            if lost && g.any_playing() {
                g.stop_all();
            }
            let swap = !g.multi && g.any_playing() && deck.stems.is_some();
            match (swap, g.saved_drums) {
                (true, None) => {
                    g.saved_drums = Some(deck.stem_gains[1]);
                    deck.stem_gains[1] = 0.0;
                }
                (false, Some(level)) => {
                    deck.stem_gains[1] = level;
                    g.saved_drums = None;
                }
                _ => {}
            }
        }
    }

    /// Starts waiting releases on the deck's beat, and drops when releases end.
    fn merge_tick(&mut self, frames: u32) {
        for u in 0..crate::MERGE_FX_UNITS {
            let m = &self.merge[u];
            let deck = &self.decks[m.deck];
            match m.phase {
                crate::MergeFxPhase::Waiting => {
                    let beat = deck.grid.as_ref().map(|g| g.beat_at(deck.pos));
                    let crossed = match (m.last_beat, beat) {
                        (Some(a), Some(b)) => b.floor() > a.floor(),
                        (_, None) => true,
                        (None, Some(_)) => false,
                    };
                    if crossed || !deck.moving() {
                        self.merge_release(u);
                    } else {
                        self.merge[u].last_beat = beat;
                    }
                }
                crate::MergeFxPhase::Releasing => {
                    let m = &mut self.merge[u];
                    m.release_left = m.release_left.saturating_sub(frames);
                    if m.release_left == 0 {
                        self.merge_drop(u);
                    }
                }
                _ => {}
            }
        }
    }

    /// Sets each deck's tempo factor: the fader's, or for a synced deck the
    /// master's effective BPM over this track's BPM, plus (beat sync) a
    /// small phase correction or a jump for large errors, times any pitch
    /// bend. Effective tempos stay within 40–499 BPM.
    fn update_rates(&mut self) {
        for deck in 0..DECKS {
            let fader = self.decks[deck].fader_rate();
            let follow = self
                .master
                .filter(|_| self.following(deck) && self.dvs_speed[deck].is_none())
                .and_then(|m| self.sync_target(deck, m));
            let mut correction = 0.0;
            let nominal = match follow {
                None if self.master == Some(deck) => {
                    correction = self.link.correction;
                    fader
                }
                None => fader,
                Some(target) => {
                    if let Some(error_beats) = target.phase_error {
                        correction = self.lock_phase(deck, &target, error_beats);
                    }
                    target.rate
                }
            };
            let d = &mut self.decks[deck];
            let nominal = match (self.dvs_speed[deck], d.original_bpm()) {
                // The record's speed, down to a standstill.
                (Some(speed), _) => speed,
                (None, Some(bpm)) if bpm > 0.0 => nominal.clamp(MIN_BPM / bpm, MAX_BPM / bpm),
                _ => nominal,
            };
            d.nominal_rate = nominal;
            d.rate = nominal * (1.0 + correction) * d.bend_factor();
        }
    }

    /// Pulls a beat-synced deck into phase: a jump for large errors,
    /// otherwise returns a small tempo correction.
    fn lock_phase(&mut self, deck: usize, target: &SyncTarget, error_beats: f64) -> f64 {
        let d = &mut self.decks[deck];
        let beat_seconds = 60.0 / (target.track_bpm * target.rate);
        let error = error_beats * beat_seconds;
        if error.abs() > SYNC_SNAP_SECONDS {
            if let Some(mut to) = d.grid.as_ref().map(|g| g.shift(d.pos, error_beats)) {
                // Stay inside a loop: it's whole beats, so wrapping keeps the
                // phase.
                if let Some(lp) = d.active_loop
                    && (to < lp.start || to >= lp.end)
                {
                    to = lp.start + (to - lp.start).rem_euclid(lp.end - lp.start);
                }
                d.jump_to(to);
            }
            0.0
        } else if error.abs() > SYNC_DEADBAND_SECONDS {
            let excess = error.abs() - SYNC_DEADBAND_SECONDS;
            (excess.copysign(error) / SYNC_CORRECTION_SECONDS)
                .clamp(-SYNC_MAX_CORRECTION, SYNC_MAX_CORRECTION)
        } else {
            0.0
        }
    }

    fn sync_target(&self, deck: usize, master: usize) -> Option<SyncTarget> {
        let slave = &self.decks[deck];
        let lead = &self.decks[master];
        let slave_grid = slave.grid.as_ref()?;
        let lead_grid = lead.grid.as_ref()?;
        let track_bpm = slave_grid.bpm_at(slave.pos);
        let lead_bpm = lead_grid.bpm_at(lead.pos) * lead.nominal_rate;
        if track_bpm <= 0.0 || lead_bpm <= 0.0 {
            return None;
        }
        // Match half or double time when that's closer to the track's own
        // tempo (e.g. 70 BPM hip hop against 140 BPM).
        let factor = [0.5, 1.0, 2.0]
            .into_iter()
            .min_by(|a, b| {
                let da = (lead_bpm * a / track_bpm).ln().abs();
                let db = (lead_bpm * b / track_bpm).ln().abs();
                da.total_cmp(&db)
            })
            .unwrap_or(1.0);
        let rate = lead_bpm * factor / track_bpm;
        let lock_phase = slave.sync == SyncMode::Beat
            && slave.play_latched
            && slave.bend == 0
            && !slave.stalled
            && !slave.scrubbing()
            && loop_keeps_phase(slave)
            && lead.moving()
            && !lead.stalled
            && !lead.scrubbing()
            && loop_keeps_phase(lead);
        let bars =
            self.sync_bars && factor == 1.0 && loop_keeps_bars(slave) && loop_keeps_bars(lead);
        let phase_error = lock_phase.then(|| {
            if bars {
                // Downbeat to downbeat: the nearest position with the
                // master's place in the bar, at most half a bar away.
                let target = lead_grid.bar_beat_at(lead.pos);
                wrap_to(target - slave_grid.bar_beat_at(slave.pos), BEATS_PER_BAR)
            } else {
                let target = lead_grid.beat_at(lead.pos) * factor;
                wrap_phase(target - slave_grid.beat_at(slave.pos))
            }
        });
        Some(SyncTarget {
            rate,
            track_bpm,
            phase_error,
        })
    }

    /// The deck the sequencer follows: the sync master if it's playing,
    /// else the first playing deck with a grid.
    fn sequencer_clock(&self) -> Option<usize> {
        let ok = |d: &Deck| d.moving() && d.grid.is_some();
        self.master
            .filter(|&m| ok(&self.decks[m]))
            .or_else(|| self.decks.iter().position(ok))
    }

    fn publish(&mut self, at_ms: f64) {
        let snapshot = Snapshot {
            decks: std::array::from_fn(|d| self.deck_snapshot(d)),
            preview: PreviewSnapshot {
                load_id: self.preview.load_id,
                playing: self.preview.playing,
                stalled: self.preview.stalled,
                position: self.preview.pos,
            },
            mixer: self.mixer.settings,
            levels: self.mixer.levels,
            sampler: self.sampler.snapshot(),
            sequencer: self.sequencer.snapshot(),
            grooves: std::array::from_fn(|d| self.grooves[d].state()),
            merge_fx: crate::MergeFxState {
                units: std::array::from_fn(|u| self.merge[u].state(u)),
                sample_volume: self.merge_volume,
            },
            hot_cue_gate: self.hot_cue_gate,
            smart_cue: self.smart_cue,
            auto_cue: self.auto_cue,
            auto_cue_level_db: self.auto_cue_level_db,
            hot_cue_auto_load: self.hot_cue_auto_load,
            quantize_beats: self.decks[0].quantize_beats,
            sync_bars: self.sync_bars,
            link_phase_error: self.link.phase_error,
            applied_seq: self.applied_seq,
            at_ms,
        };
        self.state.write(snapshot);
    }

    fn deck_snapshot(&self, deck: usize) -> DeckSnapshot {
        let d = &self.decks[deck];
        let following = self.following(deck);
        let original_bpm = d.original_bpm();
        DeckSnapshot {
            load_id: d.load_id,
            playing: d.moving(),
            position: d.pos,
            rate: match d.scrub_velocity() {
                Some(velocity) => velocity,
                None if d.moving() && !d.stalled => d.nominal_rate * d.bend_factor() * d.speed(),
                None => 0.0,
            },
            tempo_percent: if following || d.nominal_rate != d.fader_rate() {
                (d.nominal_rate - 1.0) * 100.0
            } else {
                d.tempo_percent
            },
            tempo_range: d.tempo_range,
            bpm: original_bpm.map(|bpm| bpm * d.nominal_rate),
            original_bpm,
            sync: d.sync,
            master: self.master == Some(deck),
            following,
            quantize: d.quantize,
            key_lock: d.key_lock,
            key_shift: d.key_shift,
            stems: d.stems.is_some(),
            stem_gains: d.stem_gains,
            slip: d.slip,
            reverse: d.reverse,
            slip_position: d.slip_position(),
            rolling: d.rolling,
            braking: d.braking(),
            bend: d.bend,
            cue: d.cue,
            cue_hot_cue: d.cue_hot_cue,
            active_loop: d.active_loop,
            active_loop_beats: d.active_loop.and_then(|lp| d.loop_beats(&lp)),
            last_loop: d.last_loop,
            last_loop_beats: d.last_loop.and_then(|lp| d.loop_beats(&lp)),
            loop_in: d.loop_in,
            scrubbing: d.scrubbing(),
            hot_cues: d.hot_cues,
            memory_cues: d.memory_cues,
            memory_candidate: d.memory_cue_candidate(),
            jumps: d.jumps,
        }
    }
}

/// Whether the deck's beat phase runs on steadily: no loop, or a loop of
/// whole beats. A ½-beat loop restarts the phase every wrap, so sync leaves
/// phase alone (tempo stays matched) until the loop ends.
fn loop_keeps_phase(deck: &Deck) -> bool {
    match (deck.active_loop, &deck.grid) {
        (None, _) => true,
        (Some(lp), Some(_)) => deck
            .loop_beats(&lp)
            .is_some_and(|beats| beats > 0.99 && (beats - beats.round()).abs() < 0.01),
        (Some(_), None) => false,
    }
}

/// Whether the deck's bar phase runs on steadily: no loop, or a loop of
/// whole bars. Bar sync falls back to beat phase otherwise.
fn loop_keeps_bars(deck: &Deck) -> bool {
    match deck.active_loop {
        None => true,
        Some(lp) => deck.loop_beats(&lp).is_some_and(|beats| {
            let bars = beats / BEATS_PER_BAR;
            bars > 0.99 && (bars - bars.round()).abs() < 0.0025
        }),
    }
}

struct SyncTarget {
    /// Tempo factor that matches the master.
    rate: f64,
    /// This track's grid BPM at the read head.
    track_bpm: f64,
    /// Beats to move forward to be in phase, when phase locking applies.
    phase_error: Option<f64>,
}

/// The deck's beat counted so that whole multiples of 4 are downbeats.
fn bar_aligned_beat(d: &Deck) -> Option<f64> {
    let grid = d.grid.as_ref()?;
    let beat = grid.beat_at(d.pos);
    let shift = (grid.bar_beat_at(d.pos) - beat)
        .round()
        .rem_euclid(BEATS_PER_BAR);
    Some(beat + shift)
}
