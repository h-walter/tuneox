//! Hot cue bank lists (rekordbox's Hot Cue Bank List): named sets of up to
//! 16 pads, each a hot cue or memory cue taken from some track. Calling a
//! pad onto a deck loads its track there, parked on the cue.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_audio::DeckState;
use tuneox_core::TrackId;
use tuneox_library::{BankCue, HotCueBank};

use crate::decks::{DeckLoad, DeckLoadInput};
use crate::{Command, Context, Effect, Error, Result};

#[derive(Debug, Serialize, JsonSchema)]
pub struct BankPad {
    /// 0 = A … 15 = P.
    pub slot: u8,
    pub track_id: TrackId,
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub color: Option<u8>,
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct BankList {
    pub id: i64,
    pub name: String,
    pub pads: Vec<BankPad>,
}

impl From<HotCueBank> for BankList {
    fn from(b: HotCueBank) -> Self {
        BankList {
            id: b.id,
            name: b.name,
            pads: b
                .cues
                .into_iter()
                .map(|c| BankPad {
                    slot: c.slot,
                    track_id: c.track_id,
                    start_us: c.start_us,
                    end_us: c.end_us,
                    color: c.color,
                    comment: c.comment,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct BankListsOutput {
    pub lists: Vec<BankList>,
}

pub struct ListHotCueBankLists;

impl Command for ListHotCueBankLists {
    const NAME: &'static str = "list_hot_cue_bank_lists";
    const DESCRIPTION: &'static str = "The hot cue bank lists, each with its pads (slot 0 = A … 15 = P: a track and a spot in it).";
    const EFFECT: Effect = Effect::Read;
    type Input = crate::NoInput;
    type Output = BankListsOutput;

    fn run(ctx: &mut Context, _: crate::NoInput) -> Result<BankListsOutput> {
        Ok(BankListsOutput {
            lists: ctx
                .library
                .hot_cue_banks()?
                .into_iter()
                .map(Into::into)
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateHotCueBankListInput {
    pub name: String,
}

pub struct CreateHotCueBankList;

impl Command for CreateHotCueBankList {
    const NAME: &'static str = "create_hot_cue_bank_list";
    const DESCRIPTION: &'static str =
        "Creates an empty hot cue bank list (16 pads, A–P) and returns it.";
    const EFFECT: Effect = Effect::Edit;
    type Input = CreateHotCueBankListInput;
    type Output = BankList;

    fn run(ctx: &mut Context, input: CreateHotCueBankListInput) -> Result<BankList> {
        let id = ctx.library.create_hot_cue_bank(&input.name)?;
        Ok(ctx.library.hot_cue_bank(id)?.into())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddToHotCueBankListInput {
    pub list_id: i64,
    pub track_id: TrackId,
    /// The track's hot cue to take (0 = A … 15 = P)…
    #[serde(default)]
    pub hot_cue: Option<u8>,
    /// …or its memory cue/loop starting here.
    #[serde(default)]
    pub start_us: Option<i64>,
    /// The bank's pad to put it on (replacing what's there); the first free one by default.
    #[serde(default)]
    pub slot: Option<u8>,
}

pub struct AddToHotCueBankList;

impl Command for AddToHotCueBankList {
    const NAME: &'static str = "add_to_hot_cue_bank_list";
    const DESCRIPTION: &'static str = "Puts one of a track's cues (a hot cue by slot, or a memory cue/loop by start_us) on a pad of a hot cue bank list, with its colour and name; the first free pad unless `slot` says which. Returns the list.";
    const EFFECT: Effect = Effect::Edit;
    type Input = AddToHotCueBankListInput;
    type Output = BankList;

    fn run(ctx: &mut Context, input: AddToHotCueBankListInput) -> Result<BankList> {
        ctx.flush_saves();
        let cue = ctx
            .library
            .cues(input.track_id)?
            .into_iter()
            .find(|c| match (input.hot_cue, input.start_us) {
                (Some(slot), None) => c.hot_cue == Some(slot),
                (None, Some(t)) => c.hot_cue.is_none() && c.start_us == t,
                _ => false,
            })
            .ok_or_else(|| match (input.hot_cue, input.start_us) {
                (Some(_), Some(_)) | (None, None) => {
                    Error::InvalidInput("give hot_cue or start_us".into())
                }
                _ => Error::NotFound(format!("that cue on track {}", input.track_id)),
            })?;
        let pad = BankCue {
            slot: 0,
            track_id: input.track_id,
            start_us: cue.start_us,
            end_us: cue.end_us,
            color: cue.color,
            comment: cue.comment,
        };
        ctx.library
            .set_hot_cue_bank_cue(input.list_id, input.slot, pad)?;
        Ok(ctx.library.hot_cue_bank(input.list_id)?.into())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditHotCueBankListInput {
    pub list_id: i64,
    /// A pad to clear; without it the whole list is deleted.
    #[serde(default)]
    pub slot: Option<u8>,
}

pub struct RemoveFromHotCueBankList;

impl Command for RemoveFromHotCueBankList {
    const NAME: &'static str = "remove_from_hot_cue_bank_list";
    const DESCRIPTION: &'static str = "Clears one pad of a hot cue bank list (`slot`), or deletes the whole list (no slot). The tracks and their cues aren't touched.";
    const EFFECT: Effect = Effect::Edit;
    type Input = EditHotCueBankListInput;
    type Output = BankListsOutput;

    fn run(ctx: &mut Context, input: EditHotCueBankListInput) -> Result<BankListsOutput> {
        match input.slot {
            Some(slot) => ctx.library.remove_hot_cue_bank_cue(input.list_id, slot)?,
            None => ctx.library.delete_hot_cue_bank(input.list_id)?,
        }
        ListHotCueBankLists::run(ctx, crate::NoInput {})
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeckLoadHotCueBankInput {
    /// 1 or 2.
    pub deck: u8,
    pub list_id: i64,
    /// The bank's pad, 0 = A … 15 = P.
    pub slot: u8,
}

pub struct DeckLoadHotCueBank;

impl Command for DeckLoadHotCueBank {
    const NAME: &'static str = "deck_load_hot_cue_bank";
    const DESCRIPTION: &'static str = "Calls a hot cue bank list's pad onto a deck: loads the pad's track there and parks it, paused, on the pad's cue, ready to play from it. Waits (up to 10 s) for the track to load.";
    const EFFECT: Effect = Effect::Playback;
    const PLAYER: bool = true;
    type Input = DeckLoadHotCueBankInput;
    type Output = DeckState;

    fn run(ctx: &mut Context, input: DeckLoadHotCueBankInput) -> Result<DeckState> {
        let bank = ctx.library.hot_cue_bank(input.list_id)?;
        let pad = bank
            .cues
            .iter()
            .find(|c| c.slot == input.slot)
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "pad {} of \"{}\"",
                    (b'A' + input.slot.min(25)) as char,
                    bank.name
                ))
            })?;
        DeckLoad::run(
            ctx,
            DeckLoadInput {
                deck: input.deck,
                track_id: pad.track_id,
                auto_gain_db: None,
            },
        )?;
        let engine = ctx.engine()?.clone();
        engine.wait_until_loaded(input.deck, Duration::from_secs(10))?;
        Ok(engine.seek(input.deck, pad.start_us)?)
    }
}
