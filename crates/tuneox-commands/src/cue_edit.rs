//! Cue colours, comments (names) and active loops, as rekordbox's cue list
//! edits them.
//! The library changes at once (recorded, so `undo` reverses it) and every
//! deck holding the track shows it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Cue, TrackId};

use crate::{Command, Context, Effect, Error, Result};

/// Highest index of rekordbox's hot cue colour palette.
const MAX_COLOR: u8 = 62;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCueColorInput {
    pub track_id: TrackId,
    /// The hot cue's slot, 0 = A … 15 = P. Without it, the memory cue or
    /// loop starting at `start_us`.
    pub hot_cue: Option<u8>,
    pub start_us: Option<i64>,
    /// Index into rekordbox's hot cue palette, 1–62; null for the slot's
    /// default colour.
    pub color: Option<u8>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCueCommentInput {
    pub track_id: TrackId,
    /// The hot cue's slot, 0 = A … 15 = P. Without it, the memory cue or
    /// loop starting at `start_us`.
    pub hot_cue: Option<u8>,
    pub start_us: Option<i64>,
    /// The cue's name shown on the pad and in the cue list; null or empty
    /// removes it.
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CueEditOutput {
    /// The cues edited, as they were before (for undo).
    pub previous: Vec<Cue>,
    /// Decks (1–4) holding the track, which show the change.
    pub decks: Vec<u8>,
}

pub struct SetCueColor;

impl Command for SetCueColor {
    const NAME: &'static str = "set_cue_color";
    const DESCRIPTION: &'static str = "Sets a cue's colour: a hot cue by slot (0 = A … 15 = P) or a memory cue/loop by start_us. color is rekordbox's hot cue palette index 1–62, or null for the slot's default. Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetCueColorInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetCueColorInput) -> Result<CueEditOutput> {
        if input.color.is_some_and(|c| c == 0 || c > MAX_COLOR) {
            return Err(Error::InvalidInput(format!(
                "color must be 1–{MAX_COLOR} or null"
            )));
        }
        edit(
            ctx,
            input.track_id,
            input.hot_cue,
            input.start_us,
            Some(input.color),
            None,
            None,
        )
    }
}

pub struct SetCueComment;

impl Command for SetCueComment {
    const NAME: &'static str = "set_cue_comment";
    const DESCRIPTION: &'static str = "Names a cue (rekordbox's cue comment): a hot cue by slot (0 = A … 15 = P) or a memory cue/loop by start_us. null or empty removes the name. Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetCueCommentInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetCueCommentInput) -> Result<CueEditOutput> {
        let comment = input.comment.as_deref().map(str::trim);
        edit(
            ctx,
            input.track_id,
            input.hot_cue,
            input.start_us,
            None,
            Some(comment),
            None,
        )
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetActiveLoopInput {
    pub track_id: TrackId,
    /// Start of the memory loop.
    pub start_us: i64,
    pub active: bool,
}

pub struct SetActiveLoop;

impl Command for SetActiveLoop {
    const NAME: &'static str = "set_active_loop";
    const DESCRIPTION: &'static str = "Flags a memory loop (by start_us) as an active loop, or clears the flag. A deck playing the track engages an active loop by itself when playback reaches its start, as rekordbox with Active Loop Playback on. Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetActiveLoopInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetActiveLoopInput) -> Result<CueEditOutput> {
        ctx.flush_saves();
        let is_loop = ctx
            .library
            .cues(input.track_id)?
            .iter()
            .any(|c| c.hot_cue.is_none() && c.start_us == input.start_us && c.end_us.is_some());
        if !is_loop {
            return Err(Error::NotFound(format!(
                "memory loop at {} µs on track {}",
                input.start_us, input.track_id
            )));
        }
        let (track, start) = (input.track_id, Some(input.start_us));
        edit(ctx, track, None, start, None, None, Some(input.active))
    }
}

fn edit(
    ctx: &mut Context,
    track: TrackId,
    hot_cue: Option<u8>,
    start_us: Option<i64>,
    color: Option<Option<u8>>,
    comment: Option<Option<&str>>,
    active_loop: Option<bool>,
) -> Result<CueEditOutput> {
    let start_us = match (hot_cue, start_us) {
        (Some(slot), None) if slot < 16 => 0,
        (Some(slot), None) => {
            return Err(Error::InvalidInput(format!(
                "hot_cue must be 0–15, not {slot}"
            )));
        }
        (None, Some(t)) => t,
        _ => {
            return Err(Error::InvalidInput(
                "give hot_cue or start_us, not both".into(),
            ));
        }
    };
    // A cue just set on a deck may still be on its way to the library.
    ctx.flush_saves();
    let previous = ctx
        .library
        .edit_cue(track, hot_cue, start_us, color, comment, active_loop)?;
    if previous.is_empty() {
        return Err(Error::NotFound(match hot_cue {
            Some(slot) => format!("hot cue {} on track {track}", (b'A' + slot) as char),
            None => format!("memory cue at {start_us} µs on track {track}"),
        }));
    }
    let decks = match ctx.running_engine() {
        Some(engine) => {
            engine.reset_cues(track, &ctx.library.cues(track)?)?;
            engine.decks_with(track)
        }
        None => Vec::new(),
    };
    Ok(CueEditOutput { previous, decks })
}

/// Replaces a track's cues and shows them on the decks holding it. Returns
/// the cues it had before and those decks.
fn save(ctx: &mut Context, track: TrackId, cues: &[Cue]) -> Result<(Vec<Cue>, Vec<u8>)> {
    if let Some(c) = cues
        .iter()
        .find(|c| c.hot_cue.is_some_and(|s| s > 15) || c.start_us < 0)
    {
        return Err(Error::InvalidInput(format!(
            "bad cue: slot 0–15 and start_us ≥ 0, got {c:?}"
        )));
    }
    ctx.library
        .track(track)?
        .ok_or_else(|| Error::NotFound(format!("track {track}")))?;
    let previous = ctx.library.cues(track)?;
    ctx.library.set_cues(track, cues)?;
    let decks = match ctx.running_engine() {
        Some(engine) => {
            engine.reset_cues(track, &ctx.library.cues(track)?)?;
            engine.decks_with(track)
        }
        None => Vec::new(),
    };
    Ok((previous, decks))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCuesInput {
    pub track_id: TrackId,
    /// Every cue the track should have (hot cues by slot 0–15, memory cues with hot_cue null).
    pub cues: Vec<Cue>,
}

pub struct SetCues;

impl Command for SetCues {
    const NAME: &'static str = "set_cues";
    const DESCRIPTION: &'static str = "Replaces all of a track's hot cues, memory cues and loops (e.g. to undo convert_cues or copy_cues with their `previous`). Shows on the decks holding the track; re-imports from rekordbox keep it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = SetCuesInput;
    type Output = CueEditOutput;

    fn run(ctx: &mut Context, input: SetCuesInput) -> Result<CueEditOutput> {
        ctx.flush_saves();
        let (previous, decks) = save(ctx, input.track_id, &input.cues)?;
        Ok(CueEditOutput { previous, decks })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConvertCuesInput {
    pub track_id: TrackId,
    /// Hot cue slots (0 = A … 15 = P) to turn into memory cues.
    #[serde(default)]
    pub hot_cues: Vec<u8>,
    /// Memory cues/loops (by start_us) to turn into hot cues, in the first free slots.
    #[serde(default)]
    pub memory_cues: Vec<i64>,
    /// Then renumber the hot cues A, B, C… in the order they come in the track.
    #[serde(default)]
    pub sort_hot_cues: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ConvertCuesOutput {
    /// The track's cues before (for undo, with set_cues) and after.
    pub previous: Vec<Cue>,
    pub cues: Vec<Cue>,
    pub decks: Vec<u8>,
}

/// `cues` with the conversions done.
fn convert(mut cues: Vec<Cue>, hot: &[u8], memory: &[i64], sort: bool) -> Result<Vec<Cue>> {
    let same = |a: &Cue, b: &Cue| {
        a.hot_cue.is_none()
            && b.hot_cue.is_none()
            && a.start_us == b.start_us
            && a.end_us == b.end_us
    };
    for &slot in hot {
        let i = cues
            .iter()
            .position(|c| c.hot_cue == Some(slot))
            .ok_or_else(|| Error::NotFound(format!("hot cue {}", (b'A' + slot.min(25)) as char)))?;
        let mut c = cues.remove(i);
        c.hot_cue = None;
        // Already a memory cue there: not doubled.
        if !cues.iter().any(|m| same(m, &c)) {
            cues.push(c);
        }
    }
    for &start in memory {
        let i = cues
            .iter()
            .position(|c| c.hot_cue.is_none() && c.start_us == start)
            .ok_or_else(|| Error::NotFound(format!("memory cue at {start} µs")))?;
        let free = (0..16u8)
            .find(|s| !cues.iter().any(|c| c.hot_cue == Some(*s)))
            .ok_or_else(|| Error::InvalidInput("all 16 hot cue slots are taken".into()))?;
        cues[i].hot_cue = Some(free);
        cues[i].active_loop = false;
    }
    if sort {
        let mut hot: Vec<_> = cues.iter_mut().filter(|c| c.hot_cue.is_some()).collect();
        hot.sort_by_key(|c| c.start_us);
        for (slot, c) in hot.into_iter().enumerate() {
            c.hot_cue = Some(slot as u8);
        }
    }
    Ok(cues)
}

pub struct ConvertCues;

impl Command for ConvertCues {
    const NAME: &'static str = "convert_cues";
    const DESCRIPTION: &'static str = "Turns hot cues into memory cues and memory cues into hot cues (in the first free slots A–P), keeping colour, name and loop; optionally renumbers the hot cues A, B, C… in track order, as rekordbox's cue list menu. Shows on the decks holding the track; `previous` undoes it with set_cues.";
    const EFFECT: Effect = Effect::Edit;
    type Input = ConvertCuesInput;
    type Output = ConvertCuesOutput;

    fn run(ctx: &mut Context, input: ConvertCuesInput) -> Result<ConvertCuesOutput> {
        ctx.flush_saves();
        let cues = convert(
            ctx.library.cues(input.track_id)?,
            &input.hot_cues,
            &input.memory_cues,
            input.sort_hot_cues,
        )?;
        let (previous, decks) = save(ctx, input.track_id, &cues)?;
        Ok(ConvertCuesOutput {
            previous,
            cues: ctx.library.cues(input.track_id)?,
            decks,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyCuesInput {
    /// The track whose cues are copied.
    pub from: TrackId,
    pub to: Vec<TrackId>,
    /// Add to the tracks' own cues instead of replacing them: memory cues
    /// that aren't there yet, and hot cues into slots that are free.
    #[serde(default)]
    pub merge: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CopiedCues {
    pub track_id: TrackId,
    /// Its cues before (for undo, with set_cues).
    pub previous: Vec<Cue>,
    /// Cues left out because they're past the end of this track.
    pub past_end: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CopyCuesOutput {
    pub tracks: Vec<CopiedCues>,
    pub decks: Vec<u8>,
}

pub struct CopyCues;

impl Command for CopyCues {
    const NAME: &'static str = "copy_cues";
    const DESCRIPTION: &'static str = "Copies a track's hot cues, memory cues and loops onto other tracks (another copy or a re-release of the song), at the same times, replacing their cues or merged with them. Cues past the end of a shorter track are left out (past_end says how many). Each target's `previous` undoes it with set_cues.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CopyCuesInput;
    type Output = CopyCuesOutput;

    fn run(ctx: &mut Context, input: CopyCuesInput) -> Result<CopyCuesOutput> {
        ctx.flush_saves();
        ctx.library
            .track(input.from)?
            .ok_or_else(|| Error::NotFound(format!("track {}", input.from)))?;
        let source = ctx.library.cues(input.from)?;
        let mut out = CopyCuesOutput {
            tracks: vec![],
            decks: vec![],
        };
        for &to in input.to.iter().filter(|&&t| t != input.from) {
            let mut cues = if input.merge {
                ctx.library.cues(to)?
            } else {
                vec![]
            };
            let length_us = ctx
                .library
                .track(to)?
                .and_then(|t| t.info.duration_secs)
                .map_or(i64::MAX, |s| (s * 1e6) as i64);
            let mut past_end = 0;
            for c in &source {
                // A loop may end on the last sample; tags round the length.
                if c.start_us >= length_us
                    || c.end_us
                        .is_some_and(|e| e > length_us.saturating_add(100_000))
                {
                    past_end += 1;
                    continue;
                }
                let taken = match c.hot_cue {
                    Some(slot) => cues.iter().any(|m| m.hot_cue == Some(slot)),
                    None => cues.iter().any(|m| {
                        m.hot_cue.is_none() && m.start_us == c.start_us && m.end_us == c.end_us
                    }),
                };
                if !taken {
                    cues.push(c.clone());
                }
            }
            let (previous, decks) = save(ctx, to, &cues)?;
            out.tracks.push(CopiedCues {
                track_id: to,
                previous,
                past_end,
            });
            out.decks.extend(decks);
        }
        out.decks.sort();
        out.decks.dedup();
        Ok(out)
    }
}

#[cfg(test)]
mod convert_tests {
    use super::*;
    use crate::run_json;
    use serde_json::json;
    use tuneox_library::Library;

    fn cue(hot: Option<u8>, ms: i64, end: Option<i64>) -> Cue {
        Cue {
            hot_cue: hot,
            start_us: ms * 1000,
            end_us: end.map(|e| e * 1000),
            color: Some(5),
            comment: Some(format!("{ms}")),
            active_loop: false,
        }
    }

    fn track(ctx: &mut Context, name: &str) -> TrackId {
        let import = ctx.library.import("test", "local").unwrap();
        let info = tuneox_core::TrackInfo {
            path: format!("/m/{name}.mp3"),
            title: name.into(),
            ..Default::default()
        };
        let id = import.upsert_track(name, &info, None).unwrap().id;
        import.commit().unwrap();
        id
    }

    #[test]
    fn hot_and_memory_cues_convert_and_sort() {
        let cues = vec![
            cue(Some(2), 30, None),
            cue(Some(0), 50, None),
            cue(None, 10, Some(12)),
            cue(None, 30, None),
        ];
        // C (30 s) becomes memory: a memory cue is already there, so not doubled;
        // the 10 s loop becomes a hot cue in the first free slot (B), keeping its loop and name.
        let got = convert(cues.clone(), &[2], &[10_000], false).unwrap();
        let hot: Vec<_> = got
            .iter()
            .filter_map(|c| {
                c.hot_cue
                    .map(|s| (s, c.start_us / 1000, c.end_us.is_some()))
            })
            .collect();
        assert_eq!(hot, [(0, 50, false), (1, 10, true)]);
        assert_eq!(got.iter().filter(|c| c.hot_cue.is_none()).count(), 1);
        assert_eq!(
            got.iter()
                .find(|c| c.hot_cue == Some(1))
                .unwrap()
                .comment
                .as_deref(),
            Some("10")
        );
        // Sorted: A, B, C… in track order.
        let sorted = convert(cues, &[], &[], true).unwrap();
        let hot: Vec<_> = sorted
            .iter()
            .filter_map(|c| c.hot_cue.map(|s| (s, c.start_us / 1000)))
            .collect();
        assert_eq!(hot, [(0, 30), (1, 50)]);
        assert!(convert(vec![], &[3], &[], false).is_err(), "no hot cue D");
    }

    #[test]
    fn cues_copy_onto_other_tracks_and_undo() {
        let mut ctx = Context::new(Library::open_in_memory().unwrap(), None);
        let (a, b) = (track(&mut ctx, "a"), track(&mut ctx, "b"));
        ctx.library
            .set_cues(a, &[cue(Some(0), 1, None), cue(None, 2, Some(4))])
            .unwrap();
        ctx.library
            .set_cues(b, &[cue(Some(0), 9, None), cue(Some(1), 8, None)])
            .unwrap();

        let merged = run_json(
            &mut ctx,
            "copy_cues",
            json!({ "from": a, "to": [b], "merge": true }),
        )
        .unwrap();
        let keys = |ctx: &Context| -> Vec<_> {
            ctx.library
                .cues(b)
                .unwrap()
                .iter()
                .map(|c| (c.hot_cue, c.start_us / 1000))
                .collect()
        };
        // B's own A stays; the memory loop is added.
        assert_eq!(keys(&ctx), [(None, 2), (Some(0), 9), (Some(1), 8)]);

        run_json(&mut ctx, "copy_cues", json!({ "from": a, "to": [b] })).unwrap();
        assert_eq!(keys(&ctx), [(None, 2), (Some(0), 1)]);
        // Undo the merge: B's cues as they were.
        run_json(
            &mut ctx,
            "set_cues",
            json!({ "track_id": b, "cues": merged["tracks"][0]["previous"] }),
        )
        .unwrap();
        assert_eq!(keys(&ctx), [(Some(0), 9), (Some(1), 8)]);

        // A shorter track takes only the cues that fit.
        let import = ctx.library.import("test", "local").unwrap();
        let info = tuneox_core::TrackInfo {
            path: "/m/short.mp3".into(),
            title: "short".into(),
            duration_secs: Some(0.0015),
            ..Default::default()
        };
        let short = import.upsert_track("short", &info, None).unwrap().id;
        import.commit().unwrap();
        let out = run_json(&mut ctx, "copy_cues", json!({ "from": a, "to": [short] })).unwrap();
        assert_eq!(out["tracks"][0]["past_end"], 1);
        assert_eq!(ctx.library.cues(short).unwrap().len(), 1);
    }
}
