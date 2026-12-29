//! rekordbox analysis files: `ANLZ0000.DAT`, `.EXT` and `.2EX`.
//!
//! Layout follows Deep Symmetry's DJ Link analysis documentation. A file is a
//! `PMAI` header followed by tagged sections. Every section starts with a
//! fourcc, its header length and its total length (big-endian u32s), so
//! sections we don't understand can be skipped and kept verbatim.
//!
//! Waveforms are decoded by [`AnlzFile::waveform`] (in the `waveform`
//! submodule); `research/waveforms.md` documents their layouts.

mod build;
mod waveform;

use tuneox_core::{Beat, BeatGrid};

pub use build::{NewAnalysis, build, rgb_preview};
pub use waveform::{
    DETAIL_COLUMNS_PER_SECOND, narrow, waveform_file_extension, waveform_tag, widen,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a rekordbox analysis file (missing PMAI header)")]
    NotAnlz,
    #[error("analysis file is truncated or corrupt at byte {0}")]
    Corrupt(usize),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct AnlzFile {
    data: Vec<u8>,
    /// (start, header length, total length) of each section.
    sections: Vec<(usize, usize, usize)>,
}

/// One tagged section of an analysis file.
pub struct Section<'a> {
    pub fourcc: [u8; 4],
    /// Where the section starts in the file.
    pub offset: usize,
    /// The section header, starting with the fourcc.
    pub header: &'a [u8],
    /// Everything after the header.
    pub body: &'a [u8],
}

impl AnlzFile {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        if data.get(..4) != Some(b"PMAI") {
            return Err(Error::NotAnlz);
        }
        let mut pos = be_u32(&data, 4).ok_or(Error::Corrupt(4))? as usize;
        let mut sections = Vec::new();
        while pos + 12 <= data.len() {
            let header_len = be_u32(&data, pos + 4).ok_or(Error::Corrupt(pos))? as usize;
            let total_len = be_u32(&data, pos + 8).ok_or(Error::Corrupt(pos))? as usize;
            if header_len < 12 || total_len < header_len || pos + total_len > data.len() {
                return Err(Error::Corrupt(pos));
            }
            sections.push((pos, header_len, total_len));
            pos += total_len;
        }
        Ok(Self { data, sections })
    }

    pub fn sections(&self) -> impl Iterator<Item = Section<'_>> {
        self.sections.iter().map(|&(start, header_len, total_len)| {
            let bytes = &self.data[start..start + total_len];
            Section {
                fourcc: bytes[..4].try_into().unwrap(),
                offset: start,
                header: &bytes[..header_len],
                body: &bytes[header_len..],
            }
        })
    }

    /// The file with its `PPTH` section (the audio file's path) set to
    /// `path`, as a copy for a USB stick needs: players match analysis to
    /// audio by this path. Other sections are kept byte for byte.
    pub fn with_path(&self, path: &str) -> Vec<u8> {
        self.rewrite(path, None, None)
    }

    /// Like [`with_path`](Self::with_path), with the cue lists replaced by
    /// `cues` too. Only the cue sections the file already has are filled,
    /// laid out as rekordbox does: a `.DAT` (no `PCO2`) gets hot cues A–C
    /// and every memory cue in `PCOB`; an `.EXT` gets the hot cues after C
    /// in `PCOB` and all of them in `PCO2`.
    pub fn with_path_and_cues(&self, path: &str, cues: &[AnlzCue]) -> Vec<u8> {
        self.rewrite(path, Some(cues), None)
    }

    /// Like [`with_path_and_cues`](Self::with_path_and_cues), with the beat
    /// grid replaced too: `PQTZ` in a `.DAT`, and in an `.EXT` the sections
    /// that describe the old grid go (`PQT2`, and `PSSI` unless `grid` has
    /// the beats its phrases count in).
    pub fn with_path_cues_and_grid(
        &self,
        path: &str,
        cues: &[AnlzCue],
        grid: &BeatGrid,
        same_beats: bool,
    ) -> Vec<u8> {
        self.rewrite(path, Some(cues), Some((grid, same_beats)))
    }

    fn rewrite(
        &self,
        path: &str,
        cues: Option<&[AnlzCue]>,
        grid: Option<(&BeatGrid, bool)>,
    ) -> Vec<u8> {
        // A `.DAT` without a grid gets one after its seek index, where
        // rekordbox puts it; an `.EXT` has no seek index.
        let no_grid = self.section(b"PQTZ").is_none();
        let header_len = be_u32(&self.data, 4).unwrap_or(0) as usize;
        let mut out = self.data[..header_len].to_vec();
        let ext = self.section(b"PCO2").is_some();
        for s in self.sections() {
            let hot = be_u32(s.header, 12) == Some(1);
            let pick = |legacy: bool| -> Vec<&AnlzCue> {
                let mut picked: Vec<_> = cues
                    .unwrap_or_default()
                    .iter()
                    .filter(|c| c.hot_cue <= 8 && (c.hot_cue > 0) == hot)
                    .filter(|c| !legacy || !hot || (c.hot_cue > 3) == ext)
                    .filter(|_| !legacy || hot || !ext)
                    .collect();
                picked.sort_by_key(|c| (c.hot_cue, c.time_ms));
                picked
            };
            match &s.fourcc {
                b"PPTH" => {
                    let body: Vec<u8> = path
                        .encode_utf16()
                        .chain([0])
                        .flat_map(u16::to_be_bytes)
                        .collect();
                    out.extend(b"PPTH");
                    out.extend(16u32.to_be_bytes());
                    out.extend((16 + body.len() as u32).to_be_bytes());
                    out.extend((body.len() as u32).to_be_bytes());
                    out.extend(body);
                }
                b"PCOB" if cues.is_some() => {
                    let list = pick(true);
                    let mut header = s.header[12..].to_vec();
                    header[6..8].copy_from_slice(&(list.len() as u16).to_be_bytes());
                    // Memory cues are a linked list and this is its first
                    // entry, ffffffff when there is none. Left at none over a
                    // filled list, rekordbox drops the track's whole analysis.
                    let linked = !hot && !list.is_empty();
                    header[8..12].copy_from_slice(&[if linked { 0 } else { 0xff }; 4]);
                    let last = list.len().saturating_sub(1);
                    let body: Vec<u8> = list
                        .into_iter()
                        .enumerate()
                        .flat_map(|(i, c)| {
                            let prev = (linked && i > 0).then(|| i as u16 - 1);
                            let next = (linked && i < last).then(|| i as u16 + 1);
                            pcpt(c, prev, next)
                        })
                        .collect();
                    out.extend(section_bytes(b"PCOB", &header, &body));
                }
                b"PCO2" if cues.is_some() => {
                    let list = pick(false);
                    let mut header = s.header[12..].to_vec();
                    header[4..6].copy_from_slice(&(list.len() as u16).to_be_bytes());
                    let body: Vec<u8> = list.into_iter().flat_map(pcp2).collect();
                    out.extend(section_bytes(b"PCO2", &header, &body));
                }
                b"PQTZ" if let Some((grid, _)) = grid => out.extend(build::pqtz(grid)),
                b"PQT2" if grid.is_some() => {}
                b"PSSI" if grid.is_some_and(|(_, same_beats)| !same_beats) => {}
                _ => {
                    out.extend(s.header);
                    out.extend(s.body);
                    if let Some((grid, _)) = grid.filter(|_| no_grid && &s.fourcc == b"PVBR") {
                        out.extend(build::pqtz(grid));
                    }
                }
            }
        }
        let total = out.len() as u32;
        out[8..12].copy_from_slice(&total.to_be_bytes());
        out
    }

    /// The audio path stored in the `PPTH` section.
    pub fn path(&self) -> Option<String> {
        let body = self.section(b"PPTH")?.body;
        let units: Vec<u16> = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    pub fn section(&self, fourcc: &[u8; 4]) -> Option<Section<'_>> {
        self.sections().find(|s| &s.fourcc == fourcc)
    }

    /// The beat grid from the `PQTZ` section (in `.DAT` files).
    pub fn beat_grid(&self) -> Result<Option<BeatGrid>> {
        let Some(section) = self.section(b"PQTZ") else {
            return Ok(None);
        };
        // Header: fourcc, lengths, two unknown u32s, beat count.
        let count = be_u32(section.header, 20).ok_or(Error::Corrupt(0))? as usize;
        let beats = section
            .body
            .as_chunks::<8>()
            .0
            .iter()
            .take(count)
            .map(|entry| Beat {
                bar_position: u16::from_be_bytes([entry[0], entry[1]]) as u8,
                bpm_centi: u16::from_be_bytes([entry[2], entry[3]]),
                time_us: u32::from_be_bytes([entry[4], entry[5], entry[6], entry[7]]) as i64 * 1000,
            })
            .collect::<Vec<_>>();
        if beats.len() != count {
            return Err(Error::Corrupt(0));
        }
        Ok(Some(BeatGrid { beats }))
    }

    /// rekordbox's phrase analysis from the `PSSI` section (`.EXT`), if
    /// the track has one. Exported sticks' copies are masked; both read.
    pub fn phrases(&self) -> Result<Option<Phrases>> {
        let Some(section) = self.section(b"PSSI") else {
            return Ok(None);
        };
        // Header: fourcc, lengths, entry size, entry count, then (masked on
        // sticks, as everything after the count) mood, end beat and bank.
        let mut bytes = [section.header, section.body].concat();
        let corrupt = Error::Corrupt(section.offset);
        let entry_len = be_u32(&bytes, 12).ok_or(Error::Corrupt(section.offset))? as usize;
        let count = u16::from_be_bytes(
            bytes
                .get(16..18)
                .ok_or(Error::Corrupt(section.offset))?
                .try_into()
                .unwrap(),
        );
        if entry_len < 24 || bytes.len() < 32 + entry_len * count as usize {
            return Err(corrupt);
        }
        if u16::from_be_bytes([bytes[18], bytes[19]]) > 20 {
            // The XOR mask from the published ANLZ format notes, offset by
            // the entry count.
            const MASK: [u8; 19] = [
                0xCB, 0xE1, 0xEE, 0xFA, 0xE5, 0xEE, 0xAD, 0xEE, 0xE9, 0xD2, 0xE9, 0xEB, 0xE1, 0xE9,
                0xF3, 0xE8, 0xE9, 0xF4, 0xE1,
            ];
            for (i, b) in bytes[18..].iter_mut().enumerate() {
                *b ^= MASK[i % MASK.len()].wrapping_add(count as u8);
            }
        }
        let mood = match u16::from_be_bytes([bytes[18], bytes[19]]) {
            1 => PhraseMood::High,
            2 => PhraseMood::Mid,
            3 => PhraseMood::Low,
            _ => return Err(corrupt),
        };
        let end_beat = u16::from_be_bytes([bytes[26], bytes[27]]);
        let phrases = (0..count as usize)
            .map(|i| {
                let e = &bytes[32 + i * entry_len..];
                let kind = u16::from_be_bytes([e[4], e[5]]);
                Phrase {
                    beat: u16::from_be_bytes([e[2], e[3]]),
                    kind,
                    label: phrase_label(mood, kind),
                    fill: e[21] != 0,
                }
            })
            .collect();
        Ok(Some(Phrases {
            mood,
            end_beat,
            phrases,
        }))
    }

    /// rekordbox's vocal detection from the `PVDI` section (`.2EX`), if
    /// the track has one. Layout: research/vocal-detection.md.
    pub fn vocal_detect(&self) -> Result<Option<VocalDetect>> {
        let Some(section) = self.section(b"PVDI") else {
            return Ok(None);
        };
        let corrupt = Error::Corrupt(section.offset);
        let h = section.header;
        let (Some(hop), Some(rate), Some(count)) = (be_u32(h, 12), be_u16(h, 16), be_u32(h, 20))
        else {
            return Err(corrupt);
        };
        let levels = section.body.get(..count as usize).ok_or(corrupt)?;
        if hop == 0 || rate == 0 {
            return Err(Error::Corrupt(section.offset));
        }
        Ok(Some(VocalDetect {
            hop,
            sample_rate: rate as u32,
            levels: levels.to_vec(),
        }))
    }

    /// Cues from the extended `PCO2` sections (`.EXT`), falling back to the
    /// legacy `PCOB` sections when there are none.
    pub fn cues(&self) -> Result<Vec<AnlzCue>> {
        let extended = self.cue_lists(b"PCO2", parse_pcp2)?;
        if !extended.is_empty() {
            return Ok(extended);
        }
        self.cue_lists(b"PCOB", parse_pcpt)
    }

    fn cue_lists(
        &self,
        fourcc: &[u8; 4],
        parse_entry: fn(&[u8]) -> Option<AnlzCue>,
    ) -> Result<Vec<AnlzCue>> {
        let mut cues = Vec::new();
        for section in self.sections().filter(|s| &s.fourcc == fourcc) {
            // Both list headers keep the cue count at byte 16 (PCO2) or 18 (PCOB).
            let count_at = if fourcc == b"PCO2" { 16 } else { 18 };
            let count = be_u16(section.header, count_at).ok_or(Error::Corrupt(0))? as usize;
            let mut pos = 0;
            for _ in 0..count {
                let entry_len = be_u32(section.body, pos + 8).ok_or(Error::Corrupt(pos))? as usize;
                let entry = section
                    .body
                    .get(pos..pos + entry_len)
                    .ok_or(Error::Corrupt(pos))?;
                cues.push(parse_entry(entry).ok_or(Error::Corrupt(pos))?);
                pos += entry_len;
            }
        }
        Ok(cues)
    }
}

/// rekordbox's vocal detection: a level per frame of `hop` samples at
/// `sample_rate` (1024 at 22 050 Hz, ~46 ms), 0 (no vocal) to 4.
#[derive(Debug, Clone, PartialEq)]
pub struct VocalDetect {
    pub hop: u32,
    pub sample_rate: u32,
    pub levels: Vec<u8>,
}

impl VocalDetect {
    /// Seconds per level.
    pub fn frame_secs(&self) -> f64 {
        self.hop as f64 / self.sample_rate as f64
    }
}

/// The track's phrase structure from rekordbox's analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct Phrases {
    pub mood: PhraseMood,
    /// The beat (from 1) where the last phrase ends.
    pub end_beat: u16,
    pub phrases: Vec<Phrase>,
}

/// rekordbox's track mood, which sets the phrase names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhraseMood {
    High,
    Mid,
    Low,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Phrase {
    /// First beat, counting from 1 on the beat grid.
    pub beat: u16,
    /// rekordbox's phrase kind for the mood.
    pub kind: u16,
    /// "Intro", "Up", "Chorus", "Verse 2" …
    pub label: &'static str,
    /// It ends with a fill-in.
    pub fill: bool,
}

/// rekordbox's name for a phrase kind in a mood.
pub fn phrase_label(mood: PhraseMood, kind: u16) -> &'static str {
    match (mood, kind) {
        (_, 1) => "Intro",
        (PhraseMood::High, 2) => "Up",
        (PhraseMood::High, 3) => "Down",
        (PhraseMood::High, 5) => "Chorus",
        (PhraseMood::High, 6) => "Outro",
        (PhraseMood::Mid, 2) => "Verse 1",
        (PhraseMood::Mid, 3) => "Verse 2",
        (PhraseMood::Mid, 4) => "Verse 3",
        (PhraseMood::Mid, 5) => "Verse 4",
        (PhraseMood::Mid, 6) => "Verse 5",
        (PhraseMood::Mid, 7) => "Verse 6",
        (PhraseMood::Low, 2..=4) => "Verse 1",
        (PhraseMood::Low, 5..=7) => "Verse 2",
        (PhraseMood::Mid | PhraseMood::Low, 8) => "Bridge",
        (PhraseMood::Mid | PhraseMood::Low, 9) => "Chorus",
        (PhraseMood::Mid | PhraseMood::Low, 10) => "Outro",
        _ => "Phrase",
    }
}

/// A cue as stored in an analysis file. Times are milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnlzCue {
    /// 0 for a memory cue, 1 = A … 8 = H.
    pub hot_cue: u32,
    pub time_ms: u32,
    /// `None` unless this cue is a loop.
    pub loop_end_ms: Option<u32>,
    pub comment: Option<String>,
    /// Index into rekordbox's hot cue palette (1–62; `None`: the default).
    /// Only `PCP2` entries carry it.
    pub color: Option<u8>,
}

/// Legacy `PCPT` entry.
fn parse_pcpt(entry: &[u8]) -> Option<AnlzCue> {
    if entry.get(..4)? != b"PCPT" {
        return None;
    }
    let is_loop = *entry.get(28)? == 2;
    Some(AnlzCue {
        hot_cue: be_u32(entry, 12)?,
        time_ms: be_u32(entry, 32)?,
        loop_end_ms: is_loop.then(|| be_u32(entry, 36)).flatten(),
        comment: None,
        color: None,
    })
}

/// Extended `PCP2` entry, which adds colors and a UTF-16 comment.
fn parse_pcp2(entry: &[u8]) -> Option<AnlzCue> {
    if entry.get(..4)? != b"PCP2" {
        return None;
    }
    let is_loop = *entry.get(16)? == 2;
    let comment_len = be_u32(entry, 40).unwrap_or(0) as usize;
    let hot = be_u32(entry, 12)? > 0;
    // Hot cues keep their colour after the comment; memory cues at byte 28.
    let color = if hot {
        entry.get(44 + comment_len)
    } else {
        entry.get(28)
    }
    .copied()
    .filter(|&c| c > 0);
    let comment = entry
        .get(44..44 + comment_len)
        .map(|bytes| {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c))
                .take_while(|&u| u != 0)
                .collect();
            String::from_utf16_lossy(&units)
        })
        .filter(|c| !c.is_empty());
    Some(AnlzCue {
        hot_cue: be_u32(entry, 12)?,
        time_ms: be_u32(entry, 20)?,
        loop_end_ms: is_loop.then(|| be_u32(entry, 24)).flatten(),
        comment,
        color,
    })
}

/// A section's bytes: fourcc, header length, total length, the rest of the
/// header, the body.
fn section_bytes(fourcc: &[u8; 4], header_fields: &[u8], body: &[u8]) -> Vec<u8> {
    let header_len = 12 + header_fields.len() as u32;
    let mut out = fourcc.to_vec();
    out.extend(header_len.to_be_bytes());
    out.extend((header_len + body.len() as u32).to_be_bytes());
    out.extend(header_fields);
    out.extend(body);
    out
}

/// A legacy `PCPT` entry, as rekordbox 6/7 writes it. `prev` and `next` are
/// the neighbouring memory cues' places in the list.
fn pcpt(c: &AnlzCue, prev: Option<u16>, next: Option<u16>) -> Vec<u8> {
    let mut e = b"PCPT".to_vec();
    e.extend(28u32.to_be_bytes());
    e.extend(56u32.to_be_bytes());
    e.extend(c.hot_cue.to_be_bytes());
    e.extend(0u32.to_be_bytes()); // status
    e.extend(0x10000u32.to_be_bytes());
    e.extend(prev.unwrap_or(u16::MAX).to_be_bytes());
    e.extend(next.unwrap_or(u16::MAX).to_be_bytes());
    e.extend([if c.loop_end_ms.is_some() { 2 } else { 1 }, 0]);
    e.extend(1000u16.to_be_bytes());
    e.extend(c.time_ms.to_be_bytes());
    e.extend(c.loop_end_ms.unwrap_or(u32::MAX).to_be_bytes());
    e.extend([0; 16]);
    e
}

/// An extended `PCP2` entry, as rekordbox 6/7 writes it: a hot cue gets its
/// palette index and the RGB players light its pad with; a memory cue ends
/// at its comment.
fn pcp2(c: &AnlzCue) -> Vec<u8> {
    let comment: Vec<u8> = match &c.comment {
        Some(t) if !t.is_empty() => t
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_be_bytes)
            .collect(),
        _ => Vec::new(),
    };
    let hot = c.hot_cue > 0;
    let mut e = b"PCP2".to_vec();
    e.extend(16u32.to_be_bytes());
    e.extend(0u32.to_be_bytes()); // length, set below
    e.extend(c.hot_cue.to_be_bytes());
    e.extend([if c.loop_end_ms.is_some() { 2 } else { 1 }, 0]);
    e.extend(1000u16.to_be_bytes());
    e.extend(c.time_ms.to_be_bytes());
    e.extend(c.loop_end_ms.unwrap_or(u32::MAX).to_be_bytes());
    e.extend([
        if hot { 0 } else { c.color.unwrap_or(0) },
        1,
        0,
        0,
        0,
        0,
        0,
        0,
    ]);
    e.extend([0; 4]); // loop length as a beat fraction: unset
    e.extend((comment.len() as u32).to_be_bytes());
    e.extend(comment);
    if hot {
        let index = c.color.unwrap_or(if c.loop_end_ms.is_some() {
            HOT_LOOP_COLOR
        } else {
            SLOT_COLORS[(c.hot_cue as usize - 1) % 8]
        });
        e.push(index);
        e.extend(pad_rgb(index));
    }
    let len = e.len() as u32;
    e[8..12].copy_from_slice(&len.to_be_bytes());
    e
}

/// rekordbox's default (COLORFUL) palette index per hot cue slot A–H, and
/// for hot loops.
const SLOT_COLORS: [u8; 8] = [43, 8, 23, 60, 19, 38, 1, 32];
const HOT_LOOP_COLOR: u8 = 36;

/// The pad colour rekordbox stores beside a palette index. These pairs are
/// the ones seen in rekordbox-written files; other indexes fall back to the
/// palette's screen colour.
// ponytail: partial table; fill in from more rekordbox files if a player
// shows a colour off.
fn pad_rgb(index: u8) -> [u8; 3] {
    match index {
        1 => [0x00, 0x00, 0xff],
        8 => [0x00, 0xc4, 0xff],
        19 => [0x00, 0xff, 0x30],
        23 => [0x33, 0xff, 0x00],
        32 => [0xff, 0xe8, 0x00],
        38 => [0xff, 0x5e, 0x00],
        43 => [0xff, 0x00, 0x17],
        60 => [0x4d, 0x00, 0xff],
        _ => {
            let hex = PALETTE.get(index as usize).copied().unwrap_or(0);
            [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
        }
    }
}

/// rekordbox's hot cue palette as shown on screen, indexed 1–64 (0 unused).
const PALETTE: [u32; 65] = [
    0, 0x305AFF, 0x5073FF, 0x508CFF, 0x50A0FF, 0x50B4FF, 0x50B0F2, 0x50AEE8, 0x45ACDB, 0x00E0FF,
    0x19DAF0, 0x32D2E6, 0x21B4B9, 0x20AAA0, 0x1FA392, 0x19A08C, 0x14A584, 0x14AA7D, 0x10B176,
    0x30D26E, 0x37DE5A, 0x3CEB50, 0x28E214, 0x7DC13D, 0x8CC832, 0x9BD723, 0xA5E116, 0xA5DC0A,
    0xAAD208, 0xB4C805, 0xB4BE04, 0xBAB404, 0xC3AF04, 0xE1AA00, 0xFFA000, 0xFF9600, 0xFF8C00,
    0xFF7500, 0xE0641B, 0xE0461E, 0xE0301E, 0xE02823, 0xE62828, 0xFF376F, 0xFF2D6F, 0xFF127B,
    0xF51E8C, 0xEB2DA0, 0xE637B4, 0xDE44CF, 0xDE448D, 0xE630B4, 0xE619DC, 0xE600FF, 0xDC00FF,
    0xCC00FF, 0xB432FF, 0xB93CFF, 0xC542FF, 0xAA5AFF, 0xAA72FF, 0x8272FF, 0x6473FF, 0x000000,
    0xFFFFFF,
];

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be_u16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A section: fourcc, header length and total length, then the rest of
    /// the header and the body.
    pub(super) fn section(fourcc: &[u8; 4], header_fields: &[u8], body: &[u8]) -> Vec<u8> {
        let header_len = 12 + header_fields.len();
        let mut out = fourcc.to_vec();
        out.extend((header_len as u32).to_be_bytes());
        out.extend(((header_len + body.len()) as u32).to_be_bytes());
        out.extend(header_fields);
        out.extend(body);
        out
    }

    /// A whole analysis file: the `PMAI` header, then the sections.
    pub(super) fn file(sections: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = sections.concat();
        let mut out = b"PMAI".to_vec();
        out.extend(28u32.to_be_bytes());
        out.extend((28 + body.len() as u32).to_be_bytes());
        out.extend([0; 16]);
        out.extend(body);
        out
    }

    /// A `PSSI` section: mood, end beat, entries of (beat, kind, fill),
    /// masked as on a stick if asked.
    fn pssi(mood: u16, end: u16, entries: &[(u16, u16, bool)], masked: bool) -> Vec<u8> {
        let n = entries.len() as u16;
        let mut tail = mood.to_be_bytes().to_vec();
        tail.extend([0; 6]);
        tail.extend(end.to_be_bytes());
        tail.extend([0; 4]);
        for (i, &(beat, kind, fill)) in entries.iter().enumerate() {
            let mut e = [0u8; 24];
            e[..2].copy_from_slice(&(i as u16 + 1).to_be_bytes());
            e[2..4].copy_from_slice(&beat.to_be_bytes());
            e[4..6].copy_from_slice(&kind.to_be_bytes());
            e[21] = fill as u8;
            tail.extend(e);
        }
        if masked {
            let mask = [
                0xCBu8, 0xE1, 0xEE, 0xFA, 0xE5, 0xEE, 0xAD, 0xEE, 0xE9, 0xD2, 0xE9, 0xEB, 0xE1,
                0xE9, 0xF3, 0xE8, 0xE9, 0xF4, 0xE1,
            ];
            for (i, b) in tail.iter_mut().enumerate() {
                *b ^= mask[i % 19].wrapping_add(n as u8);
            }
        }
        let mut header = 24u32.to_be_bytes().to_vec();
        header.extend(n.to_be_bytes());
        header.extend(&tail[..14]);
        section(b"PSSI", &header, &tail[14..])
    }

    #[test]
    fn phrases_read_plain_and_masked() {
        let entries = [
            (1, 1, false),
            (33, 2, true),
            (65, 5, false),
            (129, 6, false),
        ];
        for masked in [false, true] {
            let anlz = AnlzFile::parse(file(&[pssi(1, 161, &entries, masked)])).unwrap();
            let p = anlz.phrases().unwrap().unwrap();
            assert_eq!(p.mood, PhraseMood::High);
            assert_eq!(p.end_beat, 161);
            let got: Vec<_> = p
                .phrases
                .iter()
                .map(|p| (p.beat, p.label, p.fill))
                .collect();
            assert_eq!(
                got,
                [
                    (1, "Intro", false),
                    (33, "Up", true),
                    (65, "Chorus", false),
                    (129, "Outro", false)
                ],
                "masked: {masked}"
            );
        }
        let mid = AnlzFile::parse(file(&[pssi(
            3,
            100,
            &[(1, 6, false), (17, 9, false)],
            false,
        )]))
        .unwrap();
        let labels: Vec<_> = mid
            .phrases()
            .unwrap()
            .unwrap()
            .phrases
            .iter()
            .map(|p| p.label)
            .collect();
        assert_eq!(labels, ["Verse 2", "Chorus"]);
        assert!(
            AnlzFile::parse(file(&[]))
                .unwrap()
                .phrases()
                .unwrap()
                .is_none()
        );
    }

    fn pqtz(beats: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut header = vec![0; 4];
        header.extend(0x80000u32.to_be_bytes());
        header.extend((beats.len() as u32).to_be_bytes());
        let body: Vec<u8> = beats
            .iter()
            .flat_map(|&(bar, bpm, ms)| {
                [bar.to_be_bytes(), bpm.to_be_bytes()]
                    .concat()
                    .into_iter()
                    .chain(ms.to_be_bytes())
            })
            .collect();
        section(b"PQTZ", &header, &body)
    }

    fn pcp2(hot_cue: u32, time_ms: u32, loop_end_ms: Option<u32>, comment: &str) -> Vec<u8> {
        let comment: Vec<u8> = comment
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_be_bytes)
            .collect();
        let mut entry = b"PCP2".to_vec();
        entry.extend(16u32.to_be_bytes());
        entry.extend(0u32.to_be_bytes()); // total length, patched below
        entry.extend(hot_cue.to_be_bytes());
        entry.push(if loop_end_ms.is_some() { 2 } else { 1 });
        entry.extend([0; 3]);
        entry.extend(time_ms.to_be_bytes());
        entry.extend(loop_end_ms.unwrap_or(u32::MAX).to_be_bytes());
        entry.extend([0; 12]);
        entry.extend((comment.len() as u32).to_be_bytes());
        entry.extend(&comment);
        entry.extend([0; 4]);
        let len = entry.len() as u32;
        entry[8..12].copy_from_slice(&len.to_be_bytes());
        entry
    }

    fn pco2(hot: bool, entries: &[Vec<u8>]) -> Vec<u8> {
        let mut header = (hot as u32).to_be_bytes().to_vec();
        header.extend((entries.len() as u16).to_be_bytes());
        header.extend([0; 2]);
        section(b"PCO2", &header, &entries.concat())
    }

    /// Every analysis file under `$TUNEOX_ANLZ_DIR` (a rekordbox or stick
    /// `USBANLZ` folder) comes out byte for byte the same when its own cues
    /// are written back: the writer lays cues out as rekordbox does.
    #[test]
    fn cues_written_back_match_rekordbox_byte_for_byte() {
        let Some(dir) = std::env::var_os("TUNEOX_ANLZ_DIR") else {
            return;
        };
        let mut checked = 0;
        let mut stack = vec![std::path::PathBuf::from(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if !matches!(p.extension().and_then(|e| e.to_str()), Some("DAT" | "EXT")) {
                    continue;
                }
                let bytes = std::fs::read(&p).unwrap();
                let Ok(f) = AnlzFile::parse(bytes.clone()) else {
                    continue;
                };
                // Take every cue from the .EXT when there is one (PCO2 has them all).
                let ext = p.with_extension("EXT");
                let cues = AnlzFile::parse(std::fs::read(&ext).unwrap_or_default())
                    .ok()
                    .and_then(|x| x.cues().ok())
                    .unwrap_or_else(|| f.cues().unwrap());
                let out = f.with_path_and_cues(&f.path().unwrap_or_default(), &cues);
                assert!(out == bytes, "{} differs", p.display());
                checked += 1;
            }
        }
        eprintln!("{checked} files match");
    }

    #[test]
    fn memory_cues_are_linked_as_rekordbox_links_them() {
        let list = |hot: u32| {
            let h = [&hot.to_be_bytes()[..], &[0; 4], &[0xff; 4]].concat();
            section(b"PCOB", &h, &[])
        };
        let cue = |hot_cue, time_ms| AnlzCue {
            hot_cue,
            time_ms,
            loop_end_ms: None,
            comment: None,
            color: None,
        };
        // (first entry, [(previous, next)]) of each list in a .DAT.
        let links = |f: &AnlzFile| -> Vec<(u32, Vec<(u16, u16)>)> {
            f.sections()
                .map(|s| {
                    let entries = s.body.chunks(56);
                    (
                        be_u32(s.header, 20).unwrap(),
                        entries
                            .map(|e| (be_u16(e, 24).unwrap(), be_u16(e, 26).unwrap()))
                            .collect(),
                    )
                })
                .collect()
        };
        const NO: u16 = u16::MAX;
        let empty = AnlzFile::parse(file(&[list(1), list(0)])).unwrap();
        let cues = [cue(1, 5), cue(2, 9), cue(0, 30), cue(0, 10), cue(0, 20)];
        let full = AnlzFile::parse(empty.with_path_and_cues("", &cues)).unwrap();
        assert_eq!(
            links(&full),
            [
                (u32::MAX, vec![(NO, NO); 2]),
                (0, vec![(NO, 1), (0, 2), (1, NO)])
            ]
        );
        // Deleting the last memory cue empties the list again.
        let hot = AnlzFile::parse(full.with_path_and_cues("", &cues[..2])).unwrap();
        assert_eq!(links(&hot)[1], (u32::MAX, vec![]));
        // A memory cue's extended entry has no hot cue colour after it.
        assert_eq!(super::pcp2(&cue(0, 145)).len(), 44);
    }

    #[test]
    fn rewrites_the_audio_path() {
        let ppth = |p: &str| {
            let body: Vec<u8> = p
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_be_bytes)
                .collect();
            section(b"PPTH", &(body.len() as u32).to_be_bytes(), &body)
        };
        let grid = pqtz(&[(1, 12500, 16)]);
        let old = AnlzFile::parse(file(&[ppth("/Contents/a.mp3"), grid.clone()])).unwrap();
        let new = old.with_path("/Contents/Ärtist/b — long name.mp3");
        let parsed = AnlzFile::parse(new.clone()).unwrap();
        assert_eq!(
            parsed.path().as_deref(),
            Some("/Contents/Ärtist/b — long name.mp3")
        );
        assert_eq!(
            be_u32(&new, 8),
            Some(new.len() as u32),
            "PMAI length updated"
        );
        assert_eq!(parsed.beat_grid().unwrap(), old.beat_grid().unwrap());
    }

    #[test]
    fn reads_beat_grid() {
        let anlz = AnlzFile::parse(file(&[
            section(b"PPTH", &[0; 4], &[]),
            pqtz(&[(1, 12500, 16), (2, 12500, 496)]),
        ]))
        .unwrap();
        let grid = anlz.beat_grid().unwrap().unwrap();
        assert_eq!(grid.beats.len(), 2);
        assert_eq!(grid.beats[1].time_us, 496_000);
        assert_eq!(grid.beats[1].bar_position, 2);
        assert_eq!(grid.constant_bpm(), Some(125.0));
    }

    #[test]
    fn reads_extended_cues() {
        let anlz = AnlzFile::parse(file(&[
            pco2(
                true,
                &[pcp2(1, 24, None, "Drop"), pcp2(2, 15_263, Some(17_000), "")],
            ),
            pco2(false, &[pcp2(0, 4, None, "")]),
        ]))
        .unwrap();
        let cues = anlz.cues().unwrap();
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].comment.as_deref(), Some("Drop"));
        assert_eq!(cues[1].loop_end_ms, Some(17_000));
        assert_eq!((cues[2].hot_cue, cues[2].time_ms), (0, 4));
    }

    #[test]
    fn reads_vocal_detection() {
        // Header fields after the lengths: hop, sample rate, 1, level count.
        let fields = [
            &1024u32.to_be_bytes()[..],
            &22050u16.to_be_bytes(),
            &[0, 1],
            &3u32.to_be_bytes(),
        ]
        .concat();
        let anlz = AnlzFile::parse(file(&[section(b"PVDI", &fields, &[0, 4, 2])])).unwrap();
        let vocal = anlz.vocal_detect().unwrap().unwrap();
        assert_eq!((vocal.hop, vocal.sample_rate), (1024, 22050));
        assert_eq!(vocal.levels, [0, 4, 2]);
        assert!((vocal.frame_secs() - 0.04644).abs() < 1e-4);
        let short = AnlzFile::parse(file(&[section(b"PVDI", &fields, &[0])])).unwrap();
        assert!(short.vocal_detect().is_err());
    }

    #[test]
    fn keeps_unknown_sections_and_rejects_garbage() {
        let anlz = AnlzFile::parse(file(&[section(b"PXYZ", &[1, 2], &[3, 4, 5])])).unwrap();
        let unknown = anlz.section(b"PXYZ").unwrap();
        assert_eq!(unknown.body, &[3, 4, 5]);
        assert!(anlz.beat_grid().unwrap().is_none());
        assert!(matches!(
            AnlzFile::parse(b"nope".to_vec()),
            Err(Error::NotAnlz)
        ));
        let mut truncated = file(&[pqtz(&[(1, 12500, 16)])]);
        truncated.truncate(truncated.len() - 3);
        assert!(matches!(AnlzFile::parse(truncated), Err(Error::Corrupt(_))));
    }
}
