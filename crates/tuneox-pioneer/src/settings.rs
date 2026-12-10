//! Player settings on a stick: `PIONEER/MYSETTING.DAT`, `MYSETTING2.DAT`
//! (players), `DJMMYSETTING.DAT` (mixer) and `DEVSETTING.DAT`. Players load
//! them when the stick goes in, as rekordbox's "My Settings" does.
//!
//! Each file is a 104-byte header (0x60, then brand, software and version
//! as 32-byte strings, then the body's length), the body, a CRC-16/XMODEM
//! and two zero bytes. The CRC covers the body, except in DJMMYSETTING
//! where it covers everything before it. Layout from pyrekordbox's notes,
//! enum values checked against Deep Symmetry's settings packet; checked
//! byte for byte against files rekordbox 7 wrote.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    My,
    My2,
    Djm,
    Dev,
}

impl File {
    pub const ALL: [File; 4] = [File::My, File::My2, File::Djm, File::Dev];

    pub fn name(self) -> &'static str {
        match self {
            File::My => "MYSETTING.DAT",
            File::My2 => "MYSETTING2.DAT",
            File::Djm => "DJMMYSETTING.DAT",
            File::Dev => "DEVSETTING.DAT",
        }
    }

    fn brand_version(self) -> (&'static str, &'static str) {
        match self {
            File::My | File::My2 => ("PIONEER", "0.001"),
            File::Djm => ("PioneerDJ", "1.000"),
            File::Dev => ("PIONEER DJ", "6.8.4"),
        }
    }

    /// The body rekordbox 7 writes with its default settings.
    fn default_body(self) -> &'static [u8] {
        match self {
            File::My => &[
                0x78, 0x56, 0x34, 0x12, 0x02, 0x00, 0x00, 0x00, 0x81, 0x83, 0x81, 0x88, 0x81, 0x01,
                0x82, 0x81, 0x81, 0x01, 0x01, 0x01, 0x82, 0x80, 0x80, 0x81, 0x80, 0x81, 0x80, 0x00,
                0x00, 0x81, 0x00, 0x00, 0x81, 0x81, 0x81, 0x80, 0x81, 0x80, 0x00, 0x00,
            ],
            File::My2 => &[
                0x81, 0x80, 0x83, 0x83, 0x81, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x81, 0x85, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
            File::Djm => &[
                0x78, 0x56, 0x34, 0x12, 0x01, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x81, 0x82,
                0x80, 0x80, 0x81, 0x81, 0x80, 0x81, 0x80, 0x80, 0x85, 0x82, 0x80, 0x80, 0x82, 0x84,
                0x81, 0x81, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
            File::Dev => &[
                0x78, 0x56, 0x34, 0x12, 0x01, 0x00, 0x00, 0x00, 0x01, 0x01, 0x04, 0x01, 0x02, 0x01,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00,
            ],
        }
    }
}

/// One setting: a byte of a file's body whose values are `0x80 + n` for the
/// n-th option (`first` instead of 0x80 where the options start higher).
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub file: File,
    /// From 0, in the body.
    pub at: usize,
    pub first: u8,
    pub options: &'static [&'static str],
}

const OFF_ON: &[&str] = &["off", "on"];

const fn f(name: &'static str, file: File, byte: usize, options: &'static [&'static str]) -> Field {
    Field {
        name,
        file,
        at: byte - 1,
        first: 0x80,
        options,
    }
}
const fn from_one(
    name: &'static str,
    file: File,
    byte: usize,
    options: &'static [&'static str],
) -> Field {
    Field {
        name,
        file,
        at: byte - 1,
        first: 0x81,
        options,
    }
}

use File::{Djm, My, My2};

/// Every setting TuneOx knows, by body byte (from 1, as documented).
pub const FIELDS: &[Field] = &[
    f("on_air_display", My, 9, OFF_ON),
    from_one("lcd_brightness", My, 10, &["1", "2", "3", "4", "5"]),
    f("quantize", My, 11, OFF_ON),
    f(
        "auto_cue_level",
        My,
        12,
        &[
            "-36dB", "-42dB", "-48dB", "-54dB", "-60dB", "-66dB", "-72dB", "-78dB", "memory",
        ],
    ),
    from_one(
        "language",
        My,
        13,
        &[
            "english",
            "french",
            "german",
            "italian",
            "dutch",
            "spanish",
            "russian",
            "korean",
            "chinese_simplified",
            "chinese_traditional",
            "japanese",
            "portuguese",
            "swedish",
            "czech",
            "hungarian",
            "danish",
            "greek",
            "turkish",
        ],
    ),
    f("jog_ring_brightness", My, 15, &["off", "dark", "bright"]),
    f("jog_ring_indicator", My, 16, OFF_ON),
    f("slip_flashing", My, 17, OFF_ON),
    f("disc_slot_illumination", My, 21, &["off", "dark", "bright"]),
    f("eject_lock", My, 22, &["unlock", "lock"]),
    f("sync", My, 23, OFF_ON),
    f("play_mode", My, 24, &["continue", "single"]),
    f("quantize_beat_value", My, 25, &["1", "1/2", "1/4", "1/8"]),
    f("hot_cue_autoload", My, 26, &["off", "on", "rekordbox"]),
    f("hot_cue_color", My, 27, OFF_ON),
    f("needle_lock", My, 30, &["unlock", "lock"]),
    f("time_mode", My, 33, &["elapsed", "remain"]),
    f("jog_mode", My, 34, &["cdj", "vinyl"]),
    f("auto_cue", My, 35, OFF_ON),
    f("master_tempo", My, 36, OFF_ON),
    f("tempo_range", My, 37, &["6%", "10%", "16%", "wide"]),
    f("phase_meter", My, 38, &["type1", "type2"]),
    f(
        "vinyl_speed_adjust",
        My2,
        1,
        &["touch_release", "touch", "release"],
    ),
    f(
        "jog_display_mode",
        My2,
        2,
        &["auto", "info", "simple", "artwork"],
    ),
    from_one("pad_button_brightness", My2, 3, &["1", "2", "3", "4"]),
    from_one("jog_lcd_brightness", My2, 4, &["1", "2", "3", "4", "5"]),
    f("waveform_divisions", My2, 5, &["time_scale", "phrase"]),
    f("waveform", My2, 11, &["waveform", "phase_meter"]),
    f(
        "beat_jump_beat_value",
        My2,
        13,
        &["1/2", "1", "2", "4", "8", "16", "32", "64"],
    ),
    f(
        "channel_fader_curve",
        Djm,
        13,
        &["steep_top", "linear", "steep_bottom"],
    ),
    f(
        "cross_fader_curve",
        Djm,
        14,
        &["constant", "slow_cut", "fast_cut"],
    ),
    f("headphones_pre_eq", Djm, 15, &["post_eq", "pre_eq"]),
    f("headphones_mono_split", Djm, 16, &["stereo", "mono_split"]),
    f("beat_fx_quantize", Djm, 17, OFF_ON),
    f("mic_low_cut", Djm, 18, OFF_ON),
    f("talk_over_mode", Djm, 19, &["advanced", "normal"]),
    f(
        "talk_over_level",
        Djm,
        20,
        &["-24dB", "-18dB", "-12dB", "-6dB"],
    ),
    f(
        "midi_channel",
        Djm,
        21,
        &[
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        ],
    ),
    f("midi_button_type", Djm, 22, &["toggle", "trigger"]),
    f(
        "display_brightness",
        Djm,
        23,
        &["white", "1", "2", "3", "4", "5"],
    ),
    f("indicator_brightness", Djm, 24, &["1", "2", "3"]),
    f(
        "channel_fader_curve_long",
        Djm,
        25,
        &["exponential", "smooth", "linear"],
    ),
];

impl Field {
    /// This setting's value in a body, or `None` for a byte outside its options.
    pub fn get(&self, body: &[u8]) -> Option<&'static str> {
        let n = body.get(self.at)?.checked_sub(self.first)?;
        self.options.get(n as usize).copied()
    }
}

/// The values rekordbox writes by default, by name.
pub fn defaults() -> BTreeMap<String, String> {
    FIELDS
        .iter()
        .filter_map(|f| {
            Some((
                f.name.to_string(),
                f.get(f.file.default_body())?.to_string(),
            ))
        })
        .collect()
}

/// The four files, with `values` (by name; the rest stay at their defaults).
/// Fails on an unknown name or value.
pub fn files(values: &BTreeMap<String, String>) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut bodies: Vec<Vec<u8>> = File::ALL
        .iter()
        .map(|f| f.default_body().to_vec())
        .collect();
    for (name, value) in values {
        let field = FIELDS
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| format!("no player setting called {name}"))?;
        let n = field
            .options
            .iter()
            .position(|o| o == value)
            .ok_or_else(|| format!("{name} can be {}, not {value}", field.options.join(", ")))?;
        let i = File::ALL.iter().position(|f| *f == field.file).unwrap();
        bodies[i][field.at] = field.first + n as u8;
    }
    Ok(File::ALL
        .iter()
        .zip(bodies)
        .map(|(f, b)| (f.name(), write(*f, &b)))
        .collect())
}

/// One file from its body.
pub fn write(file: File, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(108 + body.len());
    out.extend(0x60u32.to_le_bytes());
    let (brand, version) = file.brand_version();
    for s in [brand, "rekordbox", version] {
        let mut field = [0u8; 32];
        field[..s.len()].copy_from_slice(s.as_bytes());
        out.extend(field);
    }
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    let crc = crc16_xmodem(if file == File::Djm { &out } else { body });
    out.extend(crc.to_le_bytes());
    out.extend([0, 0]);
    out
}

/// A file's body, if it has the length its header gives.
pub fn body(data: &[u8]) -> Option<&[u8]> {
    let len = u32::from_le_bytes(data.get(100..104)?.try_into().ok()?) as usize;
    data.get(104..104 + len)
}

fn crc16_xmodem(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_come_out_as_rekordbox_writes_them() {
        // The checksums rekordbox 7 wrote for its defaults.
        let crcs = [0x7a48u16, 0xbb40, 0x07b0, 0x445a];
        let sizes = [148, 148, 160, 140];
        for (((_, data), crc), size) in files(&BTreeMap::new()).unwrap().iter().zip(crcs).zip(sizes)
        {
            assert_eq!(data.len(), size);
            assert_eq!(data[size - 4..], [crc as u8, (crc >> 8) as u8, 0, 0]);
        }
    }

    /// Set TUNEOX_SETTINGS_DIR to a stick's PIONEER folder holding the
    /// four files rekordbox wrote with its defaults.
    #[test]
    fn defaults_match_rekordbox_byte_for_byte() {
        let Ok(dir) = std::env::var("TUNEOX_SETTINGS_DIR") else {
            return;
        };
        for (name, data) in files(&BTreeMap::new()).unwrap() {
            let theirs = std::fs::read(std::path::Path::new(&dir).join(name)).unwrap();
            assert_eq!(data, theirs, "{name}");
        }
    }

    #[test]
    fn settings_land_in_their_byte() {
        let mut set = defaults();
        assert_eq!(set["quantize"], "on");
        assert_eq!(set["tempo_range"], "10%");
        set.insert("quantize".into(), "off".into());
        set.insert("channel_fader_curve".into(), "steep_bottom".into());
        let out = files(&set).unwrap();
        let my = body(&out[0].1).unwrap();
        assert_eq!(my[10], 0x80);
        assert_eq!(
            FIELDS
                .iter()
                .find(|f| f.name == "quantize")
                .unwrap()
                .get(my),
            Some("off")
        );
        assert_eq!(body(&out[2].1).unwrap()[12], 0x82);
        let bad = BTreeMap::from([("quantize".to_string(), "maybe".to_string())]);
        assert!(files(&bad).unwrap_err().contains("off, on"));
    }
}
