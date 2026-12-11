//! Writing whole audio files: WAV and AIFF (16 or 24-bit), MP3 (LAME) and
//! AAC (macOS AudioToolbox, through `afconvert`). Used to convert tracks,
//! split recordings and render edits.
//!
//! Encoders delay the audio (MP3 by LAME's 576 + the decoder's 529 frames,
//! AAC by 2112 frames of priming). TuneOx and rekordbox play that delay
//! rather than trimming it, so cues and grids would land late; the encoders
//! here drop that many frames from the start of the input instead, so the
//! new file plays in time with the old one.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::decode::Audio;

/// MP3 frames LAME's encoder and a decoder delay the audio by.
const MP3_DELAY: usize = 576 + 529;
/// Frames of priming AAC encoders put before the audio.
const AAC_DELAY: usize = 2112;

/// Writes `audio` as 16- or 24-bit WAV, or AIFF, through a hidden temporary
/// file beside `path`, so a failure leaves nothing half-written.
pub fn write_pcm(path: &Path, audio: &Audio, bits: u16, aiff: bool) -> std::io::Result<()> {
    if bits != 16 && bits != 24 {
        return Err(std::io::Error::other("bit depth must be 16 or 24"));
    }
    let bytes = audio.samples.len() as u64 * bits as u64 / 8;
    // ponytail: WAV/AIFF sizes are 32-bit, so a file stops at 4 GB; RF64 if longer files matter.
    if bytes > u32::MAX as u64 - 64 {
        return Err(std::io::Error::other(
            "too long for a WAV or AIFF file (4 GB)",
        ));
    }
    atomic(path, |file| {
        let mut out = BufWriter::new(file);
        crate::record::header(&mut out, aiff, audio.sample_rate, bits, bytes as u32)?;
        for &x in &audio.samples {
            if bits == 16 {
                let v = (x.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                out.write_all(&if aiff {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                })?;
            } else {
                let b = ((x.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32).to_le_bytes();
                out.write_all(&if aiff {
                    [b[2], b[1], b[0]]
                } else {
                    [b[0], b[1], b[2]]
                })?;
            }
        }
        out.flush()
    })
}

/// Encodes `audio` as a constant-bitrate MP3 at `kbps` (LAME).
pub fn write_mp3(path: &Path, audio: &Audio, kbps: u32) -> Result<(), String> {
    use mp3lame_encoder::{Bitrate, Builder, FlushNoGap, InterleavedPcm, Quality};
    let bitrate = match kbps {
        128 => Bitrate::Kbps128,
        160 => Bitrate::Kbps160,
        192 => Bitrate::Kbps192,
        224 => Bitrate::Kbps224,
        256 => Bitrate::Kbps256,
        320 => Bitrate::Kbps320,
        other => {
            return Err(format!(
                "MP3 bitrate {other} isn't one of 128, 160, 192, 224, 256, 320"
            ));
        }
    };
    let err = |e: &dyn std::fmt::Debug| format!("MP3 encoder: {e:?}");
    let mut builder = Builder::new().ok_or("couldn't start the MP3 encoder")?;
    builder.set_num_channels(2).map_err(|e| err(&e))?;
    builder
        .set_sample_rate(audio.sample_rate)
        .map_err(|e| err(&e))?;
    builder.set_brate(bitrate).map_err(|e| err(&e))?;
    builder.set_quality(Quality::Best).map_err(|e| err(&e))?;
    // No Xing/Info frame: players (and our decoder) would add a frame of
    // silence for it, moving every cue.
    builder.set_to_write_vbr_tag(false).map_err(|e| err(&e))?;
    let mut encoder = builder.build().map_err(|e| err(&e))?;
    let input = &audio.samples[(MP3_DELAY * 2).min(audio.samples.len())..];
    let mut out = Vec::new();
    for chunk in input.chunks(2 * 65536) {
        out.reserve(mp3lame_encoder::max_required_buffer_size(chunk.len() / 2));
        encoder
            .encode_to_vec(InterleavedPcm(chunk), &mut out)
            .map_err(|e| err(&e))?;
    }
    out.reserve(7200);
    encoder
        .flush_to_vec::<FlushNoGap>(&mut out)
        .map_err(|e| err(&e))?;
    atomic(path, |mut file| file.write_all(&out)).map_err(|e| e.to_string())
}

/// Encodes `audio` as AAC at `kbps` in an `.m4a`, with macOS's own encoder.
#[cfg(target_os = "macos")]
pub fn write_aac(path: &Path, audio: &Audio, kbps: u32) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let wav = dir.path().join("in.wav");
    let m4a = dir.path().join("out.m4a");
    let trimmed = Audio {
        sample_rate: audio.sample_rate,
        samples: audio.samples[(AAC_DELAY * 2).min(audio.samples.len())..].to_vec(),
    };
    write_pcm(&wav, &trimmed, 24, false).map_err(|e| e.to_string())?;
    let out = std::process::Command::new("/usr/bin/afconvert")
        .args(["-f", "m4af", "-d", "aac", "-b"])
        .arg((kbps * 1000).to_string())
        .arg(&wav)
        .arg(&m4a)
        .output()
        .map_err(|e| format!("couldn't run afconvert: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "afconvert failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    atomic(path, |mut file| {
        std::io::copy(&mut File::open(&m4a)?, &mut file).map(|_| ())
    })
    .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn write_aac(_path: &Path, _audio: &Audio, _kbps: u32) -> Result<(), String> {
    Err("converting to AAC needs macOS (its AudioToolbox encoder); convert to MP3, WAV or AIFF instead".into())
}

/// Writes `path` through a hidden `.part` file beside it, renamed into
/// place once complete.
fn atomic(path: &Path, write: impl FnOnce(File) -> std::io::Result<()>) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let part = dir.join(format!(".{name}.part"));
    let written = File::create(&part)
        .and_then(write)
        .and_then(|_| std::fs::rename(&part, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_file;

    /// 3 s of a 440 Hz sine at −6 dBFS with a full-scale click at 1.5 s.
    fn sine_with_click(rate: u32) -> Audio {
        let mut samples = Vec::new();
        for i in 0..rate as usize * 3 {
            let mut x = 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin();
            if i == rate as usize * 3 / 2 {
                x = 1.0;
            }
            samples.extend([x, x]);
        }
        Audio {
            sample_rate: rate,
            samples,
        }
    }

    /// Where the loudest sample is, in frames.
    fn peak_frame(audio: &Audio) -> usize {
        (0..audio.frames())
            .max_by(|&a, &b| {
                audio.samples[a * 2]
                    .abs()
                    .total_cmp(&audio.samples[b * 2].abs())
            })
            .unwrap()
    }

    /// RMS of the middle second, for the level check.
    fn rms(audio: &Audio) -> f32 {
        let r = audio.sample_rate as usize;
        let mid = &audio.samples[r * 2 / 4..r * 2 * 5 / 4];
        (mid.iter().map(|x| x * x).sum::<f32>() / mid.len() as f32).sqrt()
    }

    #[test]
    fn written_files_decode_back_in_time_and_at_level() {
        let dir = tempfile::tempdir().unwrap();
        let source = sine_with_click(44_100);
        let click = peak_frame(&source);
        let mut cases = vec!["a.wav", "b.aiff", "c.mp3"];
        if cfg!(target_os = "macos") {
            cases.push("d.m4a");
        }
        for name in cases {
            let path = dir.path().join(name);
            match name {
                "a.wav" => write_pcm(&path, &source, 24, false).unwrap(),
                "b.aiff" => write_pcm(&path, &source, 16, true).unwrap(),
                "c.mp3" => write_mp3(&path, &source, 320).unwrap(),
                _ => write_aac(&path, &source, 256).unwrap(),
            }
            let back = decode_file(&path).unwrap();
            assert_eq!(back.sample_rate, 44_100, "{name}");
            assert!(
                (back.duration_secs() - 3.0).abs() < 0.1,
                "{name}: {} s",
                back.duration_secs()
            );
            let shift = peak_frame(&back) as f32 - click as f32;
            assert!(shift.abs() <= 2.0, "{name}: the click moved {shift} frames");
            let level = rms(&back) / rms(&source);
            assert!((level - 1.0).abs() < 0.05, "{name}: level ×{level}");
        }
        // The 24-bit WAV is exact to 24 bits.
        let wav = decode_file(&dir.path().join("a.wav")).unwrap();
        let worst = wav
            .samples
            .iter()
            .zip(&source.samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(worst < 2.0 / 8_388_607.0, "{worst}");
    }
}
