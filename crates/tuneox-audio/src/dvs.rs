//! DVS: decks driven by timecode vinyl or CDs through an audio input.
//!
//! A timecode signal is a stereo sine carrier (1–2 kHz at normal speed)
//! with the two channels 90° apart, so the order of their zero crossings
//! gives the direction and their rate gives the speed. One channel's
//! amplitude carries one bit per carrier cycle; the bits are the output of
//! a linear feedback shift register (LFSR), so the last `bits` bits read
//! name a unique place on the record: the absolute position.
//!
//! The decoder is a port of xwax's timecoder (Mark Hills, GPL-2.0-or-later,
//! <https://xwax.org>): its timecode definitions (carrier, LFSR seed and
//! taps), zero-crossing detection, bit reading and alpha-beta pitch filter.
//! See research/dvs-timecode.md.
//!
//! Threads: the input stream's callback (`tuneox-dvs-in` owns the stream)
//! decodes and publishes each deck's reading through atomics in [`Bus`];
//! the audio thread reads them once per block and drives the deck. Neither
//! side allocates, locks or blocks.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::deck::{DECKS, Deck};
use crate::{Error, Result};

/// How a deck plays (rekordbox's INT / REL / ABS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DvsMode {
    /// The deck's own transport and tempo (no timecode).
    #[default]
    Internal,
    /// The record sets speed and direction only.
    Relative,
    /// The record sets speed, direction and position: a needle drop jumps.
    Absolute,
}

/// Supported timecodes (xwax's names).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Timecode {
    /// Serato Control Vinyl (2nd edition / CV02.5), side A.
    #[default]
    Serato2a,
    /// Serato Control Vinyl, side B.
    Serato2b,
    /// Serato Control CD.
    SeratoCd,
    /// Traktor Scratch (MK1) vinyl, side A.
    TraktorA,
    /// Traktor Scratch (MK1) vinyl, side B.
    TraktorB,
    /// rekordbox DVS Control Vinyl, side A.
    PioneerA,
    /// rekordbox DVS Control Vinyl, side B.
    PioneerB,
}

/// The tone has a 270° (not 90°) phase difference: direction is inverted.
const SWITCH_PHASE: u8 = 0x1;
/// The left channel carries the bits (else the right one does).
const SWITCH_PRIMARY: u8 = 0x2;
/// Bits are read on the negative half of the carrier.
const SWITCH_POLARITY: u8 = 0x4;

/// A timecode's definition, from xwax's `timecoder.c`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Def {
    /// Carrier cycles per second at normal speed (one bit per cycle).
    resolution: u32,
    flags: u8,
    bits: u32,
    seed: u32,
    taps: u32,
    /// Cycles on the record.
    length: u32,
}

impl Timecode {
    pub(crate) fn def(self) -> Def {
        let d = |resolution, flags, bits, seed, taps, length| Def {
            resolution,
            flags,
            bits,
            seed,
            taps,
            length,
        };
        match self {
            Timecode::Serato2a => d(1000, 0, 20, 0x59017, 0x361e4, 712_000),
            Timecode::Serato2b => d(1000, 0, 20, 0x8f3c6, 0x4f0d8, 922_000),
            Timecode::SeratoCd => d(1000, 0, 20, 0xd8b40, 0x34d54, 950_000),
            Timecode::TraktorA => d(
                2000,
                SWITCH_PRIMARY | SWITCH_POLARITY | SWITCH_PHASE,
                23,
                0x134503,
                0x041040,
                1_500_000,
            ),
            Timecode::TraktorB => d(
                2000,
                SWITCH_PRIMARY | SWITCH_POLARITY | SWITCH_PHASE,
                23,
                0x32066c,
                0x041040,
                2_110_000,
            ),
            Timecode::PioneerA => d(1000, SWITCH_POLARITY, 20, 0x78370, 0x7933a, 635_000),
            Timecode::PioneerB => d(1000, SWITCH_POLARITY, 20, 0xf7012, 0x2ef1c, 918_500),
        }
    }

    /// The lookup table, built once per timecode (about 10 MB, 0.1 s).
    fn table(self) -> Table {
        static TABLES: [OnceLock<Table>; 7] = [const { OnceLock::new() }; 7];
        TABLES[self as usize]
            .get_or_init(|| self.def().lookup_table().into())
            .clone()
    }

    /// Seconds of timecode on the record at normal speed.
    pub fn seconds(self) -> f64 {
        let def = self.def();
        def.length as f64 / def.resolution as f64
    }
}

/// Register state → cycle, sorted by state.
type Table = Arc<[(u32, u32)]>;

/// Parity of the tapped bits.
fn lfsr(code: u32, taps: u32) -> u32 {
    (code & taps).count_ones() & 1
}

impl Def {
    fn mask(&self) -> u32 {
        ((1u64 << self.bits) - 1) as u32
    }

    /// The register one cycle on.
    fn fwd(&self, current: u32) -> u32 {
        let l = lfsr(current, self.taps | 1);
        (current >> 1) | (l << (self.bits - 1))
    }

    /// The register one cycle back.
    fn rev(&self, current: u32) -> u32 {
        let l = lfsr(current, (self.taps >> 1) | (1 << (self.bits - 1)));
        ((current << 1) & self.mask()) | l
    }

    /// Register state → cycle, sorted by state for a binary search.
    fn lookup_table(&self) -> Vec<(u32, u32)> {
        let mut table = Vec::with_capacity(self.length as usize);
        let mut current = self.seed;
        for n in 0..self.length {
            table.push((current, n));
            current = self.fwd(current);
        }
        table.sort_unstable();
        table
    }
}

/// Bits that must match the LFSR's prediction before a position counts.
const VALID_BITS: u32 = 24;
/// Peaks the reference level is averaged over.
const REF_PEAKS_AVG: f32 = 48.0;
/// Time constant of the zero (DC/rumble) tracker, seconds.
const ZERO_RC: f64 = 0.001;
/// Hysteresis around zero: xwax's 128 in 16-bit samples.
const THRESHOLD: f32 = 128.0 / 32768.0;
/// The alpha-beta pitch filter's gains (xwax's pitch.h).
const PITCH_ALPHA: f64 = 1.0 / 512.0;
const PITCH_BETA: f64 = PITCH_ALPHA / 1024.0;
/// Time constant of the calibration figures, seconds.
const METER_SECONDS: f64 = 0.3;

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    positive: bool,
    swapped: bool,
    zero: f32,
}

impl Channel {
    fn detect(&mut self, v: f32, alpha: f32) {
        self.swapped = false;
        if v > self.zero + THRESHOLD && !self.positive {
            self.swapped = true;
            self.positive = true;
        } else if v < self.zero - THRESHOLD && self.positive {
            self.swapped = true;
            self.positive = false;
        }
        self.zero += alpha * (v - self.zero);
    }
}

/// Decodes one stereo timecode signal.
pub struct Decoder {
    def: Def,
    table: Table,
    dt: f64,
    zero_alpha: f32,
    primary: Channel,
    secondary: Channel,
    forwards: bool,
    bitstream: u32,
    timecode: u32,
    valid_counter: u32,
    ref_level: f32,
    /// Samples since the last bit.
    ticker: u32,
    // Alpha-beta filter: position residual and velocity (= speed).
    pitch_x: f64,
    pitch_v: f64,
    // Calibration meters (exponential averages).
    meter_alpha: f64,
    power: [f64; 2],
    cross: f64,
    quality: f64,
}

impl Decoder {
    pub fn new(timecode: Timecode, sample_rate: u32) -> Decoder {
        let def = timecode.def();
        let dt = 1.0 / sample_rate as f64;
        Decoder {
            def,
            table: timecode.table(),
            dt,
            zero_alpha: (dt / (ZERO_RC + dt)) as f32,
            primary: Channel::default(),
            secondary: Channel::default(),
            forwards: true,
            bitstream: 0,
            timecode: 0,
            valid_counter: 0,
            ref_level: 0.0,
            ticker: 0,
            pitch_x: 0.0,
            pitch_v: 0.0,
            meter_alpha: dt / (METER_SECONDS + dt),
            power: [0.0; 2],
            cross: 0.0,
            quality: 0.0,
        }
    }

    /// One stereo frame from the input pair (left, right).
    pub fn sample(&mut self, left: f32, right: f32) {
        let (primary, secondary) = if self.def.flags & SWITCH_PRIMARY != 0 {
            (left, right)
        } else {
            (right, left)
        };
        let a = self.meter_alpha;
        self.power[0] += a * ((left * left) as f64 - self.power[0]);
        self.power[1] += a * ((right * right) as f64 - self.power[1]);
        self.cross += a * ((left * right) as f64 - self.cross);

        self.primary.detect(primary, self.zero_alpha);
        self.secondary.detect(secondary, self.zero_alpha);
        let (p, s) = (self.primary, self.secondary);
        let mut dx = 0.0;
        if p.swapped || s.swapped {
            let mut forwards = if p.swapped {
                p.positive != s.positive
            } else {
                p.positive == s.positive
            };
            if self.def.flags & SWITCH_PHASE != 0 {
                forwards = !forwards;
            }
            if forwards != self.forwards {
                self.forwards = forwards;
                self.valid_counter = 0;
            }
            // Four crossings per carrier cycle.
            dx = 1.0 / self.def.resolution as f64 / 4.0;
            if !self.forwards {
                dx = -dx;
            }
        }
        self.observe(dx);
        let read_on_positive = self.def.flags & SWITCH_POLARITY == 0;
        if s.swapped && p.positive == read_on_positive {
            self.bit((primary - p.zero).abs());
        } else {
            self.ticker = self.ticker.saturating_add(1);
        }
    }

    /// The alpha-beta filter: `dx` seconds of record moved since the last
    /// sample.
    fn observe(&mut self, dx: f64) {
        let predicted_x = self.pitch_x + self.pitch_v * self.dt;
        let residual = dx - predicted_x;
        self.pitch_x = predicted_x + residual * PITCH_ALPHA;
        self.pitch_v += residual * PITCH_BETA / self.dt;
        self.pitch_x -= dx;
    }

    /// A bit (peak amplitude `m`) at a carrier peak.
    fn bit(&mut self, m: f32) {
        let b = (m > self.ref_level) as u32;
        let def = self.def;
        if self.forwards {
            self.timecode = def.fwd(self.timecode);
            self.bitstream = (self.bitstream >> 1) | (b << (def.bits - 1));
        } else {
            self.timecode = def.rev(self.timecode);
            self.bitstream = ((self.bitstream << 1) & def.mask()) | b;
        }
        let matched = self.timecode == self.bitstream;
        if matched {
            self.valid_counter = self.valid_counter.saturating_add(1);
        } else {
            self.timecode = self.bitstream;
            self.valid_counter = 0;
        }
        self.quality += (matched as u8 as f64 - self.quality) / REF_PEAKS_AVG as f64;
        self.ticker = 0;
        self.ref_level += (m - self.ref_level) / REF_PEAKS_AVG;
    }

    /// Speed and direction: 1.0 is normal speed forwards, negative backwards.
    pub fn pitch(&self) -> f64 {
        self.pitch_v
    }

    /// Where the needle is, in seconds from the start of the timecode,
    /// once enough bits in a row have checked out.
    pub fn position(&self) -> Option<f64> {
        if self.valid_counter <= VALID_BITS {
            return None;
        }
        let i = self
            .table
            .binary_search_by_key(&self.bitstream, |&(state, _)| state)
            .ok()?;
        let mut cycle = self.table[i].1 as f64;
        // The register names the newest bit's cycle; backwards, the newest
        // bit read is the oldest in the register.
        if !self.forwards {
            cycle -= (self.def.bits - 1) as f64;
        }
        let since = self.ticker as f64 * self.dt * self.pitch_v;
        Some(cycle / self.def.resolution as f64 + since)
    }

    /// Calibration figures.
    pub fn reading(&self) -> DvsReading {
        let [l, r] = self.power;
        let level = (l + r) / 2.0;
        let correlation = if l > 0.0 && r > 0.0 {
            (self.cross / (l * r).sqrt()).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        DvsReading {
            pitch: self.pitch(),
            position_secs: self.position(),
            level_db: if level > 1e-12 {
                (10.0 * level.log10()) as f32
            } else {
                -120.0
            },
            phase_degrees: correlation.acos().to_degrees() as f32,
            quality: (self.quality * 100.0) as f32,
        }
    }
}

/// A deck's decoded timecode and calibration figures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, JsonSchema)]
pub struct DvsReading {
    /// Speed and direction: 1.0 = normal speed forwards, −1.0 backwards.
    pub pitch: f64,
    /// Needle position in seconds of timecode, when the code is readable.
    pub position_secs: Option<f64>,
    /// Signal level (RMS of both channels), dBFS. About −20 to −6 is good.
    pub level_db: f32,
    /// Phase difference between the channels in degrees: 90 is right; far
    /// off means a channel is miswired or a cartridge is faulty.
    pub phase_degrees: f32,
    /// Percent of recent bits that matched the code's next expected bit;
    /// above ~90 is clean.
    pub quality: f32,
}

/// One deck's reading as atomics, written by the input callback.
#[derive(Default)]
struct Slot {
    mode: AtomicU8,
    pitch: AtomicU64,
    /// f64 bits; NaN when unknown.
    position: AtomicU64,
    level_db: AtomicU64,
    phase: AtomicU64,
    quality: AtomicU64,
}

/// Where decoded readings meet the audio thread.
#[derive(Default)]
pub(crate) struct Bus {
    decks: [Slot; DECKS],
}

fn store(a: &AtomicU64, v: f64) {
    a.store(v.to_bits(), Ordering::Relaxed);
}
fn load(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Ordering::Relaxed))
}

impl Bus {
    pub(crate) fn set_mode(&self, deck: usize, mode: DvsMode) {
        self.decks[deck].mode.store(mode as u8, Ordering::Relaxed);
    }

    pub(crate) fn mode(&self, deck: usize) -> DvsMode {
        match self.decks[deck].mode.load(Ordering::Relaxed) {
            1 => DvsMode::Relative,
            2 => DvsMode::Absolute,
            _ => DvsMode::Internal,
        }
    }

    fn publish(&self, deck: usize, r: &DvsReading) {
        let s = &self.decks[deck];
        store(&s.pitch, r.pitch);
        store(&s.position, r.position_secs.unwrap_or(f64::NAN));
        store(&s.level_db, r.level_db as f64);
        store(&s.phase, r.phase_degrees as f64);
        store(&s.quality, r.quality as f64);
    }

    /// No signal any more (input closed): the deck stops.
    fn clear(&self, deck: usize) {
        self.publish(
            deck,
            &DvsReading {
                level_db: -120.0,
                ..Default::default()
            },
        );
    }

    pub(crate) fn reading(&self, deck: usize) -> DvsReading {
        let s = &self.decks[deck];
        let position = load(&s.position);
        DvsReading {
            pitch: load(&s.pitch),
            position_secs: (!position.is_nan()).then_some(position),
            level_db: load(&s.level_db) as f32,
            phase_degrees: load(&s.phase) as f32,
            quality: load(&s.quality) as f32,
        }
    }
}

/// Position errors larger than this (a needle drop) jump the deck.
const NEEDLE_DROP_SECONDS: f64 = 0.1;
/// How quickly absolute mode pulls the deck onto the record's position.
const POSITION_CORRECTION_SECONDS: f64 = 0.25;
const MAX_POSITION_CORRECTION: f64 = 0.05;

/// Audio thread, once per block: drives a deck in DVS mode from its
/// reading. Returns its speed (≥ 0; direction goes in `reverse`), or None
/// for a deck on its own transport. `was` is the mode last block.
pub(crate) fn drive(bus: &Bus, deck: usize, d: &mut Deck, was: DvsMode) -> Option<f64> {
    let mode = bus.mode(deck);
    if mode == DvsMode::Internal {
        if was != DvsMode::Internal {
            d.reverse = false;
        }
        return None;
    }
    if !d.loaded() {
        return None;
    }
    if !d.play_latched {
        // The record is the transport: the deck runs, at the record's speed.
        d.play();
    }
    let reading = bus.reading(deck);
    let mut speed = reading.pitch;
    if mode == DvsMode::Absolute
        && let Some(target) = reading.position_secs
    {
        let error = target - d.pos;
        if error.abs() > NEEDLE_DROP_SECONDS {
            d.jump_to(target);
        } else {
            speed += (error / POSITION_CORRECTION_SECONDS)
                .clamp(-MAX_POSITION_CORRECTION, MAX_POSITION_CORRECTION);
        }
    }
    d.reverse = speed < 0.0;
    Some(speed.abs())
}

/// Which decks read which input pair.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DvsConfig {
    /// Audio input device (a name from the input list); None = the default input.
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub decks: Vec<DvsDeckConfig>,
}

/// One deck's DVS setting.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DvsDeckConfig {
    /// Deck 1–4.
    pub deck: u8,
    #[serde(default)]
    pub mode: DvsMode,
    #[serde(default)]
    pub timecode: Timecode,
    /// First input of the stereo pair, from 1 (deck 1 on 1–2, deck 2 on 3–4 by default).
    pub input: u16,
}

/// Decoders for the decks in DVS mode, fed from one input device.
pub(crate) struct Input {
    decks: Vec<(usize, usize, Decoder)>,
    bus: Arc<Bus>,
    frames: u32,
    publish_every: u32,
}

impl Input {
    /// Builds the decoders (and their lookup tables): not on the audio thread.
    pub(crate) fn new(config: &DvsConfig, bus: Arc<Bus>, sample_rate: u32) -> Input {
        let decks = config
            .decks
            .iter()
            .filter(|d| d.mode != DvsMode::Internal && (1..=DECKS as u8).contains(&d.deck))
            .map(|d| {
                (
                    d.deck as usize - 1,
                    d.input.max(1) as usize - 1,
                    Decoder::new(d.timecode, sample_rate),
                )
            })
            .collect();
        Input {
            decks,
            bus,
            frames: 0,
            // About 1 ms.
            publish_every: (sample_rate / 1000).max(1),
        }
    }

    /// Interleaved frames of `channels` samples.
    pub(crate) fn process<T>(&mut self, data: &[T], channels: usize)
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        for frame in data.chunks_exact(channels.max(1)) {
            for (_, input, decoder) in &mut self.decks {
                if let (Some(&l), Some(&r)) = (frame.get(*input), frame.get(*input + 1)) {
                    decoder.sample(
                        <f32 as FromSample<T>>::from_sample_(l),
                        <f32 as FromSample<T>>::from_sample_(r),
                    );
                }
            }
            self.frames += 1;
            if self.frames >= self.publish_every {
                self.frames = 0;
                self.publish();
            }
        }
    }

    fn publish(&self) {
        for (deck, _, decoder) in &self.decks {
            self.bus.publish(*deck, &decoder.reading());
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        for (deck, _, _) in &self.decks {
            self.bus.clear(*deck);
        }
    }
}

/// The input stream's thread (cpal streams aren't `Send`).
pub(crate) struct InputThread {
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
    pub device: String,
    pub sample_rate: u32,
}

impl Drop for InputThread {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn input_name(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "Unknown device".into())
}

/// Connected audio input devices and their input counts.
pub fn input_devices() -> Vec<(String, u16)> {
    let Ok(devices) = cpal::default_host().input_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| {
            let channels = d.default_input_config().ok()?.channels();
            Some((input_name(&d), channels))
        })
        .collect()
}

/// Opens the input and starts decoding on its callback.
pub(crate) fn start_input(config: &DvsConfig, bus: Arc<Bus>) -> Result<InputThread> {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let config = config.clone();
    let thread = std::thread::Builder::new()
        .name("tuneox-dvs-in".into())
        .spawn(move || {
            let stream = open_input(&config, bus);
            let stream = match stream {
                Ok((stream, info)) => {
                    let _ = ready_tx.send(Ok(info));
                    stream
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            let _ = stop_rx.recv();
            drop(stream);
        })
        .map_err(|e| Error::Output(format!("couldn't start the DVS input thread: {e}")))?;
    match ready_rx.recv() {
        Ok(Ok((device, sample_rate))) => Ok(InputThread {
            stop: stop_tx,
            thread: Some(thread),
            device,
            sample_rate,
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(Error::Output(e))
        }
        Err(_) => Err(Error::Output("the DVS input thread stopped".into())),
    }
}

type Opened = (cpal::Stream, (String, u32));

fn open_input(config: &DvsConfig, bus: Arc<Bus>) -> std::result::Result<Opened, String> {
    let host = cpal::default_host();
    let device = match &config.device {
        Some(want) => host
            .input_devices()
            .map_err(|e| e.to_string())?
            .find(|d| &input_name(d) == want)
            .ok_or_else(|| format!("{want} isn't connected"))?,
        None => host.default_input_device().ok_or("no audio input device")?,
    };
    let name = input_name(&device);
    let supported = device
        .default_input_config()
        .map_err(|e| format!("{name}: {e}"))?;
    let channels = supported.channels();
    for d in config.decks.iter().filter(|d| d.mode != DvsMode::Internal) {
        if d.input == 0 || d.input >= channels {
            return Err(format!(
                "{name} has {channels} {}; deck {} can't use inputs {}–{}",
                if channels == 1 { "input" } else { "inputs" },
                d.deck,
                d.input,
                d.input + 1
            ));
        }
    }
    let rate = supported.sample_rate();
    let input = Input::new(config, bus, rate);
    let stream_config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, stream_config, input),
        SampleFormat::I16 => build::<i16>(&device, stream_config, input),
        SampleFormat::I32 => build::<i32>(&device, stream_config, input),
        other => return Err(format!("{name}: unsupported sample format {other}")),
    }
    .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    Ok((stream, (name, rate)))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut input: Input,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let failed = Arc::new(AtomicBool::new(false));
    device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| input.process(data, channels),
        move |_| failed.store(true, Ordering::Relaxed),
        None,
    )
}

/// The engine handle's DVS state.
#[derive(Default)]
pub(crate) struct EngineDvs {
    config: DvsConfig,
    input: Option<InputThread>,
    /// Offline engine: decoders fed by [`crate::Engine::feed_dvs_input`].
    offline: Option<Input>,
}

/// DVS settings, the input in use and each deck's reading (calibration).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DvsStatus {
    pub config: DvsConfig,
    /// The input device open for DVS, if any deck is in DVS mode.
    pub device: Option<String>,
    pub sample_rate: Option<u32>,
    pub decks: Vec<DvsDeckStatus>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DvsDeckStatus {
    pub deck: u8,
    pub mode: DvsMode,
    pub reading: DvsReading,
}

impl crate::Engine {
    /// Sets which decks follow timecode, on which input pair, and opens the
    /// input (or closes it when no deck uses DVS). Decks left out are INT.
    pub fn set_dvs(&self, config: DvsConfig) -> Result<DvsStatus> {
        for d in &config.decks {
            if !(1..=DECKS as u8).contains(&d.deck) {
                return Err(Error::InvalidDeck(d.deck));
            }
            if d.input == 0 {
                return Err(Error::InvalidInput("inputs are numbered from 1".into()));
            }
        }
        let bus = self.inner.shared.dvs.clone();
        let mode = |deck: usize| {
            config
                .decks
                .iter()
                .rev()
                .find(|d| d.deck as usize == deck + 1)
                .map_or(DvsMode::Internal, |d| d.mode)
        };
        {
            let mut dvs = crate::engine::lock(&self.inner.dvs);
            dvs.input = None;
            dvs.offline = None;
            if (0..DECKS).any(|d| mode(d) != DvsMode::Internal) {
                if self.is_offline() {
                    dvs.offline = Some(Input::new(&config, bus.clone(), self.sample_rate()));
                } else {
                    match start_input(&config, bus.clone()) {
                        Ok(input) => dvs.input = Some(input),
                        Err(e) => {
                            for deck in 0..DECKS {
                                bus.set_mode(deck, DvsMode::Internal);
                            }
                            dvs.config
                                .decks
                                .iter_mut()
                                .for_each(|d| d.mode = DvsMode::Internal);
                            return Err(e);
                        }
                    }
                }
            }
            for deck in 0..DECKS {
                bus.set_mode(deck, mode(deck));
            }
            dvs.config = config;
        }
        Ok(self.dvs_status())
    }

    /// DVS settings and each deck's timecode reading: speed, position,
    /// signal level, channel phase and decode quality.
    pub fn dvs_status(&self) -> DvsStatus {
        let dvs = crate::engine::lock(&self.inner.dvs);
        let bus = &self.inner.shared.dvs;
        DvsStatus {
            config: dvs.config.clone(),
            device: dvs.input.as_ref().map(|i| i.device.clone()),
            sample_rate: dvs
                .input
                .as_ref()
                .map(|i| i.sample_rate)
                .or(dvs.offline.as_ref().map(|_| self.sample_rate())),
            decks: (0..DECKS)
                .map(|d| DvsDeckStatus {
                    deck: d as u8 + 1,
                    mode: bus.mode(d),
                    reading: bus.reading(d),
                })
                .collect(),
        }
    }

    /// Offline engine only: input samples (interleaved, `channels` per
    /// frame, at the engine's rate) for the DVS decoders, as an audio
    /// interface would deliver them.
    pub fn feed_dvs_input(&self, data: &[f32], channels: usize) -> Result<()> {
        if !self.is_offline() {
            return Err(Error::InvalidInput(
                "DVS input comes from the audio interface".into(),
            ));
        }
        let mut dvs = crate::engine::lock(&self.inner.dvs);
        let input = dvs
            .offline
            .as_mut()
            .ok_or_else(|| Error::InvalidInput("no deck is in DVS mode".into()))?;
        input.process(data, channels);
        Ok(())
    }
}

/// Test signals: timecode synthesized from its definition.
pub mod signal {
    use super::*;

    /// A timecode signal: `seconds` of stereo at `rate`, starting `start`
    /// seconds into the code and moving at `speed` (negative = backwards).
    /// The newest bit of each cycle's register sets the bit channel's
    /// amplitude (1 loud, 0 quieter), as the decoder reads it.
    pub fn synthesize(
        timecode: Timecode,
        rate: u32,
        start: f64,
        speed: f64,
        seconds: f64,
    ) -> Vec<f32> {
        let def = timecode.def();
        let res = def.resolution as f64;
        let frames = (seconds * rate as f64) as usize;
        let end = start + speed * seconds;
        let last = (start.max(end) * res) as usize + 2;
        let mut bits = Vec::with_capacity(last + 1);
        let mut state = def.seed;
        for _ in 0..=last {
            bits.push(state >> (def.bits - 1) & 1);
            state = def.fwd(state);
        }
        let phase_sign = if def.flags & SWITCH_PHASE != 0 {
            1.0
        } else {
            -1.0
        };
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let cycles = (start + speed * i as f64 / rate as f64) * res;
            let theta = std::f64::consts::TAU * cycles;
            let bit = bits[cycles.max(0.0).floor() as usize];
            let amplitude = if bit == 1 { 0.5 } else { 0.3 };
            let primary = (amplitude * theta.sin()) as f32;
            // The other channel lags by 90° (leads, for SWITCH_PHASE codes).
            let secondary = (0.5 * phase_sign * theta.cos()) as f32;
            if def.flags & SWITCH_PRIMARY != 0 {
                out.extend([primary, secondary]);
            } else {
                out.extend([secondary, primary]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::signal::synthesize;
    use super::*;

    const RATE: u32 = 44_100;
    const ALL: [Timecode; 7] = [
        Timecode::Serato2a,
        Timecode::Serato2b,
        Timecode::SeratoCd,
        Timecode::TraktorA,
        Timecode::TraktorB,
        Timecode::PioneerA,
        Timecode::PioneerB,
    ];

    fn decode(timecode: Timecode, start: f64, speed: f64, seconds: f64) -> Decoder {
        let mut decoder = Decoder::new(timecode, RATE);
        for [l, r] in synthesize(timecode, RATE, start, speed, seconds)
            .as_chunks::<2>()
            .0
        {
            decoder.sample(*l, *r);
        }
        decoder
    }

    #[test]
    fn lfsr_steps_back_and_forth() {
        for tc in ALL {
            let def = tc.def();
            let mut s = def.seed;
            for _ in 0..1000 {
                let next = def.fwd(s);
                assert_eq!(def.rev(next), s, "{tc:?}");
                s = next;
            }
        }
    }

    #[test]
    fn dvs_decodes_pitch_and_position_of_every_timecode() {
        for tc in ALL {
            for (start, speed) in [(30.0, 1.0), (100.0, 0.5), (200.0, 1.08), (60.0, -1.0)] {
                let seconds = 2.0;
                let d = decode(tc, start, speed, seconds);
                let r = d.reading();
                assert!(
                    (r.pitch - speed).abs() < 0.01 * speed.abs().max(1.0),
                    "{tc:?} at {speed}: pitch {}",
                    r.pitch
                );
                let expected = start + speed * seconds;
                let position = r
                    .position_secs
                    .unwrap_or_else(|| panic!("{tc:?} at {speed}: no position"));
                assert!(
                    (position - expected).abs() < 0.005,
                    "{tc:?} at {speed}: position {position}, expected {expected}"
                );
                assert!(r.quality > 90.0, "{tc:?}: quality {}", r.quality);
                assert!(
                    (r.phase_degrees - 90.0).abs() < 5.0,
                    "{tc:?}: phase {}",
                    r.phase_degrees
                );
            }
        }
    }

    #[test]
    fn dvs_without_signal_has_no_position_and_stops() {
        let mut d = decode(Timecode::Serato2a, 10.0, 1.0, 1.0);
        for _ in 0..RATE * 3 {
            d.sample(0.0, 0.0);
        }
        let r = d.reading();
        assert!(r.pitch.abs() < 0.05, "pitch {}", r.pitch);
        assert!(r.level_db < -40.0, "level {}", r.level_db);
    }
}

#[cfg(test)]
mod engine_tests {
    use super::signal::synthesize;
    use super::*;
    use crate::{Engine, LoadRequest, Source};

    const RATE: u32 = 48_000;

    /// Feeds `seconds` of timecode while the engine renders, 10 ms at a time.
    fn play_record(engine: &Engine, start: f64, speed: f64, seconds: f64) {
        let signal = synthesize(Timecode::Serato2a, RATE, start, speed, seconds);
        let mut out = vec![0.0; RATE as usize / 100 * 2];
        for chunk in signal.chunks(out.len()) {
            engine.feed_dvs_input(chunk, 2).unwrap();
            engine.render(&mut out);
        }
    }

    fn config(mode: DvsMode) -> DvsConfig {
        DvsConfig {
            device: None,
            decks: vec![DvsDeckConfig {
                deck: 1,
                mode,
                timecode: Timecode::Serato2a,
                input: 1,
            }],
        }
    }

    #[test]
    fn dvs_deck_follows_the_record() {
        let engine = Engine::offline(RATE);
        engine
            .load(
                1,
                LoadRequest {
                    track_id: None,
                    source: Source::Samples {
                        sample_rate: RATE,
                        channels: 2,
                        samples: vec![0.0; 120 * RATE as usize * 2],
                    },
                    beat_grid: None,
                    cues: vec![],
                    bpm: Some(120.0),
                    duration_secs: None,
                    auto_gain_db: None,
                },
            )
            .unwrap();
        let status = engine.set_dvs(config(DvsMode::Relative)).unwrap();
        assert_eq!(status.decks[0].mode, DvsMode::Relative);
        assert_eq!(status.decks[1].mode, DvsMode::Internal);

        // Relative: the record's speed, not its position.
        play_record(&engine, 10.0, 1.0, 2.0);
        let deck = engine.deck(1).unwrap();
        assert!(deck.playing);
        assert!((deck.rate - 1.0).abs() < 0.01, "rate {}", deck.rate);
        let moved = deck.position_us as f64 / 1e6;
        assert!((1.5..2.05).contains(&moved), "moved {moved} s");

        // Slowed to 33⅓ from 45 RPM.
        play_record(&engine, 12.0, 0.74, 2.0);
        assert!((engine.deck(1).unwrap().rate - 0.74).abs() < 0.01);

        // Absolute: a needle drop at 30 s jumps there, and it tracks.
        engine.set_dvs(config(DvsMode::Absolute)).unwrap();
        play_record(&engine, 30.0, 1.0, 1.0);
        let at = engine.deck(1).unwrap().position_us as f64 / 1e6;
        assert!((at - 31.0).abs() < 0.02, "at {at} s, expected 31");

        // Backwards.
        play_record(&engine, 31.0, -1.0, 1.0);
        let deck = engine.deck(1).unwrap();
        assert!(deck.reverse);
        let at = deck.position_us as f64 / 1e6;
        assert!((at - 30.0).abs() < 0.03, "at {at} s, expected 30");

        // The calibration readout.
        play_record(&engine, 40.0, 1.0, 0.5);
        let reading = engine.dvs_status().decks[0].reading;
        assert!(reading.quality > 90.0, "quality {}", reading.quality);
        assert!((reading.phase_degrees - 90.0).abs() < 5.0);
        assert!(
            (-20.0..-3.0).contains(&reading.level_db),
            "level {}",
            reading.level_db
        );

        // Back to INT: forwards on the deck's own tempo.
        engine.set_dvs(config(DvsMode::Internal)).unwrap();
        let mut out = vec![0.0; 960];
        engine.render(&mut out);
        let deck = engine.deck(1).unwrap();
        assert!(!deck.reverse);
        assert!(deck.playing);
        assert!((deck.rate - 1.0).abs() < 1e-9);
        assert!(engine.feed_dvs_input(&[0.0; 4], 2).is_err());
    }
}
