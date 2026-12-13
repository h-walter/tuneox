//! Hot cue bank lists: named sets of up to 16 pads, each a spot (a cue or a
//! loop) in some track, that a deck's pads can call up (rekordbox's Hot Cue
//! Bank List).

use rusqlite::{OptionalExtension, params};
use tuneox_core::TrackId;

use crate::{Error, Library, Result};

/// Pads per bank, A–P.
pub const BANK_PADS: u8 = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct BankCue {
    /// 0 = A … 15 = P.
    pub slot: u8,
    pub track_id: TrackId,
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub color: Option<u8>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HotCueBank {
    pub id: i64,
    pub name: String,
    /// By slot.
    pub cues: Vec<BankCue>,
}

impl Library {
    pub fn create_hot_cue_bank(&self, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::InvalidEdit("a bank list needs a name".into()));
        }
        self.conn.execute(
            "INSERT INTO hot_cue_bank (name, position) VALUES (?1, (SELECT count(*) FROM hot_cue_bank))",
            [name],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn hot_cue_banks(&self) -> Result<Vec<HotCueBank>> {
        let mut banks: Vec<HotCueBank> = self
            .conn
            .prepare("SELECT id, name FROM hot_cue_bank ORDER BY position, id")?
            .query_map([], |r| {
                Ok(HotCueBank {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    cues: vec![],
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = self.conn.prepare(
            "SELECT slot, track_id, start_us, end_us, color, comment FROM hot_cue_bank_cue
             WHERE bank_id = ?1 ORDER BY slot",
        )?;
        for bank in &mut banks {
            bank.cues = stmt
                .query_map([bank.id], |r| {
                    Ok(BankCue {
                        slot: r.get(0)?,
                        track_id: r.get(1)?,
                        start_us: r.get(2)?,
                        end_us: r.get(3)?,
                        color: r.get(4)?,
                        comment: r.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(banks)
    }

    pub fn hot_cue_bank(&self, id: i64) -> Result<HotCueBank> {
        self.hot_cue_banks()?
            .into_iter()
            .find(|b| b.id == id)
            .ok_or_else(|| Error::InvalidEdit(format!("no hot cue bank list {id}")))
    }

    /// Puts `cue` on its slot (replacing what was there); with no slot, on
    /// the first free one. Returns the slot.
    pub fn set_hot_cue_bank_cue(
        &self,
        bank: i64,
        slot: Option<u8>,
        mut cue: BankCue,
    ) -> Result<u8> {
        let taken: Vec<u8> = self
            .hot_cue_bank(bank)?
            .cues
            .iter()
            .map(|c| c.slot)
            .collect();
        cue.slot = match slot {
            Some(s) if s < BANK_PADS => s,
            Some(s) => return Err(Error::InvalidEdit(format!("pad must be 0–15, not {s}"))),
            None => (0..BANK_PADS).find(|s| !taken.contains(s)).ok_or_else(|| {
                Error::InvalidEdit("all 16 pads of this bank list are taken".into())
            })?,
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO hot_cue_bank_cue (bank_id, slot, track_id, start_us, end_us, color, comment)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![bank, cue.slot, cue.track_id, cue.start_us, cue.end_us, cue.color, cue.comment],
        )?;
        Ok(cue.slot)
    }

    pub fn remove_hot_cue_bank_cue(&self, bank: i64, slot: u8) -> Result<()> {
        self.conn.execute(
            "DELETE FROM hot_cue_bank_cue WHERE bank_id = ?1 AND slot = ?2",
            params![bank, slot],
        )?;
        Ok(())
    }

    /// Writes a bank list imported from rekordbox (`source_id` is its
    /// `djmdHotCueBanklist.ID`): the one imported before is renamed and its
    /// pads replaced, else a new one is made. Pads past P are dropped.
    pub fn import_hot_cue_bank(
        &self,
        source_id: &str,
        name: &str,
        pads: &[BankCue],
    ) -> Result<i64> {
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM hot_cue_bank WHERE source_id = ?1",
                [source_id],
                |r| r.get(0),
            )
            .optional()?;
        let id = match existing {
            Some(id) => {
                self.conn.execute(
                    "UPDATE hot_cue_bank SET name = ?2 WHERE id = ?1",
                    params![id, name],
                )?;
                self.conn
                    .execute("DELETE FROM hot_cue_bank_cue WHERE bank_id = ?1", [id])?;
                id
            }
            None => {
                let id = self.create_hot_cue_bank(name)?;
                self.conn.execute(
                    "UPDATE hot_cue_bank SET source_id = ?2 WHERE id = ?1",
                    params![id, source_id],
                )?;
                id
            }
        };
        for pad in pads.iter().filter(|p| p.slot < BANK_PADS) {
            self.set_hot_cue_bank_cue(id, Some(pad.slot), pad.clone())?;
        }
        Ok(id)
    }

    pub fn delete_hot_cue_bank(&self, bank: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM hot_cue_bank WHERE id = ?1", [bank])?;
        Ok(())
    }
}

impl Library {
    /// Saves a sampler sequencer pattern (JSON) under `name`, replacing one
    /// of that name. Returns its id.
    pub fn save_sequencer_pattern(&self, name: &str, pattern: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::InvalidEdit("a pattern needs a name".into()));
        }
        Ok(self.conn.query_row(
            "INSERT INTO sequencer_pattern (name, pattern) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET pattern = excluded.pattern
             RETURNING id",
            params![name, pattern],
            |r| r.get(0),
        )?)
    }

    /// Saved sequencer patterns: id, name and pattern (JSON), by name.
    pub fn sequencer_patterns(&self) -> Result<Vec<(i64, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, pattern FROM sequencer_pattern ORDER BY name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_sequencer_pattern(&self, id: i64) -> Result<()> {
        match self
            .conn
            .execute("DELETE FROM sequencer_pattern WHERE id = ?1", [id])?
        {
            0 => Err(Error::InvalidEdit(format!("no sequencer pattern {id}"))),
            _ => Ok(()),
        }
    }
}
