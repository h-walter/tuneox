//! Automix commands: play a playlist through on the two decks.

use schemars::JsonSchema;
use serde::Deserialize;
use tuneox_audio::{AutomixSettings, AutomixState, LoadRequest, MixLink, MixMarks, Transition};
use tuneox_core::{PlaylistId, TrackId, WaveformResolution, WaveformStyle};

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
    /// Where transitions start: "end" (default), "outro" or "cue_out".
    #[serde(default)]
    pub transition: Option<Transition>,
    /// Leave out silence at each track's start and end (default on).
    #[serde(default)]
    pub skip_silence: Option<bool>,
    /// Ease each track back to its own tempo after a synced transition (default on).
    #[serde(default)]
    pub tempo_return: Option<bool>,
}

pub struct AutomixStart;

impl Command for AutomixStart {
    const NAME: &'static str = "automix_start";
    const DESCRIPTION: &'static str = "Automix: plays a playlist (from entry `from`) through on the two decks. The next track waits on the idle deck; `fade_secs` (default 8) before the playing one ends it starts, beat-synced if both have grids and `sync` is on, and the crossfader moves across. `transition` \"outro\" starts it at the playing track's Outro phrase, \"cue_out\" at its last memory cue (each falling back to the end). `skip_silence` (default on) starts each track at its first sound and counts its end from its last sound; `tempo_return` (default on) eases each track back to its own tempo over 16 s after a synced transition. A deck already playing plays out first. Tracks whose files are missing are skipped. Stops after the last track or with automix_stop.";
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
            .filter_map(|id| {
                let request = crate::decks::load_request(ctx, id).ok()?;
                let marks = marks(ctx, id, &request);
                Some((request, marks))
            })
            .collect();
        let defaults = AutomixSettings::default();
        let settings = AutomixSettings {
            fade_secs: input
                .fade_secs
                .unwrap_or(defaults.fade_secs)
                .clamp(0.0, 60.0),
            sync: input.sync.unwrap_or(defaults.sync),
            transition: input.transition.unwrap_or(defaults.transition),
            skip_silence: input.skip_silence.unwrap_or(defaults.skip_silence),
            tempo_return: input.tempo_return.unwrap_or(defaults.tempo_return),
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
    #[serde(default)]
    pub transition: Option<Transition>,
    #[serde(default)]
    pub skip_silence: Option<bool>,
    #[serde(default)]
    pub tempo_return: Option<bool>,
}

pub struct AutomixSet;

impl Command for AutomixSet {
    const NAME: &'static str = "automix_set";
    const DESCRIPTION: &'static str = "Changes automix's crossfade length (`fade_secs`, 0–60; 0 cuts), beat `sync`, `transition` (end, outro, cue_out), `skip_silence` and `tempo_return` (see automix_start), from the next transition. Left out, a setting doesn't change. With neither, returns automix's state.";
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
            transition: input.transition.unwrap_or(now.transition),
            skip_silence: input.skip_silence.unwrap_or(now.skip_silence),
            tempo_return: input.tempo_return.unwrap_or(now.tempo_return),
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

/// Where automix can mix in a track: its first and last sound (from its
/// blue detail waveform), its Outro phrase and its last memory cue. Any it
/// can't find stays unknown.
fn marks(ctx: &Context, id: TrackId, request: &LoadRequest) -> MixMarks {
    let (start_us, end_us) = crate::waveform::load_waveform(
        &ctx.library,
        id,
        WaveformStyle::Blue,
        WaveformResolution::Detail,
    )
    .ok()
    .and_then(|w| sound_bounds(&w))
    .unzip();
    let outro_us = crate::waveform::phrases_of(
        &ctx.library,
        crate::waveform::GetPhrasesInput { track_id: id },
    )
    .ok()
    .and_then(|p| {
        let outro = p
            .phrases
            .iter()
            .rev()
            .find(|p| p.label.starts_with("Outro"))?;
        let beats = &request.beat_grid.as_ref()?.beats;
        Some(beats.get(usize::from(outro.beat).checked_sub(1)?)?.time_us)
    });
    let cue_out_us = request
        .cues
        .iter()
        .filter(|c| c.hot_cue.is_none() && !c.is_loop())
        .map(|c| c.start_us)
        .max();
    MixMarks {
        start_us,
        end_us,
        outro_us,
        cue_out_us,
    }
}

/// The first and last column louder than 1/32 of the loudest, in µs.
/// Measured on real tracks: their tails run up to ~10 s of silence, and
/// this keeps a quiet intro that a 1/16 threshold cut.
fn sound_bounds(w: &tuneox_core::Waveform) -> Option<(i64, i64)> {
    let rate = w.columns_per_second.filter(|r| *r > 0.0)?;
    let heights: Vec<u8> = w.iter_columns().map(|c| c[0]).collect();
    let floor = *heights.iter().max()? as f64 / 32.0;
    let first = heights.iter().position(|&h| h as f64 > floor)?;
    let last = heights.iter().rposition(|&h| h as f64 > floor)?;
    let us = |i: usize| (i as f64 / rate * 1e6) as i64;
    Some((us(first), us(last + 1)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sound_starts_and_ends_where_the_waveform_rises_above_the_floor() {
        // 10 columns a second: 0.3 s of silence, sound, then 0.5 s of near-silence.
        let mut data = Vec::new();
        for h in [0, 0, 0, 200, 255, 180, 100, 3, 2, 0, 0, 0] {
            data.extend([h, 0]);
        }
        let w =
            tuneox_core::Waveform::new(tuneox_core::WaveformStyle::Blue, Some(10.0), data).unwrap();
        assert_eq!(super::sound_bounds(&w), Some((300_000, 700_000)));
    }
}
