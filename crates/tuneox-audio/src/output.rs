//! The audio device, on a dedicated thread.
//!
//! The thread opens the default output with cpal and owns the stream, so the
//! engine handle stays `Send + Sync` whatever the platform's stream type is.
//! The audio callback renders straight from the [`Core`]: it `try_lock`s it
//! (never contended in realtime mode, so that's one atomic swap, and on the
//! off chance it is contended the callback outputs silence instead of
//! waiting). If no device can be opened, or the device disappears, the
//! thread keeps the core running silently on a timer so decks keep moving,
//! and retries the device every few seconds. A chosen device that isn't
//! connected gives way to the default output until it comes back.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, OutputCallbackInfo, SampleFormat, SizedSample};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::{Core, MAX_BLOCK};
use crate::engine::Shared;
use crate::state::OutputInfo;
use crate::{Error, Result};

/// Requested device buffer: 256 frames is 5.3 ms at 48 kHz.
const PREFERRED_BUFFER: u32 = 256;
/// Block size of the silent fallback clock.
const SILENT_BLOCK: usize = 512;
/// How often to try the device again while running silently.
const RETRY: Duration = Duration::from_secs(5);

pub(crate) enum OutputMessage {
    Stop,
    /// The stream died (device unplugged, …): reopen.
    Failed(String),
    /// The choice of device changed: reopen.
    Reopen,
}

/// Which output to use. Leave a field out for the system's default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OutputChoice {
    /// A device name from `output_devices`.
    #[serde(default)]
    pub device: Option<String>,
    /// Frames per buffer: smaller is less latency, more risk of dropouts.
    #[serde(default)]
    pub buffer_frames: Option<u32>,
    #[serde(default)]
    pub sample_rate: Option<u32>,
    /// What goes to which of the device's outputs.
    #[serde(default)]
    pub routing: OutputRouting,
}

/// Internal: TuneOx mixes. External: each deck goes out unmixed to its own
/// pair, for a hardware mixer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MixerMode {
    #[default]
    Internal,
    External,
}

/// Which of the device's outputs each signal uses. Outputs are numbered
/// from 1; a pair starting at n is outputs n and n + 1. A pair past the
/// device's last output isn't played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct OutputRouting {
    pub mode: MixerMode,
    /// The master's pair (external mode: deck 1's, with deck 2 on the next).
    pub master: u16,
    /// The headphones' pair, if they have their own.
    pub phones: Option<u16>,
    /// Split headphones: cue (mono) in the left ear, master (mono) in the
    /// right, on the headphones' pair, or without one on the master's.
    pub split_cue: bool,
    /// The booth output's pair.
    pub booth: Option<u16>,
}

impl Default for OutputRouting {
    fn default() -> Self {
        Self {
            mode: MixerMode::Internal,
            master: 1,
            phones: None,
            split_cue: false,
            booth: None,
        }
    }
}

/// One frame of each signal, to be routed.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Buses {
    pub master: [f32; 2],
    /// The cued channels, pre-fader.
    pub cue: [f32; 2],
    /// Deck 1 and 2, unmixed.
    pub decks: [[f32; 2]; crate::deck::DECKS],
    /// Headphones' cue/master mix (0 = cue), headphone level, booth level.
    pub cue_mix: f32,
    pub phones_level: f32,
    pub booth_level: f32,
}

/// Writes one output frame (`out.len()` outputs) from the buses.
pub(crate) fn route(out: &mut [f32], b: &Buses, r: &OutputRouting) {
    out.fill(0.0);
    if out.len() == 1 {
        out[0] = (b.master[0] + b.master[1]) * 0.5;
        return;
    }
    let mut put = |first: u16, s: [f32; 2]| {
        let i = first.max(1) as usize - 1;
        if i + 1 < out.len() {
            out[i] += s[0].clamp(-1.0, 1.0);
            out[i + 1] += s[1].clamp(-1.0, 1.0);
        }
    };
    if r.mode == MixerMode::External {
        // Each deck on its own pair, from the master pair on.
        for (d, deck) in b.decks.into_iter().enumerate() {
            put(r.master + 2 * d as u16, deck);
        }
        return;
    }
    let level = b.phones_level;
    if r.split_cue {
        let mono = |s: [f32; 2]| (s[0] + s[1]) * 0.5 * level;
        let split = [mono(b.cue), mono(b.master)];
        match r.phones {
            Some(phones) => {
                put(r.master, b.master);
                put(phones, split);
            }
            None => put(r.master, split),
        }
    } else {
        put(r.master, b.master);
        if let Some(phones) = r.phones {
            let mix = |c: f32, m: f32| (c + (m - c) * b.cue_mix) * level;
            put(
                phones,
                [mix(b.cue[0], b.master[0]), mix(b.cue[1], b.master[1])],
            );
        }
    }
    if let Some(booth) = r.booth {
        put(booth, b.master.map(|x| x * b.booth_level));
    }
}

/// An output device and what it supports.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct OutputDevice {
    pub name: String,
    /// The system's default output.
    pub default: bool,
    /// Common rates it supports, and its default first.
    pub sample_rates: Vec<u32>,
    /// Smallest and largest buffer it takes, in frames, if it says.
    pub buffer_frames: Option<(u32, u32)>,
}

fn device_name(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "default output".to_string())
}

/// The output devices connected now.
pub fn output_devices() -> Vec<OutputDevice> {
    const COMMON: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
    let host = cpal::default_host();
    let default = host.default_output_device().map(|d| device_name(&d));
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|device| {
            let config = device.default_output_config().ok()?;
            let name = device_name(&device);
            let mut sample_rates = vec![config.sample_rate()];
            if let Ok(ranges) = device.supported_output_configs() {
                for range in ranges {
                    for rate in COMMON {
                        if (range.min_sample_rate()..=range.max_sample_rate()).contains(&rate)
                            && !sample_rates.contains(&rate)
                        {
                            sample_rates.push(rate);
                        }
                    }
                }
            }
            sample_rates[1..].sort_unstable();
            let buffer_frames = match *config.buffer_size() {
                cpal::SupportedBufferSize::Range { min, max } => Some((min, max)),
                cpal::SupportedBufferSize::Unknown => None,
            };
            Some(OutputDevice {
                default: default.as_ref() == Some(&name),
                name,
                sample_rates,
                buffer_frames,
            })
        })
        .collect()
}

/// Starts the output thread. It returns at once: opening a device can take
/// a moment, and commands simply wait for the first callback to apply them
/// (`Shared::output_ready` says when audio, or the silent fallback, runs).
pub(crate) fn start(shared: Arc<Shared>) -> Result<(mpsc::Sender<OutputMessage>, JoinHandle<()>)> {
    let (tx, rx) = mpsc::channel();
    let thread_tx = tx.clone();
    let thread = std::thread::Builder::new()
        .name("tuneox-audio-out".into())
        .spawn(move || run(shared, rx, thread_tx))
        .map_err(|e| Error::Output(format!("couldn't start the audio thread: {e}")))?;
    Ok((tx, thread))
}

fn run(shared: Arc<Shared>, rx: mpsc::Receiver<OutputMessage>, tx: mpsc::Sender<OutputMessage>) {
    // A stream that fails is reopened at once, one time: switching a Mac
    // device's sample rate invalidates the stream that asked for it.
    let mut retried = false;
    loop {
        if shared.shutdown.load(Ordering::Relaxed) {
            return;
        }
        let error = match open(&shared, tx.clone()) {
            Ok((stream, stand_in)) => {
                shared.output_ready.store(true, Ordering::Release);
                // On a stand-in for a chosen device, look for it now and then.
                let wait = if stand_in { RETRY } else { Duration::MAX };
                let reason = loop {
                    match rx.recv_timeout(wait) {
                        Ok(OutputMessage::Failed(message)) => break Some(message),
                        Ok(OutputMessage::Reopen) => break None,
                        Ok(OutputMessage::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => {
                            let want = lock(&shared.choice).device.clone();
                            if want.is_some_and(|w| find(&cpal::default_host(), &w).is_some()) {
                                break None;
                            }
                        }
                    }
                };
                drop(stream);
                match reason {
                    Some(_) if !retried => {
                        retried = true;
                        continue;
                    }
                    Some(message) => message,
                    None => {
                        retried = false;
                        continue;
                    }
                }
            }
            Err(message) => message,
        };
        let rate = lock(&shared.core).device_rate();
        *lock(&shared.output_info) = Some(OutputInfo {
            device: None,
            sample_rate: rate,
            channels: 2,
            latency_ms: 0.0,
            error: Some(error),
            note: None,
        });
        shared.output_ready.store(true, Ordering::Release);
        retried = false;
        if run_silent(&shared, &rx) {
            return;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Renders into nothing at real-time pace. Returns true when told to stop,
/// false when it's time to retry the device.
fn run_silent(shared: &Shared, rx: &mpsc::Receiver<OutputMessage>) -> bool {
    let started = Instant::now();
    let mut scratch = vec![0.0f32; SILENT_BLOCK * 2];
    let rate = lock(&shared.core).device_rate();
    let block = Duration::from_secs_f64(SILENT_BLOCK as f64 / rate as f64);
    let mut next = Instant::now();
    loop {
        next += block;
        let wait = next.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(OutputMessage::Stop) | Err(RecvTimeoutError::Disconnected) => return true,
            Ok(OutputMessage::Reopen) => return false,
            Ok(OutputMessage::Failed(_)) => {}
            Err(RecvTimeoutError::Timeout) => {}
        }
        let at_ms = shared.now_ms();
        lock(&shared.core).render_interleaved(&mut scratch, at_ms);
        if started.elapsed() > RETRY {
            return false;
        }
    }
}

fn find(host: &cpal::Host, name: &str) -> Option<cpal::Device> {
    host.output_devices().ok()?.find(|d| device_name(d) == name)
}

/// Opens the chosen output (or the default). Returns the stream, and
/// whether it's standing in for a chosen device that isn't connected.
fn open(
    shared: &Arc<Shared>,
    tx: mpsc::Sender<OutputMessage>,
) -> std::result::Result<(cpal::Stream, bool), String> {
    let choice = lock(&shared.choice).clone();
    let host = cpal::default_host();
    let chosen = choice.device.as_deref().and_then(|want| find(&host, want));
    let note = match (&choice.device, &chosen) {
        (Some(want), None) => Some(format!(
            "{want} isn't connected; using the default output until it is"
        )),
        _ => None,
    };
    let device = match chosen {
        Some(device) => device,
        None => host
            .default_output_device()
            .ok_or("no audio output device")?,
    };
    let name = device_name(&device);
    let default = device
        .default_output_config()
        .map_err(|e| format!("{name}: {e}"))?;
    // A chosen rate, in the default's sample format if the device has it.
    let supported = choice
        .sample_rate
        .filter(|_| note.is_none())
        .and_then(|rate| {
            let ranges: Vec<_> = device.supported_output_configs().ok()?.collect();
            let fits = |r: &&cpal::SupportedStreamConfigRange| {
                r.channels() >= 2.min(default.channels())
                    && (r.min_sample_rate()..=r.max_sample_rate()).contains(&rate)
            };
            let range = ranges
                .iter()
                .filter(fits)
                .find(|r| r.sample_format() == default.sample_format())
                .or_else(|| ranges.iter().find(fits))?;
            range.try_with_sample_rate(rate)
        })
        .unwrap_or(default);
    let sample_rate = supported.sample_rate();
    let channels = supported.channels();
    let mut config = supported.config();
    if let cpal::SupportedBufferSize::Range { min, max } = *supported.buffer_size() {
        let wanted = choice.buffer_frames.unwrap_or(PREFERRED_BUFFER);
        config.buffer_size = BufferSize::Fixed(wanted.clamp(min, max));
    }
    {
        let mut core = lock(&shared.core);
        core.set_device_rate(sample_rate);
        core.routing = choice.routing;
    }
    shared.device_rate.store(sample_rate, Ordering::Relaxed);

    let build = |config: cpal::StreamConfig| match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config, shared, tx.clone()),
        SampleFormat::F64 => build::<f64>(&device, config, shared, tx.clone()),
        SampleFormat::I32 => build::<i32>(&device, config, shared, tx.clone()),
        SampleFormat::I16 => build::<i16>(&device, config, shared, tx.clone()),
        SampleFormat::U16 => build::<u16>(&device, config, shared, tx.clone()),
        other => Err(format!("unsupported sample format {other}")),
    };
    let stream = match build(config) {
        Ok(stream) => stream,
        // Some devices refuse a fixed buffer size; take their default.
        Err(_) if config.buffer_size != BufferSize::Default => build(cpal::StreamConfig {
            buffer_size: BufferSize::Default,
            ..config
        })?,
        Err(e) => return Err(e),
    };
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    *lock(&shared.output_info) = Some(OutputInfo {
        device: Some(name),
        sample_rate,
        channels,
        latency_ms: 0.0,
        error: None,
        note: note.clone(),
    });
    Ok((stream, note.is_some()))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    shared: &Arc<Shared>,
    tx: mpsc::Sender<OutputMessage>,
) -> std::result::Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let callback_shared = shared.clone();
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], info: &OutputCallbackInfo| {
                let shared = &callback_shared;
                let timestamp = info.timestamp();
                let latency = timestamp.playback - timestamp.callback;
                shared
                    .latency_us
                    .store(latency.as_micros() as u64, Ordering::Relaxed);
                // What's rendered now is heard `latency` from now.
                let at_ms = shared.now_ms() + latency.as_secs_f64() * 1000.0;
                match shared.core.try_lock() {
                    Ok(mut core) => fill(&mut core, data, channels, at_ms),
                    Err(_) => data.fill(T::EQUILIBRIUM),
                }
            },
            move |error: cpal::Error| {
                use cpal::ErrorKind::*;
                if matches!(
                    error.kind(),
                    DeviceNotAvailable | StreamInvalidated | HostUnavailable
                ) {
                    let _ = tx.send(OutputMessage::Failed(error.to_string()));
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Most outputs a frame is routed to; any more stay silent.
const MAX_OUTPUTS: usize = 32;

/// Renders `data` (interleaved, `channels` per frame) from the core.
fn fill<T>(core: &mut Core, data: &mut [T], channels: usize, at_ms: f64)
where
    T: SizedSample + FromSample<f32>,
{
    let channels = channels.max(1);
    let used = channels.min(MAX_OUTPUTS);
    let ms_per_frame = 1000.0 / core.device_rate() as f64;
    let mut done = 0;
    let mut routed = [0f32; MAX_OUTPUTS];
    for chunk in data.chunks_mut(MAX_BLOCK * channels) {
        let frames = chunk.len() / channels;
        core.render_block(frames, at_ms + done as f64 * ms_per_frame);
        for (i, frame) in chunk.chunks_exact_mut(channels).enumerate() {
            route(&mut routed[..used], &core.buses(i), &core.routing);
            for (out, x) in frame
                .iter_mut()
                .zip(routed[..used].iter().chain(std::iter::repeat(&0.0)))
            {
                *out = T::from_sample(*x);
            }
        }
        done += frames;
    }
}
