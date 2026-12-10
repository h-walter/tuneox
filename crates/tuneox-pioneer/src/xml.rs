//! rekordbox's XML collection (File > Export Collection in xml format, also
//! written by tools that convert from Traktor or Serato): tracks with their
//! cues and tempo markers, and the playlist tree.
//!
//! Read into the same shape as `master.db`, so one import handles both.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use tuneox_core::{Beat, BeatGrid, Cue, FileType, MusicalKey, PlaylistKind, TrackColor, TrackInfo};

use crate::masterdb::{RbCue, RbPlaylist, RbTrack, RekordboxLibrary};

/// What the XML holds: the library, and beat grids built from each track's
/// tempo markers (by track ID).
pub struct XmlLibrary {
    pub library: RekordboxLibrary,
    pub grids: HashMap<String, BeatGrid>,
}

fn attrs(e: &BytesStart) -> HashMap<String, String> {
    e.attributes()
        .flatten()
        .filter_map(|a| {
            let key = a.key.0.to_string();
            Some((
                key,
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()?
                    .into_owned(),
            ))
        })
        .collect()
}

/// `file://localhost/Users/me/a%20b.mp3` → `/Users/me/a b.mp3`; on Windows
/// `file://localhost/C:/Music/x.mp3` → `C:/Music/x.mp3`.
pub fn path_from_location(location: &str) -> String {
    let rest = location
        .strip_prefix("file://localhost")
        .or_else(|| location.strip_prefix("file://"))
        .unwrap_or(location);
    let path = percent_encoding::percent_decode_str(rest)
        .decode_utf8_lossy()
        .into_owned();
    let b = path.as_bytes();
    if b.len() > 2 && b[0] == b'/' && b[2] == b':' {
        path[1..].to_string()
    } else {
        path
    }
}

/// rekordbox's eight track colours as the XML writes them.
pub const COLOURS: [(TrackColor, &str); 8] = [
    (TrackColor::Pink, "0xFF007F"),
    (TrackColor::Red, "0xFF0000"),
    (TrackColor::Orange, "0xFFA500"),
    (TrackColor::Yellow, "0xFFFF00"),
    (TrackColor::Green, "0x00FF00"),
    (TrackColor::Aqua, "0x25FDE9"),
    (TrackColor::Blue, "0x0000FF"),
    (TrackColor::Purple, "0x660099"),
];

fn track(a: &HashMap<String, String>) -> Option<RbTrack> {
    let get = |k: &str| a.get(k).map(|s| s.trim()).filter(|s| !s.is_empty());
    let num = |k: &str| get(k).and_then(|s| s.parse::<f64>().ok());
    let path = path_from_location(get("Location")?);
    let info = TrackInfo {
        title: get("Name").unwrap_or_default().to_string(),
        artist: get("Artist").map(Into::into),
        album: get("Album").map(Into::into),
        genre: get("Genre").map(Into::into),
        label: get("Label").map(Into::into),
        remixer: get("Remixer").map(Into::into),
        comment: get("Comments").map(Into::into),
        key: get("Tonality").and_then(MusicalKey::parse),
        bpm: num("AverageBpm").filter(|&b| b > 0.0),
        duration_secs: num("TotalTime").filter(|&t| t > 0.0),
        // 0, 51, 102, 153, 204, 255 for 0–5 stars.
        rating: num("Rating").map_or(0, |r| (r / 51.0).round().clamp(0.0, 5.0) as u8),
        color: get("Colour").and_then(|c| {
            COLOURS
                .iter()
                .find(|(_, hex)| hex.eq_ignore_ascii_case(c))
                .map(|(c, _)| *c)
        }),
        file_type: FileType::from_extension(&path),
        sample_rate: num("SampleRate").map(|n| n as u32),
        bitrate: num("BitRate").map(|n| n as u32),
        file_size: num("Size").map(|n| n as u64),
        play_count: num("PlayCount").map_or(0, |n| n as u32),
        year: num("Year").map(|n| n as u16).filter(|&y| y > 0),
        track_number: num("TrackNumber").map(|n| n as u32).filter(|&n| n > 0),
        date_added: get("DateAdded").map(Into::into),
        path,
        ..Default::default()
    };
    Some(RbTrack {
        id: get("TrackID")?.to_string(),
        info,
        analysis_path: None,
    })
}

/// rekordbox's hot cue palette as RGB, index 1–64 (`djmdCue.ColorTableIndex`);
/// the same table as the app's `HOT_CUE_PALETTE`.
const CUE_PALETTE: [u32; 64] = [
    0x305AFF, 0x5073FF, 0x508CFF, 0x50A0FF, 0x50B4FF, 0x50B0F2, 0x50AEE8, 0x45ACDB, 0x00E0FF,
    0x19DAF0, 0x32D2E6, 0x21B4B9, 0x20AAA0, 0x1FA392, 0x19A08C, 0x14A584, 0x14AA7D, 0x10B176,
    0x30D26E, 0x37DE5A, 0x3CEB50, 0x28E214, 0x7DC13D, 0x8CC832, 0x9BD723, 0xA5E116, 0xA5DC0A,
    0xAAD208, 0xB4C805, 0xB4BE04, 0xBAB404, 0xC3AF04, 0xE1AA00, 0xFFA000, 0xFF9600, 0xFF8C00,
    0xFF7500, 0xE0641B, 0xE0461E, 0xE0301E, 0xE02823, 0xE62828, 0xFF376F, 0xFF2D6F, 0xFF127B,
    0xF51E8C, 0xEB2DA0, 0xE637B4, 0xDE44CF, 0xDE448D, 0xE630B4, 0xE619DC, 0xE600FF, 0xDC00FF,
    0xCC00FF, 0xB432FF, 0xB93CFF, 0xC542FF, 0xAA5AFF, 0xAA72FF, 0x8272FF, 0x6473FF, 0x000000,
    0xFFFFFF,
];

/// The palette index nearest a cue's `Red`/`Green`/`Blue`.
fn cue_colour(a: &HashMap<String, String>) -> Option<u8> {
    let c = |k: &str| a.get(k)?.parse::<i32>().ok();
    let (r, g, b) = (c("Red")?, c("Green")?, c("Blue")?);
    let dist = |rgb: u32| {
        let d = |shift: u32, v: i32| ((rgb >> shift) as i32 & 0xff) - v;
        d(16, r).pow(2) + d(8, g).pow(2) + d(0, b).pow(2)
    };
    (0..64)
        .min_by_key(|&i| dist(CUE_PALETTE[i]))
        .map(|i| i as u8 + 1)
}

/// A `POSITION_MARK`: `Num` -1 is a memory cue, 0–7 hot cue A–H; `Type` 4 a
/// loop. Returns it with the `djmdCue.Kind` that slot has in `master.db`.
fn cue(a: &HashMap<String, String>) -> Option<(Cue, i64)> {
    let secs = |k: &str| a.get(k)?.parse::<f64>().ok();
    let start = secs("Start")?;
    let slot = a
        .get("Num")
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|&n| (0..16).contains(&n));
    let end = (a.get("Type").map(String::as_str) == Some("4"))
        .then(|| secs("End"))
        .flatten();
    let kind = match slot {
        None => 0,
        Some(s @ 0..=2) => s + 1,
        Some(s) => s + 2,
    };
    let cue = Cue {
        hot_cue: slot.map(|s| s as u8),
        start_us: (start * 1e6).round() as i64,
        end_us: end.filter(|&e| e > start).map(|e| (e * 1e6).round() as i64),
        color: cue_colour(a),
        comment: a.get("Name").filter(|n| !n.is_empty()).cloned(),
        active_loop: false,
    };
    Some((cue, kind))
}

/// A `TEMPO` marker: start in seconds, BPM, beat in the bar (1–4).
type Tempo = (f64, f64, u8);

/// Beats from `TEMPO` markers (start in seconds, BPM, beat in bar), each
/// running until the next one or the end of the track.
fn grid(tempos: &[Tempo], length_secs: Option<f64>) -> Option<BeatGrid> {
    let end = length_secs.unwrap_or_else(|| tempos.last().map_or(0.0, |t| t.0) + 1.0);
    let mut beats = Vec::new();
    for (i, &(start, bpm, beat)) in tempos.iter().enumerate() {
        if bpm <= 0.0 {
            continue;
        }
        let until = tempos.get(i + 1).map_or(end, |next| next.0);
        let step = 60.0 / bpm;
        let mut n = 0;
        loop {
            let at = start + n as f64 * step;
            if at >= until - 1e-6 || beats.len() > 200_000 {
                break;
            }
            beats.push(Beat {
                time_us: (at * 1e6).round() as i64,
                bar_position: ((beat.clamp(1, 4) as usize - 1 + n) % 4) as u8 + 1,
                bpm_centi: (bpm * 100.0).round() as u16,
            });
            n += 1;
        }
    }
    (!beats.is_empty()).then_some(BeatGrid { beats })
}

pub fn read(text: &str) -> Result<XmlLibrary, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut library = RekordboxLibrary {
        library_id: "xml".into(),
        ..Default::default()
    };
    let mut grids = HashMap::new();
    let mut seen_root = false;
    // Inside COLLECTION: the open TRACK and its tempo markers.
    let mut current: Option<(RbTrack, Vec<Tempo>)> = None;
    let mut in_collection = false;
    // Inside PLAYLISTS: the open NODEs, as (id, name path).
    let mut nodes: Vec<String> = Vec::new();
    let mut siblings: HashMap<Option<String>, i64> = HashMap::new();
    let mut finish = |current: &mut Option<(RbTrack, Vec<Tempo>)>,
                      library: &mut RekordboxLibrary| {
        if let Some((t, tempos)) = current.take() {
            if let Some(g) = grid(&tempos, t.info.duration_secs) {
                grids.insert(t.id.clone(), g);
            }
            library.tracks.push(t);
        }
    };
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("not readable XML at byte {}: {e}", reader.buffer_position()))?;
        let (e, empty) = match &event {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) => {
                match e.name().0 {
                    "TRACK" if in_collection => finish(&mut current, &mut library),
                    "COLLECTION" => in_collection = false,
                    "NODE" => {
                        nodes.pop();
                    }
                    _ => {}
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        match e.name().0 {
            "DJ_PLAYLISTS" => seen_root = true,
            "COLLECTION" => in_collection = !empty,
            "TRACK" if in_collection => {
                if let Some(t) = track(&attrs(e)) {
                    current = Some((t, Vec::new()));
                    if empty {
                        finish(&mut current, &mut library);
                    }
                }
            }
            "TEMPO" => {
                let a = attrs(e);
                let f = |k: &str| a.get(k).and_then(|v| v.parse::<f64>().ok());
                if let (Some((_, tempos)), Some(start), Some(bpm)) =
                    (&mut current, f("Inizio"), f("Bpm"))
                {
                    tempos.push((start, bpm, f("Battito").unwrap_or(1.0) as u8));
                }
            }
            "POSITION_MARK" => {
                if let (Some((t, _)), Some((cue, kind))) = (&current, cue(&attrs(e))) {
                    library.cues.push(RbCue {
                        track_id: t.id.clone(),
                        cue,
                        kind,
                    });
                }
            }
            "NODE" => {
                let a = attrs(e);
                let name = a.get("Name").cloned().unwrap_or_default();
                let parent = nodes.last().cloned();
                // The tree's root node isn't a playlist of its own.
                let is_root = parent.is_none() && name == "ROOT";
                let id = match &parent {
                    Some(p) if !p.is_empty() => format!("{p}/{name}"),
                    _ if is_root => String::new(),
                    _ => name.clone(),
                };
                if !is_root {
                    let parent_id = parent.filter(|p| !p.is_empty());
                    let seq = siblings.entry(parent_id.clone()).or_default();
                    *seq += 1;
                    let kind = if a.get("Type").map(String::as_str) == Some("0") {
                        PlaylistKind::Folder
                    } else {
                        PlaylistKind::Playlist
                    };
                    library.playlists.push(RbPlaylist {
                        id: id.clone(),
                        parent_id,
                        name,
                        kind,
                        attribute: 0,
                        seq: *seq,
                        smart_rules: None,
                        track_ids: Vec::new(),
                    });
                }
                if !empty {
                    nodes.push(id);
                }
            }
            // A playlist entry: by track ID (KeyType 0) or by location (1).
            "TRACK" => {
                let a = attrs(e);
                if let (Some(p), Some(key)) = (library.playlists.last_mut(), a.get("Key"))
                    && nodes.last() == Some(&p.id)
                {
                    p.track_ids.push(key.clone());
                }
            }
            _ => {}
        }
    }
    if !seen_root {
        return Err("not a rekordbox XML collection (no DJ_PLAYLISTS)".into());
    }
    // Playlists keyed by location point at tracks by their ID instead.
    let by_location: HashMap<String, String> = library
        .tracks
        .iter()
        .map(|t| (t.info.path.clone(), t.id.clone()))
        .collect();
    for p in &mut library.playlists {
        for key in &mut p.track_ids {
            if key.starts_with("file://")
                && let Some(id) = by_location.get(&path_from_location(key))
            {
                *key = id.clone();
            }
        }
    }
    Ok(XmlLibrary { library, grids })
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0">
  <PRODUCT Name="rekordbox" Version="6.8.5" Company="AlphaTheta"/>
  <COLLECTION Entries="2">
    <TRACK TrackID="11" Name="Ceathair" Artist="Roll Dann" Kind="MP3 File" Size="9000000" TotalTime="4"
      AverageBpm="120.00" DateAdded="2024-03-01" BitRate="320" SampleRate="44100" Rating="204" PlayCount="3"
      Tonality="8A" Label="Cold" Colour="0x25FDE9" Location="file://localhost/Users/me/Music/Ceathair%20(Mix).mp3">
      <TEMPO Inizio="0.5" Bpm="120.00" Metro="4/4" Battito="2"/>
      <TEMPO Inizio="2.5" Bpm="60.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Drop" Type="0" Start="1.000" Num="0" Red="40" Green="226" Blue="20"/>
      <POSITION_MARK Name="" Type="4" Start="2.000" End="3.000" Num="-1"/>
      <POSITION_MARK Name="" Type="0" Start="3.500" Num="4"/>
    </TRACK>
    <TRACK TrackID="12" Name="Other" Location="file://localhost/C:/Music/Other.wav"/>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="2">
      <NODE Type="0" Name="Gigs" Count="1">
        <NODE Name="Friday" Type="1" KeyType="0" Entries="2">
          <TRACK Key="12"/><TRACK Key="11"/>
        </NODE>
      </NODE>
      <NODE Name="By path" Type="1" KeyType="1" Entries="1">
        <TRACK Key="file://localhost/Users/me/Music/Ceathair%20(Mix).mp3"/>
      </NODE>
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>"#;

    #[test]
    fn reads_a_rekordbox_xml_collection() {
        let XmlLibrary {
            library: lib,
            grids,
        } = read(XML).unwrap();
        let t = &lib.tracks[0].info;
        assert_eq!(t.path, "/Users/me/Music/Ceathair (Mix).mp3");
        assert_eq!(
            (t.rating, t.play_count, t.bpm, t.color),
            (4, 3, Some(120.0), Some(TrackColor::Aqua))
        );
        assert_eq!(t.key.map(|k| k.camelot()), Some("8A".into()));
        assert_eq!(lib.tracks[1].info.path, "C:/Music/Other.wav");

        let cues: Vec<_> = lib
            .cues
            .iter()
            .map(|c| (c.cue.hot_cue, c.cue.start_us, c.cue.end_us, c.kind))
            .collect();
        assert_eq!(
            cues,
            [
                (Some(0), 1_000_000, None, 1),
                (None, 2_000_000, Some(3_000_000), 0),
                (Some(4), 3_500_000, None, 6)
            ]
        );
        assert_eq!(lib.cues[0].cue.comment.as_deref(), Some("Drop"));
        // Red 40, Green 226, Blue 20 is palette colour 22 (#28E214).
        assert_eq!(
            (lib.cues[0].cue.color, lib.cues[1].cue.color),
            (Some(22), None)
        );

        // 120 BPM from 0.5 s starting on beat 2, then 60 BPM from 2.5 s to the end (4 s).
        let beats: Vec<_> = grids["11"]
            .beats
            .iter()
            .map(|b| (b.time_us, b.bar_position, b.bpm_centi))
            .collect();
        assert_eq!(
            beats,
            [
                (500_000, 2, 12000),
                (1_000_000, 3, 12000),
                (1_500_000, 4, 12000),
                (2_000_000, 1, 12000),
                (2_500_000, 1, 6000),
                (3_500_000, 2, 6000)
            ]
        );

        let lists: Vec<_> = lib
            .playlists
            .iter()
            .map(|p| {
                (
                    p.id.as_str(),
                    p.parent_id.as_deref(),
                    p.kind,
                    p.track_ids.clone(),
                )
            })
            .collect();
        assert_eq!(
            lists,
            [
                ("Gigs", None, PlaylistKind::Folder, vec![]),
                (
                    "Gigs/Friday",
                    Some("Gigs"),
                    PlaylistKind::Playlist,
                    vec!["12".to_string(), "11".into()]
                ),
                ("By path", None, PlaylistKind::Playlist, vec!["11".into()]),
            ]
        );
        assert!(read("<html/>").is_err());
    }
}
