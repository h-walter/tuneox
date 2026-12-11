//! Ableton Link (`link_enable`, `link_status`).

use schemars::JsonSchema;
use serde::Deserialize;
use tuneox_audio::{LINK_QUANTUM, LinkStatus};

use crate::{Command, Context, Effect, NoInput, Result};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkEnableInput {
    /// Join (true) or leave (false) the Link session.
    pub on: bool,
}

pub struct LinkEnable;

impl Command for LinkEnable {
    const NAME: &'static str = "link_enable";
    const DESCRIPTION: &'static str = "Joins (on: true) or leaves the Ableton Link session on the local network, like rekordbox's LINK. While joined, TuneOx's master tempo (the sync master deck) and the session tempo are one: another app changing it moves the master deck, and changing the master deck's tempo moves the session. The master deck's bars line up with the session's phase (quantum 4). Returns the Link status: peers, session tempo, beat and phase.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = LinkEnableInput;
    type Output = LinkStatus;

    fn run(ctx: &mut Context, input: LinkEnableInput) -> Result<LinkStatus> {
        Ok(ctx.engine()?.link_enable(input.on)?)
    }
}

pub struct LinkStatusCommand;

impl Command for LinkStatusCommand {
    const NAME: &'static str = "link_status";
    const DESCRIPTION: &'static str = "Whether Ableton Link is on, how many peers are in the session, the session tempo, beat and phase (quantum 4), and how far the master deck's bar is from the session's.";
    const EFFECT: Effect = Effect::Read;
    const PLAYER: bool = true;
    type Input = NoInput;
    type Output = LinkStatus;

    fn run(ctx: &mut Context, _: NoInput) -> Result<LinkStatus> {
        Ok(match ctx.running_engine() {
            Some(engine) => engine.link_status(),
            None => LinkStatus {
                enabled: false,
                peers: 0,
                tempo_bpm: None,
                beat: None,
                phase: None,
                quantum: LINK_QUANTUM,
                phase_error_beats: None,
            },
        })
    }
}
