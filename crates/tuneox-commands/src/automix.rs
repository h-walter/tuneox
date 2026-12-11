//! Automix commands: play a playlist through on the two decks.

use schemars::JsonSchema;
use serde::Deserialize;
use tuneox_audio::{AutomixSettings, AutomixState, MixLink};
use tuneox_core::PlaylistId;

use crate::{Command, Context, Effect, NoInput, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomixStartInput {
    pub playlist_id: PlaylistId,
    /// Start from this entry (1 = the first).
    #[serde(default)]
    pub from: Option<usize>,
    /// Crossfade length in seconds (default 8; 0 cuts).
    #[serde(default)]
    pub fade_secs: Option<f64>,
    /// Beat-sync each incoming track to the outgoing one (default on).
    #[serde(default)]
    pub sync: Option<bool>,
}

pub struct AutomixStart;

impl Command for AutomixStart {
    const NAME: &'static str = "automix_start";
    const DESCRIPTION: &'static str = "Automix: plays a playlist (from entry `from`) through on the two decks. The next track waits on the idle deck; `fade_secs` (default 8) before the playing one ends it starts, beat-synced if both have grids and `sync` is on, and the crossfader moves across. A deck already playing plays out first. Tracks whose files are missing are skipped. Stops after the last track or with automix_stop.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = AutomixStartInput;
    type Output = AutomixState;

    fn run(ctx: &mut Context, input: AutomixStartInput) -> Result<AutomixState> {
        ctx.flush_saves();
        let ids = ctx.library.playlist_tracks(input.playlist_id)?;
        let skip = input.from.unwrap_or(1).saturating_sub(1);
        let queue: Vec<_> = ids
            .into_iter()
            .skip(skip)
            .filter_map(|id| crate::decks::load_request(ctx, id).ok())
            .collect();
        let defaults = AutomixSettings::default();
        let settings = AutomixSettings {
            fade_secs: input
                .fade_secs
                .unwrap_or(defaults.fade_secs)
                .clamp(0.0, 60.0),
            sync: input.sync.unwrap_or(defaults.sync),
        };
        Ok(ctx.engine()?.automix_start(queue, settings)?)
    }
}

pub struct AutomixStop;

impl Command for AutomixStop {
    const NAME: &'static str = "automix_stop";
    const DESCRIPTION: &'static str = "Stops automix. The decks keep playing as they are.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = AutomixState;

    fn run(ctx: &mut Context, _: NoInput) -> Result<AutomixState> {
        Ok(ctx.engine()?.automix_stop())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomixSetInput {
    #[serde(default)]
    pub fade_secs: Option<f64>,
    #[serde(default)]
    pub sync: Option<bool>,
}

pub struct AutomixSet;

impl Command for AutomixSet {
    const NAME: &'static str = "automix_set";
    const DESCRIPTION: &'static str = "Changes automix's crossfade length (`fade_secs`, 0–60; 0 cuts) and beat `sync`, from the next transition. Left out, a setting doesn't change. With neither, returns automix's state.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = AutomixSetInput;
    type Output = AutomixState;

    fn run(ctx: &mut Context, input: AutomixSetInput) -> Result<AutomixState> {
        let engine = ctx.engine()?;
        let now = engine.automix().settings;
        Ok(engine.automix_set(AutomixSettings {
            fade_secs: input
                .fade_secs
                .map_or(now.fade_secs, |s| s.clamp(0.0, 60.0)),
            sync: input.sync.unwrap_or(now.sync),
        }))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MixPointLinkInput {
    /// The playing deck (1–4) and its mix-out point, microseconds into its track.
    #[serde(default)]
    pub from_deck: Option<u8>,
    #[serde(default)]
    pub out_us: Option<i64>,
    /// The deck to bring in (1–4) and its mix-in point.
    #[serde(default)]
    pub to_deck: Option<u8>,
    #[serde(default)]
    pub in_us: Option<i64>,
    /// Beat-sync `to_deck` to `from_deck` when it starts (default on).
    #[serde(default)]
    pub sync: Option<bool>,
    /// Disarm the link instead.
    #[serde(default)]
    pub clear: bool,
}

pub struct MixPointLink;

impl Command for MixPointLink {
    const NAME: &'static str = "player_mix_point_link";
    const DESCRIPTION: &'static str = "MIX POINT LINK: cues `to_deck` at its mix-in point `in_us`; when `from_deck` plays through its mix-out point `out_us`, `to_deck` starts from the mix-in point (beat-synced unless `sync` is false), so the two points meet. Mix points are best on beats. Fires once; `clear` disarms it. Returns automix's state, whose `link` is the armed link.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = MixPointLinkInput;
    type Output = AutomixState;

    fn run(ctx: &mut Context, input: MixPointLinkInput) -> Result<AutomixState> {
        let engine = ctx.engine()?;
        if input.clear {
            return Ok(engine.mix_point_link(None)?);
        }
        let link = MixLink {
            from_deck: need(input.from_deck, "from_deck")?,
            out_us: need(input.out_us, "out_us")?,
            to_deck: need(input.to_deck, "to_deck")?,
            in_us: need(input.in_us, "in_us")?.max(0),
            sync: input.sync.unwrap_or(true),
        };
        Ok(engine.mix_point_link(Some(link))?)
    }
}

fn need<T>(v: Option<T>, name: &str) -> Result<T> {
    v.ok_or_else(|| crate::Error::InvalidInput(format!("{name} is needed (or clear)")))
}
