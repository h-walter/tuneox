//! Analysis files made from scratch, for tracks rekordbox never analysed:
//! TuneOx's own beat grid and waveforms in the sections players read, laid
//! out as rekordbox lays them out (`research/usb-export.md`,
//! `research/waveforms.md`).
//!
//! | File | Sections |
//! | --- | --- |
//! | `.DAT` | `PPTH PVBR PQTZ PWAV PWV2 PCOB PCOB` |
//! | `.EXT` | `PPTH PWV3 PCOB PCOB PCO2 PCO2 PWV5 PWV4` |
//! | `.2EX` | `PPTH PWV7 PWV6 PWVC` |
//!
//! rekordbox's `PQT2`, `PSSI` (phrases) and `PVDI` (vocals) are left out:
//! TuneOx has no phrase or vocal analysis.

use tuneox_core::{BeatGrid, Waveform, WaveformResolution, WaveformStyle};

use super::{AnlzCue, AnlzFile, narrow, section_bytes};

/// What goes into a track's analysis files.
pub struct NewAnalysis<'a> {
    pub grid: Option<&'a BeatGrid>,
    /// Any of the six waveforms; previews missing here are made from the
    /// details.
    pub waveforms: &'a [Waveform],
    pub cues: &'a [AnlzCue],
    /// MP3s: the track's length in samples, which rekordbox stores at the
    /// end of `PVBR`. `None` for other formats (rekordbox stores 0).
    pub mp3_samples: Option<u32>,
}

/// The `.DAT`, `.EXT` and `.2EX` for the audio file at `path` (as stored on
/// the stick). A file whose waveforms are all missing is left out.
pub fn build(path: &str, a: &NewAnalysis) -> Vec<(&'static str, Vec<u8>)> {
    let get = |style, resolution| {
        a.waveforms.iter().find(|w| {
            w.style == style
                && (w.columns_per_second.is_some() == (resolution == WaveformResolution::Detail))
        })
    };
    use WaveformResolution::*;
    use WaveformStyle::*;
    let blue_detail = get(Blue, Detail).map(blue_bytes);
    let blue_preview = get(Blue, Preview)
        .map(blue_bytes)
        .or_else(|| blue_detail.as_deref().map(|d| blue_preview_from(d, 400)));
    let rgb_detail = get(Rgb, Detail).map(rgb_detail_bytes);
    let band_detail = get(ThreeBand, Detail).map(band_bytes);
    let rgb_preview = get(Rgb, Preview).map(|w| w.data.clone()).or_else(|| {
        Some(rgb_preview_from(
            rgb_detail.as_deref()?,
            band_detail.as_deref()?,
        ))
    });
    let band_preview = get(ThreeBand, Preview).map(band_bytes);
    let gains = get(ThreeBand, Detail).and_then(|w| w.band_gains);

    let ppth = {
        let body: Vec<u8> = path
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_be_bytes)
            .collect();
        section_bytes(b"PPTH", &(body.len() as u32).to_be_bytes(), &body)
    };
    let cob = |hot: u32| {
        section_bytes(
            b"PCOB",
            &[&hot.to_be_bytes()[..], &[0, 0, 0, 0], &[0xff; 4]].concat(),
            &[],
        )
    };
    let co2 = |hot: u32| section_bytes(b"PCO2", &[&hot.to_be_bytes()[..], &[0; 4]].concat(), &[]);
    let detail = |tag: &[u8; 4], size: u32, low: u16, entries: &[u8]| {
        let mut h = size.to_be_bytes().to_vec();
        h.extend((entries.len() as u32 / size).to_be_bytes());
        h.extend(150u16.to_be_bytes());
        h.extend(low.to_be_bytes());
        section_bytes(tag, &h, entries)
    };
    let preview = |tag: &[u8; 4], size: u32, entries: &[u8]| {
        let mut h = size.to_be_bytes().to_vec();
        h.extend((entries.len() as u32 / size).to_be_bytes());
        section_bytes(tag, &h, entries)
    };

    let mut dat = vec![ppth.clone(), pvbr(a.mp3_samples)];
    if let Some(grid) = a.grid.filter(|g| !g.beats.is_empty()) {
        dat.push(pqtz(grid));
    }
    if let Some(p) = &blue_preview {
        let mut h = (p.len() as u32).to_be_bytes().to_vec();
        h.extend(0x0001_0000u32.to_be_bytes());
        dat.push(section_bytes(b"PWAV", &h, p));
        let tiny: Vec<u8> = blue_preview_from(p, 100)
            .iter()
            .map(|b| (((b & 0x1f) as u32 * 15 + 12) / 25).min(15) as u8)
            .collect();
        let mut h = (tiny.len() as u32).to_be_bytes().to_vec();
        h.extend(0x0001_0000u32.to_be_bytes());
        dat.push(section_bytes(b"PWV2", &h, &tiny));
    }
    dat.extend([cob(1), cob(0)]);

    let mut ext = vec![ppth.clone()];
    if let Some(d) = &blue_detail {
        ext.push(detail(b"PWV3", 1, 0, d));
    }
    ext.extend([cob(1), cob(0), co2(1), co2(0)]);
    if let Some(d) = &rgb_detail {
        ext.push(detail(b"PWV5", 2, 0x0305, d));
    }
    if let Some(p) = &rgb_preview {
        let mut h = 6u32.to_be_bytes().to_vec();
        h.extend((p.len() as u32 / 6).to_be_bytes());
        h.extend([0; 4]);
        ext.push(section_bytes(b"PWV4", &h, p));
    }

    let mut ex2 = vec![ppth];
    if let Some(d) = &band_detail {
        ex2.push(detail(b"PWV7", 3, 0, d));
    }
    if let Some(p) = &band_preview {
        ex2.push(preview(b"PWV6", 3, p));
    }
    if band_detail.is_some() {
        let g = gains.map_or([100; 3], |g| {
            [g.low, g.mid, g.high].map(|v| (v * 100.0).round() as u16)
        });
        let body: Vec<u8> = g.iter().flat_map(|v| v.to_be_bytes()).collect();
        ex2.push(section_bytes(b"PWVC", &[0, 0], &body));
    }

    let mut out = Vec::new();
    for (ext_name, sections, waves) in [
        ("DAT", dat, blue_preview.is_some() || a.grid.is_some()),
        ("EXT", ext, blue_detail.is_some() || rgb_detail.is_some()),
        ("2EX", ex2, band_detail.is_some()),
    ] {
        if !waves {
            continue;
        }
        let body = sections.concat();
        let mut file = b"PMAI".to_vec();
        file.extend(28u32.to_be_bytes());
        file.extend((28 + body.len() as u32).to_be_bytes());
        file.extend([0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        file.extend(body);
        let file = AnlzFile::parse(file)
            .expect("built well-formed")
            .with_path_and_cues(path, a.cues);
        out.push((ext_name, file));
    }
    out
}

/// `PVBR`: rekordbox 6/7 leave the 400-entry seek index empty (only 4 of
/// 4,135 local files fill it) and store an MP3's length in samples after it.
fn pvbr(mp3_samples: Option<u32>) -> Vec<u8> {
    let mut body = vec![0; 400 * 4];
    body.extend(mp3_samples.unwrap_or(0).to_be_bytes());
    section_bytes(b"PVBR", &[0; 4], &body)
}

/// `PQTZ`: bar position, BPM × 100 and time in ms per beat.
pub(super) fn pqtz(grid: &BeatGrid) -> Vec<u8> {
    let mut h = vec![0; 4];
    h.extend(0x80000u32.to_be_bytes());
    h.extend((grid.beats.len() as u32).to_be_bytes());
    let body: Vec<u8> = grid
        .beats
        .iter()
        .flat_map(|b| {
            [
                &(b.bar_position as u16).to_be_bytes()[..],
                &b.bpm_centi.to_be_bytes(),
                &((b.time_us.max(0) / 1000) as u32).to_be_bytes(),
            ]
            .concat()
        })
        .collect();
    section_bytes(b"PQTZ", &h, &body)
}

/// Blue columns (height, whiteness, widened) back to `PWAV`/`PWV3` bytes.
fn blue_bytes(w: &Waveform) -> Vec<u8> {
    w.data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[h, wh]| narrow(*h, 31) | narrow(*wh, 7) << 5)
        .collect()
}

/// The RGB overview (`PWV4`) for TuneOx's own analysis, made from its RGB
/// and 3-band details as the export does: the window draws RGB and BLUE
/// overviews from it.
pub fn rgb_preview(rgb_detail: &Waveform, band_detail: &Waveform) -> Option<Waveform> {
    Waveform::new(
        WaveformStyle::Rgb,
        None,
        rgb_preview_from(&rgb_detail_bytes(rgb_detail), &band_bytes(band_detail)),
    )
}

/// rgb detail columns (r, g, b, height, widened) back to `PWV5` u16s.
fn rgb_detail_bytes(w: &Waveform) -> Vec<u8> {
    w.data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[r, g, b, h]| {
            let v = (narrow(*r, 7) as u16) << 13
                | (narrow(*g, 7) as u16) << 10
                | (narrow(*b, 7) as u16) << 7
                | (narrow(*h, 31) as u16) << 2;
            v.to_be_bytes()
        })
        .collect()
}

/// 3-band levels back to 0–127.
fn band_bytes(w: &Waveform) -> Vec<u8> {
    w.data.iter().map(|&v| narrow(v, 127)).collect()
}

/// `columns` blue preview bytes from blue bytes: each column takes the
/// loudest height in its span, scaled to rekordbox's preview range (it
/// tops out at 25), and the average whiteness.
fn blue_preview_from(detail: &[u8], columns: usize) -> Vec<u8> {
    spans(detail.len(), columns)
        .map(|(from, to)| {
            let s = &detail[from..to];
            let height = s.iter().map(|b| b & 0x1f).max().unwrap_or(0) as u32;
            let white = s.iter().map(|b| (b >> 5) as u32).sum::<u32>() / s.len().max(1) as u32;
            ((height * 25 + 15) / 31) as u8 | (white as u8) << 5
        })
        .collect()
}

/// `PWV4` columns from the rgb detail (`PWV5` bytes) and the 3-band detail
/// (0–127): per 1,200th of the track, the loudest height (0), its inverse
/// (1), the loudest low band (2, 3), mid (4) and high (5), as in the table
/// in `research/waveforms.md`.
// ponytail: bytes 0–2 are approximations; rekordbox's exact measures aren't
// known. Players colour the overview from bytes 3–5.
fn rgb_preview_from(rgb: &[u8], bands: &[u8]) -> Vec<u8> {
    let heights: Vec<u8> = rgb
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| ((u16::from_be_bytes(*p) >> 2) & 31) as u8)
        .collect();
    let n = heights.len().min(bands.len() / 3);
    let band = |i: usize, k: usize| bands[i * 3 + k];
    spans(n, 1200)
        .flat_map(|(from, to)| {
            let max = |k: usize, pad: usize| {
                (from.saturating_sub(pad)..(to + pad).min(n))
                    .map(|i| band(i, k))
                    .max()
                    .unwrap_or(0)
            };
            let height = heights[from..to].iter().copied().max().unwrap_or(0) as u32 * 127 / 31;
            [
                height as u8,
                255 - (height * 2).min(255) as u8,
                max(0, 0),
                max(0, 12),
                max(1, 1),
                max(2, 0),
            ]
        })
        .collect()
}

/// `columns` spans covering `len` items, each at least one item long
/// (empty when `len` is 0).
fn spans(len: usize, columns: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..if len == 0 { 0 } else { columns }).map(move |c| {
        let from = (c * len / columns).min(len - 1);
        (from, ((c + 1) * len / columns).max(from + 1).min(len))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every analysis set under `$TUNEOX_ANLZ_DIR` (a rekordbox `USBANLZ`
    /// folder): decode its grid, waveforms and cues, build new files from
    /// them, and compare section by section. Every section we write must
    /// match rekordbox's byte for byte, except `PWV2`, which we derive, and
    /// `PPTH`.
    #[test]
    fn built_sections_match_rekordbox() {
        let Some(dir) = std::env::var_os("TUNEOX_ANLZ_DIR") else {
            return;
        };
        let (mut sets, mut off) = (0, Vec::new());
        let mut stack = vec![std::path::PathBuf::from(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.file_name().is_none_or(|n| n != "ANLZ0000.DAT") {
                    continue;
                }
                let read =
                    |ext: &str| AnlzFile::parse(std::fs::read(p.with_extension(ext)).ok()?).ok();
                let (Some(dat), Some(ext), Some(ex2)) = (read("DAT"), read("EXT"), read("2EX"))
                else {
                    continue;
                };
                let mut waveforms = Vec::new();
                for (f, style, res) in [
                    (&dat, WaveformStyle::Blue, WaveformResolution::Preview),
                    (&ext, WaveformStyle::Blue, WaveformResolution::Detail),
                    (&ext, WaveformStyle::Rgb, WaveformResolution::Preview),
                    (&ext, WaveformStyle::Rgb, WaveformResolution::Detail),
                    (&ex2, WaveformStyle::ThreeBand, WaveformResolution::Preview),
                    (&ex2, WaveformStyle::ThreeBand, WaveformResolution::Detail),
                ] {
                    waveforms.extend(f.waveform(style, res).unwrap());
                }
                let grid = dat.beat_grid().unwrap();
                let cues = ext.cues().unwrap();
                let pvbr = dat.section(b"PVBR").unwrap().body;
                let samples = u32::from_be_bytes(pvbr[1600..1604].try_into().unwrap());
                let built = build(
                    &dat.path().unwrap(),
                    &NewAnalysis {
                        grid: grid.as_ref(),
                        waveforms: &waveforms,
                        cues: &cues,
                        mp3_samples: (samples > 0).then_some(samples),
                    },
                );
                for (name, bytes) in built {
                    let ours = AnlzFile::parse(bytes).unwrap();
                    let theirs = match name {
                        "DAT" => &dat,
                        "EXT" => &ext,
                        _ => &ex2,
                    };
                    let mut seen = std::collections::HashMap::new();
                    for s in ours.sections() {
                        let nth = seen.entry(s.fourcc).or_insert(0);
                        let t = theirs.sections().filter(|t| t.fourcc == s.fourcc).nth(*nth);
                        *nth += 1;
                        // PWV2 is derived; PPTH is set by export (13 rekordbox
                        // files keep a stale path in the .DAT).
                        if matches!(&s.fourcc, b"PWV2" | b"PPTH") {
                            continue;
                        }
                        let same = t.is_some_and(|t| t.header == s.header && t.body == s.body);
                        // A file with a filled PVBR index (VBR MP3) can't match.
                        if !same && !(&s.fourcc == b"PVBR" && pvbr[..1600].iter().any(|&b| b != 0))
                        {
                            off.push(format!(
                                "{} {}",
                                p.display(),
                                String::from_utf8_lossy(&s.fourcc)
                            ));
                        }
                    }
                }
                sets += 1;
            }
        }
        eprintln!("{sets} sets, {} sections differ", off.len());
        assert!(off.is_empty(), "{:?}", off);
    }
}
