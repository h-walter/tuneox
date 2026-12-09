//! Library-wide undo. Each edit command runs under an SQLite session, which
//! records every row it changes as a changeset; the changeset goes in
//! `edit_log`. Undo applies its inverse and redo applies it again, so any
//! edit, from the window, the CLI or an agent over MCP, can be reversed.
//!
//! Undo goes newest first. If something outside the log (a deck edit, an
//! analysis) changed the same values since, the undo stops rather than
//! overwrite it.

use rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use rusqlite::hooks::Action;
use rusqlite::session::{ChangesetItem, ConflictAction, ConflictType, Session, invert_strm};
use rusqlite::{OptionalExtension, params};

use crate::{Error, Library, Result, now_ms};

/// Tables an edit can change. Not the search index: its triggers rebuild it.
const TRACKED: &[&str] = &[
    "track",
    "track_source",
    "cue",
    "beat_grid",
    "playlist",
    "playlist_tombstone",
    "playlist_track",
    "trash_entry",
    "analysis",
    "history",
    "history_entry",
];

/// How many edits are kept, and at most how many bytes of them: a big
/// import is tens of megabytes. The newest is always kept.
const KEPT: i64 = 100;
const KEPT_BYTES: i64 = 256 << 20;

/// One recorded edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub id: i64,
    /// The command that made it, e.g. `edit_tracks`.
    pub command: String,
    /// When, in ms since the Unix epoch.
    pub made_at: i64,
    /// How many rows it changed.
    pub rows: u32,
    /// Undone, and waiting to be redone.
    pub undone: bool,
}

/// Changes being recorded; see [`Library::record`].
pub struct Recording(Session<'static>);

impl Library {
    /// Starts recording changes made on this library's connection.
    ///
    /// # Safety
    /// The recording must be finished or dropped before this library is.
    pub unsafe fn record(&self) -> Result<Recording> {
        let mut session = Session::new(&self.conn)?;
        for table in TRACKED {
            session.attach(Some(*table))?;
        }
        // SAFETY: the session only holds the connection's handle; the caller
        // keeps the library alive until the recording ends.
        Ok(Recording(unsafe {
            std::mem::transmute::<Session<'_>, Session<'static>>(session)
        }))
    }

    /// Stores what `recording` saw as an edit by `command`, dropping any
    /// undone edits (they can't be redone after a new one). Returns it, or
    /// `None` if nothing changed.
    pub fn finish(&self, recording: Recording, command: &str) -> Result<Option<Edit>> {
        let mut session = recording.0;
        if session.is_empty() {
            return Ok(None);
        }
        let mut changes = Vec::new();
        session.changeset_strm(&mut changes)?;
        let mut rows = 0u32;
        {
            let set = session.changeset()?;
            let mut it = set.iter()?;
            while it.next()?.is_some() {
                rows += 1;
            }
        }
        drop(session);
        let made_at = now_ms();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM edit_log WHERE undone = 1", [])?;
        tx.execute(
            "INSERT INTO edit_log (command, made_at, rows, changes) VALUES (?1, ?2, ?3, ?4)",
            params![command, made_at, rows, changes],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "DELETE FROM edit_log WHERE id <= ?1 OR id IN (
                 SELECT id FROM (SELECT id, sum(length(changes)) OVER (ORDER BY id DESC) AS kept
                                 FROM edit_log)
                 WHERE kept > ?2 AND id <> ?3)",
            params![id - KEPT, KEPT_BYTES, id],
        )?;
        tx.commit()?;
        Ok(Some(Edit {
            id,
            command: command.to_string(),
            made_at,
            rows,
            undone: false,
        }))
    }

    /// Recorded edits, newest first.
    pub fn edits(&self, limit: u32) -> Result<Vec<Edit>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, command, made_at, rows, undone FROM edit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| {
            Ok(Edit {
                id: r.get(0)?,
                command: r.get(1)?,
                made_at: r.get(2)?,
                rows: r.get(3)?,
                undone: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Undoes the newest edit that isn't undone (it must be `id`, if given).
    /// Returns it, or `None` if there's nothing to undo.
    pub fn undo(&self, id: Option<i64>) -> Result<Option<Edit>> {
        self.step(id, true)
    }

    /// Redoes the oldest undone edit (it must be `id`, if given).
    pub fn redo(&self, id: Option<i64>) -> Result<Option<Edit>> {
        self.step(id, false)
    }

    fn step(&self, id: Option<i64>, undo: bool) -> Result<Option<Edit>> {
        let next = if undo {
            "SELECT id, command, made_at, rows, changes FROM edit_log WHERE undone = 0 ORDER BY id DESC LIMIT 1"
        } else {
            "SELECT id, command, made_at, rows, changes FROM edit_log WHERE undone = 1 ORDER BY id LIMIT 1"
        };
        let Some((edit, changes)) = self
            .conn
            .query_row(next, [], |r| {
                Ok((
                    Edit {
                        id: r.get(0)?,
                        command: r.get(1)?,
                        made_at: r.get(2)?,
                        rows: r.get(3)?,
                        undone: undo,
                    },
                    r.get::<_, Vec<u8>>(4)?,
                ))
            })
            .optional()?
        else {
            return Ok(None);
        };
        let verb = if undo { "undo" } else { "redo" };
        if id.is_some_and(|id| id != edit.id) {
            return Err(Error::InvalidEdit(format!(
                "can't {verb} that edit yet: {} {} first",
                if undo { "undo" } else { "redo" },
                edit.command
            )));
        }
        let changes = if undo {
            let mut inverse = Vec::new();
            invert_strm(&mut changes.as_slice(), &mut inverse)?;
            inverse
        } else {
            changes
        };
        let tx = self.conn.unchecked_transaction()?;
        let applied = tx.apply_strm(
            &mut changes.as_slice(),
            None::<fn(&str) -> bool>,
            |conflict, item: ChangesetItem| {
                // A row to delete that's already gone went with its parent
                // (ON DELETE CASCADE): skip it. Any other conflict means the
                // library changed since, and stops the whole step.
                let gone = conflict == ConflictType::SQLITE_CHANGESET_NOTFOUND
                    && item.op().is_ok_and(|op| op.code() == Action::SQLITE_DELETE);
                if gone {
                    ConflictAction::SQLITE_CHANGESET_OMIT
                } else {
                    ConflictAction::SQLITE_CHANGESET_ABORT
                }
            },
        );
        if applied.is_err() {
            return Err(Error::InvalidEdit(format!(
                "can't {verb} {}: the library changed since in the same places",
                edit.command
            )));
        }
        tx.execute(
            "UPDATE edit_log SET undone = ?2 WHERE id = ?1",
            params![edit.id, undo],
        )?;
        tx.commit()?;
        Ok(Some(edit))
    }
}
