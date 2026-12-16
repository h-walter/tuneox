//! Editing tracks' tags: one track from the detail panel, or many at once.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use tuneox_core::{MusicalKey, TrackColor, TrackId};
use tuneox_library::TrackEdit;

use crate::{Command, Context, Effect, Error, Result};

/// Tells a field that's missing (leave it) from one that's null (clear it).
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub struct UpdateTracks;

/// Leave a field out to keep it; set it to null (or "") to clear it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTracksInput {
    /// The tracks to change; every one gets the same values.
    pub ids: Vec<TrackId>,
    /// Can't be cleared.
    pub title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub artist: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub album: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub genre: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub label: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub remixer: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub composer: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub comment: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub year: Option<Option<u16>>,
    #[serde(default, deserialize_with = "present")]
    pub track_number: Option<Option<u32>>,
    /// Classic (`Am`) or Camelot (`8A`).
    #[serde(default, deserialize_with = "present")]
    pub key: Option<Option<String>>,
    /// 0–5 stars; 0 (or null) for none.
    #[serde(default, deserialize_with = "present")]
    pub rating: Option<Option<u8>>,
    #[serde(default, deserialize_with = "present")]
    pub color: Option<Option<TrackColor>>,
    /// The track's BPM. A steady beat grid takes it too, its first downbeat
    /// staying put; one that changes tempo, or a locked one, is left.
    #[serde(default, deserialize_with = "present")]
    pub bpm: Option<Option<f64>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct UpdateTracksOutput {
    pub updated: u64,
}

impl Command for UpdateTracks {
    const NAME: &'static str = "update_tracks";
    const DESCRIPTION: &'static str = "Edits tags (title, artist, album, genre, label, remixer, composer, comment, year, track number, rating, colour, key, BPM) of one or more tracks in one go. Leave a field out to keep it, set it to null to clear it. Edited tags survive a rekordbox re-import; key and BPM do once the analysis is locked (set_analysis_lock). The audio files aren't changed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = UpdateTracksInput;
    type Output = UpdateTracksOutput;

    fn run(ctx: &mut Context, input: UpdateTracksInput) -> Result<UpdateTracksOutput> {
        let rating = input.rating.map(Option::unwrap_or_default);
        if let Some(stars) = rating.filter(|r| *r > 5) {
            return Err(Error::InvalidInput(format!(
                "rating must be 0–5, not {stars}"
            )));
        }
        let edit = TrackEdit {
            title: input.title,
            artist: input.artist,
            album: input.album,
            genre: input.genre,
            label: input.label,
            remixer: input.remixer,
            composer: input.composer,
            comment: input.comment,
            year: input.year,
            track_number: input.track_number,
            key: match input
                .key
                .as_ref()
                .map(|k| k.as_deref().map(str::trim).filter(|k| !k.is_empty()))
            {
                Some(Some(k)) => {
                    Some(Some(MusicalKey::parse(k).ok_or_else(|| {
                        Error::InvalidInput(format!("{k:?} isn't a key"))
                    })?))
                }
                Some(None) => Some(None),
                None => None,
            },
            bpm: input.bpm,
            rating,
            color: input.color,
        };
        let updated = ctx.library.update_tracks(&input.ids, &edit)?;
        Ok(UpdateTracksOutput { updated })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tuneox_core::TrackInfo;
    use tuneox_library::Library;

    use crate::{Context, run_json};

    #[test]
    fn update_tracks_edits_many_tracks_in_one_transaction() {
        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        let ids: Vec<i64> = ["a", "b", "c"]
            .iter()
            .map(|n| {
                let info = TrackInfo {
                    path: format!("/m/{n}.mp3"),
                    title: n.to_string(),
                    artist: Some("Someone".into()),
                    ..Default::default()
                };
                import.upsert_track(n, &info, None).unwrap().id
            })
            .collect();
        import.commit().unwrap();
        let mut ctx = Context::new(library, None);

        let out = run_json(
            &mut ctx,
            "update_tracks",
            json!({ "ids": ids, "genre": "Techno", "artist": null }),
        )
        .unwrap();
        assert_eq!(out["updated"], 3);
        for &id in &ids {
            let t = &run_json(&mut ctx, "get_track", json!({ "id": id })).unwrap()["track"];
            assert_eq!(t["genre"], "Techno");
            assert!(t["artist"].is_null(), "null clears");
            assert_eq!(t["title"].as_str().unwrap().len(), 1, "left out: kept");
        }

        // Stars and colour, set and cleared.
        let one = |ctx: &mut Context| {
            run_json(ctx, "get_track", json!({ "id": ids[0] })).unwrap()["track"].clone()
        };
        let set = json!({ "ids": ids, "rating": 4, "color": "aqua" });
        run_json(&mut ctx, "update_tracks", set).unwrap();
        assert_eq!(
            (&one(&mut ctx)["rating"], &one(&mut ctx)["color"]),
            (&json!(4), &json!("aqua"))
        );
        let clear = json!({ "ids": ids, "rating": null, "color": null });
        run_json(&mut ctx, "update_tracks", clear).unwrap();
        assert_eq!(
            (&one(&mut ctx)["rating"], &one(&mut ctx)["color"]),
            (&json!(0), &json!(null))
        );
        assert!(
            run_json(
                &mut ctx,
                "update_tracks",
                json!({ "ids": ids, "rating": 6 })
            )
            .is_err()
        );

        // One bad ID: nothing changes.
        let bad = run_json(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [ids[0], 999], "genre": "House" }),
        );
        assert!(bad.is_err());
        let t = &run_json(&mut ctx, "get_track", json!({ "id": ids[0] })).unwrap()["track"];
        assert_eq!(t["genre"], "Techno");
    }

    #[test]
    fn a_steady_grid_follows_the_bpm_and_undo_puts_both_back() {
        let mut library = Library::open_in_memory().unwrap();
        let import = library.import("test", "lib").unwrap();
        let info = TrackInfo {
            path: "/m/a.mp3".into(),
            title: "a".into(),
            bpm: Some(150.0),
            duration_secs: Some(20.0),
            ..Default::default()
        };
        let id = import.upsert_track("a", &info, None).unwrap().id;
        let grid = tuneox_core::BeatGrid::steady(150.0, 500_000, 1, 20_000_000);
        import.set_beat_grid(id, &grid).unwrap();
        import.commit().unwrap();
        let mut ctx = Context::new(library, None);
        let downbeat = |ctx: &Context| {
            let g = ctx.library.beat_grid(id).unwrap().unwrap();
            let at = g
                .beats
                .iter()
                .find(|b| b.bar_position == 1)
                .unwrap()
                .time_us;
            (g.constant_bpm().unwrap(), at)
        };
        let before = downbeat(&ctx);
        run_json(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [id], "bpm": 135.0 }),
        )
        .unwrap();
        assert_eq!(downbeat(&ctx), (135.0, before.1));
        run_json(&mut ctx, "undo", json!({})).unwrap();
        assert_eq!(downbeat(&ctx), before);

        // A locked grid stays.
        run_json(
            &mut ctx,
            "set_analysis_lock",
            json!({ "ids": [id], "locked": true }),
        )
        .unwrap();
        run_json(
            &mut ctx,
            "update_tracks",
            json!({ "ids": [id], "bpm": 135.0 }),
        )
        .unwrap();
        assert_eq!(downbeat(&ctx), before);
    }
}
