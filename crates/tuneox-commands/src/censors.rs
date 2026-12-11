//! Censor regions (rekordbox's Active Censor): stretches of a track that the
//! decks play backwards or mute while the track runs on underneath, so
//! playback comes out of a region where it would have been.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::{CensorState, DeckState};
use tuneox_core::TrackId;
use tuneox_library::Library;

use crate::decks::DeckSwitchInput;
use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CensorMode {
    /// Played backwards (rekordbox's default).
    #[default]
    Reverse,
    /// Silent.
    Mute,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CensorRegion {
    pub id: i64,
    pub start_us: i64,
    pub end_us: i64,
    pub mode: CensorMode,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CensorsOutput {
    pub track_id: TrackId,
    /// In order.
    pub censors: Vec<CensorRegion>,
}

fn censors(library: &Library, track: TrackId) -> Result<CensorsOutput> {
    Ok(CensorsOutput {
        track_id: track,
        censors: library
            .censors(track)?
            .into_iter()
            .map(|c| CensorRegion {
                id: c.id,
                start_us: c.start_us,
                end_us: c.end_us,
                mode: if c.reverse {
                    CensorMode::Reverse
                } else {
                    CensorMode::Mute
                },
            })
            .collect(),
    })
}

/// A track's regions as the decks take them.
pub(crate) fn deck_censors(library: &Library, track: TrackId) -> Result<Vec<CensorState>> {
    Ok(library
        .censors(track)?
        .into_iter()
        .map(|c| CensorState {
            start_us: c.start_us,
            end_us: c.end_us,
            reverse: c.reverse,
        })
        .collect())
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackCensorsInput {
    pub track_id: TrackId,
}

pub struct ListCensors;

impl Command for ListCensors {
    const NAME: &'static str = "list_censors";
    const DESCRIPTION: &'static str = "A track's censor regions (rekordbox's Active Censor), in order: each a range played backwards (reverse) or silenced (mute) on the decks.";
    const EFFECT: Effect = Effect::Read;
    type Input = TrackCensorsInput;
    type Output = CensorsOutput;

    fn run(ctx: &mut Context, input: TrackCensorsInput) -> Result<CensorsOutput> {
        censors(&ctx.library, input.track_id)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddCensorInput {
    pub track_id: TrackId,
    pub start_us: i64,
    pub end_us: i64,
    /// reverse (default) or mute.
    #[serde(default)]
    pub mode: CensorMode,
}

pub struct AddCensor;

impl Command for AddCensor {
    const NAME: &'static str = "add_censor";
    const DESCRIPTION: &'static str = "Adds a censor region to a track (rekordbox's Active Censor): from start_us to end_us the decks play the track backwards (mode reverse, the default) or silence it (mute), while the track runs on underneath so playback comes out where it would have been. Regions may not overlap. Decks holding the track pick it up at once. Returns the track's regions.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddCensorInput;
    type Output = CensorsOutput;

    fn run(ctx: &mut Context, input: AddCensorInput) -> Result<CensorsOutput> {
        ctx.library.add_censor(
            input.track_id,
            input.start_us,
            input.end_us,
            input.mode == CensorMode::Reverse,
        )?;
        censors(&ctx.library, input.track_id)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveCensorInput {
    pub track_id: TrackId,
    /// The region's `id` from list_censors.
    pub id: i64,
}

pub struct RemoveCensor;

impl Command for RemoveCensor {
    const NAME: &'static str = "remove_censor";
    const DESCRIPTION: &'static str =
        "Removes one of a track's censor regions by its id. Returns the regions left.";
    const EFFECT: Effect = Effect::Edit;
    type Input = RemoveCensorInput;
    type Output = CensorsOutput;

    fn run(ctx: &mut Context, input: RemoveCensorInput) -> Result<CensorsOutput> {
        if !ctx
            .library
            .censors(input.track_id)?
            .iter()
            .any(|c| c.id == input.id)
        {
            return Err(Error::NotFound(format!(
                "censor region {} on track {}",
                input.id, input.track_id
            )));
        }
        ctx.library.remove_censor(input.id)?;
        censors(&ctx.library, input.track_id)
    }
}

pub struct DeckCensor;

impl Command for DeckCensor {
    const NAME: &'static str = "deck_censor";
    const DESCRIPTION: &'static str = "Censoring on (the default) or off for one deck: off, the deck plays its track's censor regions as they are.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckSwitchInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckSwitchInput) -> Result<DeckState> {
        let deck = input.deck;
        if !(1..=4).contains(&deck) {
            return Err(Error::InvalidInput(format!("deck must be 1–4, not {deck}")));
        }
        Ok(ctx.engine()?.set_censor(deck, input.on)?)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;
    use tuneox_audio::Engine;

    use crate::{Context, run_json};

    #[test]
    fn censor_regions_are_stored_and_reach_the_deck() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.wav");
        crate::add_files::tests::write_wav(&file);
        let library = tuneox_library::Library::open_in_memory().unwrap();
        let mut ctx = Context::new(library, None).with_engine(Engine::offline(48_000));
        let added = run_json(
            &mut ctx,
            "add_files",
            json!({ "paths": [file.display().to_string()] }),
        )
        .unwrap();
        let track = added["added"][0].as_i64().unwrap();
        run_json(
            &mut ctx,
            "deck_load",
            json!({ "deck": 1, "track_id": track }),
        )
        .unwrap();
        ctx.running_engine()
            .unwrap()
            .wait_until_loaded(1, Duration::from_secs(5))
            .unwrap();

        let out = run_json(
            &mut ctx,
            "add_censor",
            json!({ "track_id": track, "start_us": 200_000, "end_us": 500_000, "mode": "mute" }),
        )
        .unwrap();
        assert_eq!(out["censors"][0]["mode"], "mute");
        let id = out["censors"][0]["id"].as_i64().unwrap();
        // Overlaps are refused.
        assert!(
            run_json(
                &mut ctx,
                "add_censor",
                json!({ "track_id": track, "start_us": 300_000, "end_us": 600_000 }),
            )
            .is_err()
        );
        // The loaded deck shows it at once.
        let deck = run_json(&mut ctx, "player_status", json!({})).unwrap();
        assert_eq!(deck["decks"][0]["censors"][0]["start_us"], 200_000);
        assert_eq!(deck["decks"][0]["censors"][0]["reverse"], false);

        let off = run_json(&mut ctx, "deck_censor", json!({ "deck": 1, "on": false })).unwrap();
        assert_eq!(off["censor_off"], true);

        let out = run_json(
            &mut ctx,
            "remove_censor",
            json!({ "track_id": track, "id": id }),
        )
        .unwrap();
        assert!(out["censors"].as_array().unwrap().is_empty());
        let deck = run_json(&mut ctx, "player_status", json!({})).unwrap();
        assert!(deck["decks"][0]["censors"].as_array().unwrap().is_empty());
        // Undo brings it back, on the deck too.
        run_json(&mut ctx, "undo", json!({})).unwrap();
        let deck = run_json(&mut ctx, "player_status", json!({})).unwrap();
        assert_eq!(deck["decks"][0]["censors"][0]["end_us"], 500_000);
    }
}
