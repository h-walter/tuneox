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
    "track_issue_dismissed",
    "my_tag",
    "my_tag_tombstone",
    "track_my_tag",
    "track_phrase",
    "stem_cue",
    "tag_list",
    "track_edit",
    "censor",
];

/// How many edits are kept, and at most how many bytes of them: a big
/// import is tens of megabytes. The newest is always kept.
const KEPT: i64 = 100;
const KEPT_BYTES: i64 = 256 << 20;

/// Edits TuneOx makes by itself (a stick plugged in, a watched folder).
/// They don't stand in the way of undoing an older edit by id.
pub const BACKGROUND: &[&str] = &[
    "import_usb_changes",
    "import_usb_history",
    "scan_watch_folders",
];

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
    /// How many audio files it wrote tags into.
    pub files: u32,
    /// Undone, and waiting to be redone.
    pub undone: bool,
}

/// Tags written into one audio file by an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWrite {
    pub track_id: tuneox_core::TrackId,
    pub path: String,
    /// JSON object: the tag values replaced (null where there was none).
    pub before: String,
    /// JSON object: the values written.
    pub after: String,
}

/// Changes being recorded; see [`Library::record`].
pub struct Recording(pub(crate) Session<'static>);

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
        self.store(recording, command, true)
    }

    /// [`finish`](Self::finish) for an edit made beside the command running
    /// on another connection (a deck's save): the file writes waiting for
    /// their edit are that command's, and are left to it.
    pub fn finish_beside(&self, recording: Recording, command: &str) -> Result<Option<Edit>> {
        self.store(recording, command, false)
    }

    fn store(&self, recording: Recording, command: &str, take_files: bool) -> Result<Option<Edit>> {
        let mut session = recording.0;
        let files: u32 = if take_files {
            self.conn.query_row(
                "SELECT count(*) FROM file_write WHERE edit_id IS NULL",
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };
        if session.is_empty() && files == 0 {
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
        // Rows changed and put back, e.g. files that turned out unreadable.
        if rows == 0 && files == 0 {
            return Ok(None);
        }
        let made_at = now_ms();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM edit_log WHERE undone = 1", [])?;
        // Before the insert: the new edit may reuse an undone edit's id, and
        // must not adopt its file writes.
        tx.execute(
            "DELETE FROM file_write WHERE edit_id NOT IN (SELECT id FROM edit_log)",
            [],
        )?;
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
        if take_files {
            tx.execute(
                "UPDATE file_write SET edit_id = ?1 WHERE edit_id IS NULL",
                [id],
            )?;
        }
        tx.execute(
            "DELETE FROM file_write WHERE edit_id NOT IN (SELECT id FROM edit_log)",
            [],
        )?;
        tx.commit()?;
        Ok(Some(Edit {
            id,
            command: command.to_string(),
            made_at,
            rows,
            files,
            undone: false,
        }))
    }

    /// Notes that tags were written into `path`, replacing `before` with
    /// `after` (JSON), as part of the edit being recorded.
    pub fn note_file_write(
        &self,
        track_id: tuneox_core::TrackId,
        path: &str,
        before: &str,
        after: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO file_write (track_id, path, before, after) VALUES (?1, ?2, ?3, ?4)",
            params![track_id, path, before, after],
        )?;
        Ok(())
    }

    /// The files edit `edit_id` wrote tags into, in the order it wrote them.
    pub fn file_writes(&self, edit_id: i64) -> Result<Vec<FileWrite>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id, path, before, after FROM file_write WHERE edit_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([edit_id], |r| {
            Ok(FileWrite {
                track_id: r.get(0)?,
                path: r.get(1)?,
                before: r.get(2)?,
                after: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Recorded edits, newest first.
    pub fn edits(&self, limit: u32) -> Result<Vec<Edit>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, command, made_at, rows, undone,
                    (SELECT count(*) FROM file_write WHERE edit_id = edit_log.id)
             FROM edit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| {
            Ok(Edit {
                id: r.get(0)?,
                command: r.get(1)?,
                made_at: r.get(2)?,
                rows: r.get(3)?,
                undone: r.get(4)?,
                files: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Undoes the newest edit that isn't undone (it must be `id`, if given,
    /// with nothing newer but [`BACKGROUND`] edits).
    /// Returns it, or `None` if there's nothing to undo.
    pub fn undo(&self, id: Option<i64>) -> Result<Option<Edit>> {
        self.step(id, true)
    }

    /// Redoes the oldest undone edit (it must be `id`, if given).
    pub fn redo(&self, id: Option<i64>) -> Result<Option<Edit>> {
        self.step(id, false)
    }

    fn step(&self, id: Option<i64>, undo: bool) -> Result<Option<Edit>> {
        const COLUMNS: &str = "SELECT id, command, made_at, rows, changes, (SELECT count(*) FROM file_write WHERE edit_id = edit_log.id) FROM edit_log";
        let background = BACKGROUND
            .iter()
            .map(|c| format!("'{c}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let next = if undo {
            format!(
                "{COLUMNS} WHERE undone = 0 AND (?1 IS NULL OR id = ?1 OR command NOT IN ({background})) ORDER BY id DESC LIMIT 1"
            )
        } else {
            format!("{COLUMNS} WHERE undone = 1 AND (?1 IS NULL OR 1) ORDER BY id LIMIT 1")
        };
        let Some((edit, changes)) = self
            .conn
            .query_row(&next, [id], |r| {
                Ok((
                    Edit {
                        id: r.get(0)?,
                        command: r.get(1)?,
                        made_at: r.get(2)?,
                        rows: r.get(3)?,
                        files: r.get(5)?,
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
        let stamps = self.stamp_columns()?;
        let tx = self.conn.unchecked_transaction()?;
        let applied = tx.apply_strm(
            &mut changes.as_slice(),
            None::<fn(&str) -> bool>,
            move |conflict, item: ChangesetItem| {
                // A row to delete that's already gone went with its parent
                // (ON DELETE CASCADE): skip it. One analysis has since filled
                // in still goes, and so does a change whose only difference
                // is when the row was last touched. Any other conflict means
                // the library changed since, and stops the whole step.
                let gone = conflict == ConflictType::SQLITE_CHANGESET_NOTFOUND
                    && item.op().is_ok_and(|op| op.code() == Action::SQLITE_DELETE);
                if gone {
                    ConflictAction::SQLITE_CHANGESET_OMIT
                } else if conflict == ConflictType::SQLITE_CHANGESET_DATA
                    && harmless(&item, &stamps)
                {
                    ConflictAction::SQLITE_CHANGESET_REPLACE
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

    /// Each tracked table's `updated_at` column, by position.
    fn stamp_columns(&self) -> Result<Vec<(&'static str, usize)>> {
        let mut out = Vec::new();
        for table in TRACKED {
            let at: Option<usize> = self
                .conn
                .query_row(
                    "SELECT cid FROM pragma_table_info(?1) WHERE name = 'updated_at'",
                    [table],
                    |r| r.get(0),
                )
                .optional()?;
            out.extend(at.map(|at| (*table, at)));
        }
        Ok(out)
    }
}

/// Whether a row that isn't as the edit left it can still be stepped: an
/// added track (or its analysis) being taken out again, or an update where
/// only `updated_at` moved.
fn harmless(item: &ChangesetItem, stamps: &[(&str, usize)]) -> bool {
    let Ok(op) = item.op() else { return false };
    match op.code() {
        Action::SQLITE_DELETE => {
            ["track", "beat_grid", "analysis", "track_phrase"].contains(&op.table_name())
        }
        Action::SQLITE_UPDATE => (0..op.number_of_columns() as usize).all(|col| {
            stamps.contains(&(op.table_name(), col))
                || match (item.old_value(col), item.conflict(col)) {
                    (Ok(old), Ok(now)) => old == now,
                    // Not a column the edit changed.
                    (Err(_), _) => true,
                    _ => false,
                }
        }),
        _ => false,
    }
}
