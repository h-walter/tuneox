//! Waveform data for drawing a track, decoded on demand from its rekordbox
//! analysis files. Nothing is stored in the library.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{BandGains, TrackId, Waveform, WaveformResolution, WaveformStyle};
use tuneox_pioneer::anlz::{self, AnlzFile};

use crate::{Command, Context, Effect, Error, Result};

pub struct GetWaveform;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetWaveformInput {
    pub track_id: TrackId,
    pub style: WaveformStyle,
    /// `preview` spans the whole track; `detail` is the scrolling waveform.
    pub resolution: WaveformResolution,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GetWaveformOutput {
    pub track_id: TrackId,
    pub style: WaveformStyle,
    pub resolution: WaveformResolution,
    pub columns: u32,
    /// Columns per second of audio for detail waveforms (150); null for
    /// previews, whose columns span the whole track.
    pub columns_per_second: Option<f64>,
    pub bytes_per_column: u32,
    /// `columns` × `bytes_per_column` bytes, base64 with padding.
    pub data_base64: String,
    /// `three_band` only: the gain rekordbox's analysis applied to each band.
    /// The levels already include it.
    pub band_gains: Option<BandGains>,
}

impl Command for GetWaveform {
    const NAME: &'static str = "get_waveform";
    const DESCRIPTION: &'static str = "Waveform data for drawing a track, from its rekordbox analysis or else TuneOx's own (analyze_tracks). \
        A detail waveform is TuneOx's own when it has one (rekordbox's deck also draws it from the audio), else rekordbox's. A preview spans the whole track (400 columns for blue, 1200 for rgb and three_band); \
        a detail waveform has 150 columns per second. data_base64 holds one fixed-size record \
        per column, each value 0-255 where 255 is full scale: blue = height, whiteness; \
        rgb detail = red, green, blue, height; rgb preview = rekordbox's six overview values; \
        three_band = low, mid, high.";
    const EFFECT: Effect = Effect::Read;
    type Input = GetWaveformInput;
    type Output = GetWaveformOutput;

    fn run(ctx: &mut Context, input: GetWaveformInput) -> Result<GetWaveformOutput> {
        let waveform = load_waveform(&ctx.library, input.track_id, input.style, input.resolution)?;
        Ok(output(input.track_id, input.resolution, waveform))
    }
}

/// A track's waveform: from its rekordbox analysis files, or TuneOx's own.
/// A detail waveform is TuneOx's own when it made one, as rekordbox's deck
/// builds its scrolling waveform from the audio: the ANLZ detail is what
/// CDJs show, and some tracks' ANLZ detail all but drops quiet parts (an
/// intro at -24 dB drawn at 0–8 of 255).
pub(crate) fn load_waveform(
    library: &tuneox_library::Library,
    track_id: TrackId,
    style: WaveformStyle,
    resolution: WaveformResolution,
) -> Result<Waveform> {
    let what = format!("{} {} waveform", style.as_str(), resolution.as_str());
    let dir = library.analysis_dir(track_id)?;
    if (dir.is_none() || resolution == WaveformResolution::Detail)
        && let Some(waveform) = library.generated_waveform(track_id, style, resolution)?
    {
        return Ok(waveform);
    }
    // TuneOx's own analysis keeps no RGB overview: make it from the details.
    if dir.is_none()
        && (style, resolution) == (WaveformStyle::Rgb, WaveformResolution::Preview)
        && let Some(rgb) =
            library.generated_waveform(track_id, style, WaveformResolution::Detail)?
        && let Some(bands) = library.generated_waveform(
            track_id,
            WaveformStyle::ThreeBand,
            WaveformResolution::Detail,
        )?
        && let Some(waveform) = anlz::rgb_preview(&rgb, &bands)
    {
        return Ok(waveform);
    }
    let Some(dir) = dir else {
        return Err(match library.track(track_id)? {
            None => Error::NotFound(format!("track {track_id}")),
            Some(_) => Error::NotFound(format!(
                "track {track_id} has no analysis, so no {what} (analyze_tracks makes one)"
            )),
        });
    };
    let path = Path::new(&dir).join(format!(
        "ANLZ0000.{}",
        anlz::waveform_file_extension(style, resolution)
    ));
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::NotFound(format!(
                "track {track_id} has no {what}: {} is missing",
                path.display()
            )));
        }
        Err(e) => return Err(e.into()),
    };
    let waveform = AnlzFile::parse(bytes)
        .and_then(|anlz| anlz.waveform(style, resolution))
        .map_err(|e| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            ))
        })?
        .ok_or_else(|| {
            Error::NotFound(format!(
                "track {track_id} has no {what} in {}",
                path.display()
            ))
        })?;
    Ok(waveform)
}

pub struct GetPhrases;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetPhrasesInput {
    pub track_id: TrackId,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct GetPhrasesOutput {
    pub track_id: TrackId,
    /// rekordbox's track mood ("high", "mid", "low"), which names the
    /// phrases; null with no phrase analysis.
    pub mood: Option<String>,
    /// The beat (from 1) where the last phrase ends.
    pub end_beat: Option<u16>,
    /// In order; empty with no phrase analysis.
    pub phrases: Vec<PhraseOut>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PhraseOut {
    /// First beat, counting from 1 on the track's beat grid.
    pub beat: u16,
    /// rekordbox's phrase kind for the mood.
    pub kind: u16,
    /// "Intro", "Up", "Down", "Chorus", "Verse 1" … "Bridge", "Outro".
    pub label: String,
    /// It ends with a fill-in.
    pub fill: bool,
}

impl Command for GetPhrases {
    const NAME: &'static str = "get_phrases";
    const DESCRIPTION: &'static str = "A track's phrases (Intro, Up, Down, Chorus, Verse, Bridge, Outro) from rekordbox's phrase analysis, by beat on the beat grid; empty when the track has none (or TuneOx's own phrase analysis, see detect_phrases).";
    const EFFECT: Effect = Effect::Read;
    type Input = GetPhrasesInput;
    type Output = GetPhrasesOutput;

    fn run(ctx: &mut Context, input: GetPhrasesInput) -> Result<GetPhrasesOutput> {
        phrases_of(&ctx.library, input)
    }
}

fn output(
    track_id: TrackId,
    resolution: WaveformResolution,
    waveform: Waveform,
) -> GetWaveformOutput {
    GetWaveformOutput {
        track_id,
        style: waveform.style,
        resolution,
        columns: waveform.columns,
        columns_per_second: waveform.columns_per_second,
        bytes_per_column: waveform.bytes_per_column() as u32,
        data_base64: STANDARD.encode(&waveform.data),
        band_gains: waveform.band_gains,
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PhraseIn {
    /// First beat, counting from 1 on the beat grid.
    pub beat: u16,
    /// A name for the mood ("Intro", "Up", "Down", "Chorus", "Outro" for
    /// high; "Verse 1"–"Verse 6", "Bridge", "Chorus", "Outro" for mid; …).
    pub label: String,
    #[serde(default)]
    pub fill: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPhrasesInput {
    pub track_id: TrackId,
    /// "high", "mid" or "low": which names the phrases take.
    #[serde(default)]
    pub mood: Option<String>,
    /// The phrases in order; leave out with `reset`.
    #[serde(default)]
    pub phrases: Vec<PhraseIn>,
    /// The beat where the last phrase ends (default: the track's last beat).
    #[serde(default)]
    pub end_beat: Option<u16>,
    /// Forget the edit and go back to rekordbox's phrases (or none).
    #[serde(default)]
    pub reset: bool,
}

pub struct SetPhrases;

impl Command for SetPhrases {
    const NAME: &'static str = "set_phrases";
    const DESCRIPTION: &'static str = "Edits a track's phrases: the mood (high/mid/low) and each phrase's first beat, name for that mood and fill-in. Saved in TuneOx's library and used instead of rekordbox's phrase analysis (which isn't changed); `reset` goes back to it. Returns the phrases as get_phrases now gives them.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetPhrasesInput;
    type Output = GetPhrasesOutput;

    fn run(ctx: &mut Context, input: SetPhrasesInput) -> Result<GetPhrasesOutput> {
        let track_id = input.track_id;
        if ctx.library.track(track_id)?.is_none() {
            return Err(Error::NotFound(format!("track {track_id}")));
        }
        if input.reset {
            ctx.library.set_phrases(track_id, None)?;
            return GetPhrases::run(ctx, GetPhrasesInput { track_id });
        }
        let mood_name = input.mood.as_deref().unwrap_or("high");
        let mood = match mood_name {
            "high" => anlz::PhraseMood::High,
            "mid" => anlz::PhraseMood::Mid,
            "low" => anlz::PhraseMood::Low,
            other => {
                return Err(Error::InvalidInput(format!(
                    "mood is high, mid or low, not {other}"
                )));
            }
        };
        let mut phrases = Vec::new();
        for p in input.phrases {
            if p.beat == 0 || phrases.last().is_some_and(|l: &PhraseOut| l.beat >= p.beat) {
                return Err(Error::InvalidInput(
                    "phrases start on beats from 1, in order".into(),
                ));
            }
            let kind = (1..=10)
                .find(|&k| anlz::phrase_label(mood, k).eq_ignore_ascii_case(&p.label))
                .ok_or_else(|| {
                    Error::InvalidInput(format!("no {mood_name}-mood phrase called {}", p.label))
                })?;
            phrases.push(PhraseOut {
                beat: p.beat,
                kind,
                label: anlz::phrase_label(mood, kind).to_string(),
                fill: p.fill,
            });
        }
        let end_beat = match input.end_beat {
            Some(b) => Some(b),
            None => ctx
                .library
                .beat_grid(track_id)?
                .map(|g| g.beats.len() as u16),
        };
        let out = GetPhrasesOutput {
            track_id,
            mood: Some(mood_name.to_string()),
            end_beat,
            phrases,
        };
        ctx.library
            .set_phrases(track_id, Some(&serde_json::to_string(&out).expect("JSON")))?;
        Ok(out)
    }
}

/// A track's phrases: TuneOx's (edited or detected) or else rekordbox's.
pub(crate) fn phrases_of(
    library: &tuneox_library::Library,
    input: GetPhrasesInput,
) -> Result<GetPhrasesOutput> {
    let track_id = input.track_id;
    if library.track(track_id)?.is_none() {
        return Err(Error::NotFound(format!("track {track_id}")));
    }
    let mut out = GetPhrasesOutput {
        track_id,
        mood: None,
        end_beat: None,
        phrases: Vec::new(),
    };
    // Phrases edited in TuneOx win over rekordbox's.
    if let Some(json) = library.phrases(track_id)? {
        return serde_json::from_str(&json).map_err(|e| Error::InvalidInput(e.to_string()));
    }
    let Some(dir) = library.analysis_dir(track_id)? else {
        return Ok(out);
    };
    let path = Path::new(&dir).join("ANLZ0000.EXT");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    let phrases = AnlzFile::parse(bytes)
        .and_then(|anlz| anlz.phrases())
        .map_err(|e| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            ))
        })?;
    if let Some(p) = phrases {
        out.mood = Some(
            match p.mood {
                anlz::PhraseMood::High => "high",
                anlz::PhraseMood::Mid => "mid",
                anlz::PhraseMood::Low => "low",
            }
            .into(),
        );
        out.end_beat = Some(p.end_beat);
        out.phrases = p
            .phrases
            .into_iter()
            .map(|p| PhraseOut {
                beat: p.beat,
                kind: p.kind,
                label: p.label.into(),
                fill: p.fill,
            })
            .collect();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::{Value, json};
    use tuneox_core::TrackInfo;
    use tuneox_library::Library;

    use crate::{Context, Error, run_json};

    /// A waveform table section: entry size, entry count, rate field, entries.
    fn table(tag: &[u8; 4], entry_size: u32, entries: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend(24u32.to_be_bytes());
        out.extend((24 + entries.len() as u32).to_be_bytes());
        out.extend(entry_size.to_be_bytes());
        out.extend((entries.len() as u32 / entry_size).to_be_bytes());
        out.extend(0x0096_0000u32.to_be_bytes());
        out.extend(entries);
        out
    }

    fn anlz(sections: &[Vec<u8>]) -> Vec<u8> {
        let body = sections.concat();
        let mut out = b"PMAI".to_vec();
        out.extend(28u32.to_be_bytes());
        out.extend((28 + body.len() as u32).to_be_bytes());
        out.extend([0; 16]);
        out.extend(body);
        out
    }

    #[test]
    fn phrases_can_be_edited_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        let get =
            |ctx: &mut Context| run_json(ctx, "get_phrases", json!({ "track_id": 2 })).unwrap();
        assert_eq!(get(&mut ctx)["phrases"], json!([]), "no rekordbox phrases");
        let edit = json!({ "track_id": 2, "mood": "mid", "end_beat": 129, "phrases": [
            { "beat": 1, "label": "Intro" },
            { "beat": 33, "label": "verse 1", "fill": true },
            { "beat": 65, "label": "Chorus" },
            { "beat": 97, "label": "Outro" },
        ] });
        run_json(&mut ctx, "set_phrases", edit).unwrap();
        let out = get(&mut ctx);
        assert_eq!(out["mood"], "mid");
        assert_eq!(out["end_beat"], 129);
        let p = &out["phrases"];
        assert_eq!(
            (
                p[1]["label"].as_str(),
                p[1]["kind"].as_u64(),
                p[1]["fill"].as_bool()
            ),
            (Some("Verse 1"), Some(2), Some(true))
        );
        assert_eq!(
            (p[2]["label"].as_str(), p[2]["kind"].as_u64()),
            (Some("Chorus"), Some(9))
        );
        // Names belong to a mood, and beats go in order.
        let bad =
            json!({ "track_id": 2, "mood": "high", "phrases": [{ "beat": 1, "label": "Bridge" }] });
        assert!(run_json(&mut ctx, "set_phrases", bad).is_err());
        let bad = json!({ "track_id": 2, "phrases": [{ "beat": 9, "label": "Up" }, { "beat": 9, "label": "Down" }] });
        assert!(run_json(&mut ctx, "set_phrases", bad).is_err());
        let out = run_json(
            &mut ctx,
            "set_phrases",
            json!({ "track_id": 2, "reset": true }),
        )
        .unwrap();
        assert_eq!(out["phrases"], json!([]));
    }

    /// A library with two tracks: 1 has analysis files (an `.EXT` with an
    /// rgb detail waveform, a `.2EX` with a 3-band preview, gains and a
    /// corrupt 3-band detail, no `.DAT`), 2 has none.
    fn context(dir: &Path) -> Context {
        // Two columns: red 7 / height 31, then green 4 / blue 7 / height 2.
        let pwv5 = [0xe0, 0x7c, 0x13, 0x88];
        std::fs::write(dir.join("ANLZ0000.EXT"), anlz(&[table(b"PWV5", 2, &pwv5)])).unwrap();
        let mut pwv7 = table(b"PWV7", 3, &[1, 2, 3, 4, 5, 6]);
        pwv7[16..20].copy_from_slice(&9u32.to_be_bytes()); // claims 9 entries
        let mut pwv6 = table(b"PWV6", 3, &[127, 0, 64]);
        pwv6.drain(20..24); // the preview header has no rate field
        pwv6[4..8].copy_from_slice(&20u32.to_be_bytes());
        pwv6[8..12].copy_from_slice(&23u32.to_be_bytes());
        let mut pwvc = b"PWVC".to_vec();
        pwvc.extend(14u32.to_be_bytes());
        pwvc.extend(20u32.to_be_bytes());
        pwvc.extend([0, 0, 0, 80, 0, 100, 1, 244]);
        std::fs::write(dir.join("ANLZ0000.2EX"), anlz(&[pwv7, pwv6, pwvc])).unwrap();

        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        let dir = dir.display().to_string();
        for (id, path, analysis) in [("1", "/a.aiff", Some(dir.as_str())), ("2", "/b.mp3", None)] {
            let info = TrackInfo {
                path: path.into(),
                title: id.into(),
                ..TrackInfo::default()
            };
            import.upsert_track(id, &info, analysis).unwrap();
        }
        import.commit().unwrap();
        Context::new(library, None)
    }

    fn get(ctx: &mut Context, track: i64, style: &str, resolution: &str) -> crate::Result<Value> {
        run_json(
            ctx,
            "get_waveform",
            json!({ "track_id": track, "style": style, "resolution": resolution }),
        )
    }

    #[test]
    fn detail_is_tuneox_s_own_when_it_made_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        let own = tuneox_core::Waveform::new(
            tuneox_core::WaveformStyle::Rgb,
            Some(150.0),
            [1, 2, 3, 49].repeat(3),
        )
        .unwrap();
        ctx.library
            .save_analysis(1, None, None, &[own], None, None, None, false)
            .unwrap();
        // The deck's detail is TuneOx's own (rekordbox draws its own from
        // the audio too); the preview stays rekordbox's.
        let out = get(&mut ctx, 1, "rgb", "detail").unwrap();
        assert_eq!(out["columns"], 3);
        let out = get(&mut ctx, 1, "three_band", "preview").unwrap();
        assert!(out["band_gains"]["low"].is_number(), "{out}");
    }

    #[test]
    fn rgb_overview_comes_from_tuneox_s_own_details() {
        // Without one, RGB and BLUE overviews fell back to 3-band for tracks
        // TuneOx analysed itself (track 2 has no rekordbox analysis).
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        let wave = |style, record: &[u8]| {
            tuneox_core::Waveform::new(style, Some(150.0), record.repeat(1500)).unwrap()
        };
        let rgb = wave(tuneox_core::WaveformStyle::Rgb, &[255, 0, 0, 200]);
        let bands = wave(tuneox_core::WaveformStyle::ThreeBand, &[200, 40, 10]);
        ctx.library
            .save_analysis(2, None, None, &[rgb, bands], None, None, None, false)
            .unwrap();
        let out = get(&mut ctx, 2, "rgb", "preview").unwrap();
        assert_eq!(
            (out["columns"].as_u64(), out["bytes_per_column"].as_u64()),
            (Some(1200), Some(6))
        );
        let data = STANDARD
            .decode(out["data_base64"].as_str().unwrap())
            .unwrap();
        let (low, mid, high) = (data[3], data[4], data[5]);
        assert!(low > mid && mid >= high && low > 0, "{low} {mid} {high}");
    }

    #[test]
    fn returns_records_as_base64() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        let out = get(&mut ctx, 1, "rgb", "detail").unwrap();
        assert_eq!(out["track_id"], 1);
        assert_eq!(out["style"], "rgb");
        assert_eq!(out["resolution"], "detail");
        assert_eq!(out["columns"], 2);
        assert_eq!(out["columns_per_second"], 150.0);
        assert_eq!(out["bytes_per_column"], 4);
        let data = STANDARD
            .decode(out["data_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(data, [255, 0, 0, 255, 0, 146, 255, 16]);
        assert_eq!(out["band_gains"], Value::Null);

        let out = get(&mut ctx, 1, "three_band", "preview").unwrap();
        assert_eq!(out["columns"], 1);
        assert_eq!(out["columns_per_second"], Value::Null);
        assert_eq!(out["bytes_per_column"], 3);
        let data = STANDARD
            .decode(out["data_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(data, [255, 0, 129], "low, mid, high");
        assert_eq!(
            out["band_gains"],
            json!({ "low": 0.8, "mid": 1.0, "high": 5.0 })
        );
    }

    #[test]
    fn explains_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context(dir.path());
        let not_found = |r: crate::Result<Value>| match r {
            Err(Error::NotFound(msg)) => msg,
            other => panic!("expected NotFound, got {other:?}"),
        };
        assert_eq!(not_found(get(&mut ctx, 99, "rgb", "detail")), "track 99");
        assert!(not_found(get(&mut ctx, 2, "blue", "preview")).contains("no analysis"));
        assert!(not_found(get(&mut ctx, 1, "blue", "preview")).contains("ANLZ0000.DAT is missing"));
        assert!(not_found(get(&mut ctx, 1, "rgb", "preview")).contains("no rgb preview waveform"));
        assert!(matches!(
            get(&mut ctx, 1, "three_band", "detail"),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData
        ));
        assert!(matches!(
            get(&mut ctx, 1, "sparkly", "detail"),
            Err(Error::InvalidInput(_))
        ));
    }
}
