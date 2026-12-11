//! Recording the master to a 24-bit WAV or AIFF file. The audio thread
//! pushes each block into a ring; a writer thread drains it to disk, so a
//! slow or full disk never holds up the audio. A write error (a full disk)
//! stops the writing, keeps what's written playable and is reported.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{Error, Result};

/// Seconds of audio the ring holds while the disk catches up.
const RING_SECONDS: usize = 10;
const POLL: Duration = Duration::from_millis(20);

/// A recording, finished or in progress.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Recording {
    pub path: String,
    pub seconds: f64,
    /// Frames the disk couldn't keep up with (lost), if any.
    pub dropped_frames: u64,
    /// Why writing stopped early (a full disk, …).
    pub error: Option<String>,
}

/// What the audio thread holds while recording.
pub(crate) struct Tap {
    pub ring: Producer<f32>,
    pub dropped: Arc<AtomicU64>,
}

impl Tap {
    /// Queues interleaved stereo frames; counts them as dropped if the
    /// ring is full.
    pub(crate) fn push(&mut self, block: &[f32]) {
        match self.ring.write_chunk_uninit(block.len()) {
            Ok(chunk) => {
                chunk.fill_from_iter(block.iter().copied());
            }
            Err(_) => {
                self.dropped
                    .fetch_add(block.len() as u64 / 2, Ordering::Relaxed);
            }
        }
    }
}

/// The writer thread's handle.
pub(crate) struct Writer {
    path: PathBuf,
    sample_rate: u32,
    frames: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Option<String>>,
}

impl Writer {
    pub(crate) fn status(&self) -> Recording {
        Recording {
            path: self.path.display().to_string(),
            seconds: self.frames.load(Ordering::Relaxed) as f64 / self.sample_rate as f64,
            dropped_frames: self.dropped.load(Ordering::Relaxed),
            error: None,
        }
    }

    /// Writes out what's queued, finishes the file and returns it. Unless
    /// `now`, it first waits for the engine to let go of the ring, so the
    /// last blocks are in.
    pub(crate) fn finish(self, now: bool) -> Recording {
        if now {
            self.stop.store(true, Ordering::Relaxed);
        }
        let mut status = self.status();
        status.error = self
            .thread
            .join()
            .unwrap_or_else(|_| Some("the recorder crashed".into()));
        status.seconds = self.frames.load(Ordering::Relaxed) as f64 / self.sample_rate as f64;
        status
    }
}

/// Opens `path` (`.aif`/`.aiff` for AIFF, else WAV) and starts writing.
pub(crate) fn start(path: &Path, sample_rate: u32) -> Result<(Tap, Writer)> {
    let aiff = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("aif") || e.eq_ignore_ascii_case("aiff"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| Error::InvalidInput(format!("{}: {e}", parent.display())))?;
    }
    let file =
        File::create(path).map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))?;
    let mut out = BufWriter::new(file);
    header(&mut out, aiff, sample_rate, 24, 0)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", path.display())))?;
    let (ring, mut rx) = RingBuffer::new(RING_SECONDS * sample_rate as usize * 2);
    let frames = Arc::new(AtomicU64::new(0));
    let dropped = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("tuneox-recorder".into())
        .spawn({
            let (frames, stop) = (frames.clone(), stop.clone());
            move || write_loop(out, &mut rx, aiff, sample_rate, &frames, &stop)
        })
        .map_err(|e| Error::InvalidInput(e.to_string()))?;
    Ok((
        Tap {
            ring,
            dropped: dropped.clone(),
        },
        Writer {
            path: path.to_path_buf(),
            sample_rate,
            frames,
            dropped,
            stop,
            thread,
        },
    ))
}

fn write_loop(
    mut out: BufWriter<File>,
    rx: &mut Consumer<f32>,
    aiff: bool,
    sample_rate: u32,
    frames: &AtomicU64,
    stop: &AtomicBool,
) -> Option<String> {
    let mut error: Option<String> = None;
    let mut written = 0u64;
    let mut bytes = Vec::new();
    loop {
        let n = rx.slots();
        if n == 0 {
            // Stopped (or the engine's gone) and everything's written.
            if stop.load(Ordering::Relaxed) || rx.is_abandoned() {
                break;
            }
            std::thread::sleep(POLL);
            continue;
        }
        let chunk = rx.read_chunk(n - n % 2).expect("slots are there");
        bytes.clear();
        for x in chunk.into_iter() {
            let v = (x.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            let b = v.to_le_bytes();
            if aiff {
                bytes.extend_from_slice(&[b[2], b[1], b[0]]);
            } else {
                bytes.extend_from_slice(&b[..3]);
            }
        }
        // ponytail: WAV/AIFF sizes are 32-bit, so a file stops at 4 GB (~4 h at 48 kHz); RF64 if longer sets matter.
        if error.is_none() && written + bytes.len() as u64 > u32::MAX as u64 - 64 {
            error = Some("the file reached 4 GB".into());
        }
        if error.is_none() {
            match out.write_all(&bytes) {
                Ok(()) => {
                    written += bytes.len() as u64;
                    frames.store(written / 6, Ordering::Relaxed);
                }
                Err(e) => error = Some(format!("writing stopped: {e}")),
            }
        }
    }
    let finished = out
        .flush()
        .and_then(|_| out.seek(SeekFrom::Start(0)))
        .and_then(|_| header(&mut out, aiff, sample_rate, 24, written as u32))
        .and_then(|_| out.flush());
    if let Err(e) = finished {
        error.get_or_insert(format!("finishing the file: {e}"));
    }
    error
}

/// The file header for `data` bytes of `bits`-bit (16 or 24) stereo.
pub(crate) fn header(
    out: &mut impl Write,
    aiff: bool,
    sample_rate: u32,
    bits: u16,
    data: u32,
) -> std::io::Result<()> {
    let frame = 2 * bits as u32 / 8;
    if aiff {
        out.write_all(b"FORM")?;
        out.write_all(&(4 + 26 + 16 + data).to_be_bytes())?;
        out.write_all(b"AIFFCOMM")?;
        out.write_all(&18u32.to_be_bytes())?;
        out.write_all(&2u16.to_be_bytes())?;
        out.write_all(&(data / frame).to_be_bytes())?;
        out.write_all(&bits.to_be_bytes())?;
        out.write_all(&extended(sample_rate))?;
        out.write_all(b"SSND")?;
        out.write_all(&(8 + data).to_be_bytes())?;
        out.write_all(&[0; 8])
    } else {
        out.write_all(b"RIFF")?;
        out.write_all(&(36 + data).to_le_bytes())?;
        out.write_all(b"WAVEfmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&1u16.to_le_bytes())?;
        out.write_all(&2u16.to_le_bytes())?;
        out.write_all(&sample_rate.to_le_bytes())?;
        out.write_all(&(sample_rate * frame).to_le_bytes())?;
        out.write_all(&(frame as u16).to_le_bytes())?;
        out.write_all(&bits.to_le_bytes())?;
        out.write_all(b"data")?;
        out.write_all(&data.to_le_bytes())
    }
}

/// An AIFF sample rate: an 80-bit extended float.
pub(crate) fn extended(value: u32) -> [u8; 10] {
    let mut mantissa = value as u64;
    let mut exponent: u16 = 16383 + 63;
    while mantissa & (1 << 63) == 0 {
        mantissa <<= 1;
        exponent -= 1;
    }
    let mut out = [0u8; 10];
    out[..2].copy_from_slice(&exponent.to_be_bytes());
    out[2..].copy_from_slice(&mantissa.to_be_bytes());
    out
}
