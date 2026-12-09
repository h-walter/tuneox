//! Change sets: edits staged for review. Each is a list of commands with
//! their JSON input, kept until it's applied or discarded (the commands
//! crate runs them). Previews run them on a copy of the library and
//! describe the rows they'd change.

use std::path::Path;

use rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use rusqlite::hooks::Action;
use rusqlite::session::ChangesetIter;
use rusqlite::types::ValueRef;
use rusqlite::{OptionalExtension, params};

use crate::{Error, Library, Recording, Result, now_ms};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSet {
    pub id: i64,
    pub title: String,
    pub created_at: i64,
    /// `staged`, `applied`, `discarded` or `failed`.
    pub status: String,
    /// The edit applying it made, for undo.
    pub edit_id: Option<i64>,
    /// Why applying it failed.
    pub error: Option<String>,
    pub steps: Vec<StagedStep>,
}

/// One step of a change set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedStep {
    pub command: String,
    /// JSON.
    pub input: String,
    /// What the agent wants the reviewer to know, e.g. the image's source.
    pub note: Option<String>,
    /// The agent isn't sure: the reviewer should look closely.
    pub unsure: bool,
}

/// One row an edit changes.
#[derive(Debug, Clone, PartialEq)]
pub struct RowChange {
    pub table: String,
    /// `insert`, `update` or `delete`.
    pub op: &'static str,
    /// The row's primary key values, as text.
    pub key: Vec<String>,
    /// Changed columns (all of them for an insert or delete): name, value
    /// before, value after. Blobs are shown as their size.
    pub columns: Vec<(String, Option<String>, Option<String>)>,
}

fn text(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(r) => Some(r.to_string()),
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Some(format!("[{} bytes]", b.len())),
    }
}

impl Recording {
    /// Ends the recording, returning what it saw as a changeset, without
    /// storing it as an edit (for previews).
    pub fn into_changes(self) -> Result<Vec<u8>> {
        let mut session = self.0;
        let mut changes = Vec::new();
        session.changeset_strm(&mut changes)?;
        Ok(changes)
    }
}

impl Library {
    /// A copy of this library at `path`, to try edits on.
    pub fn copy_to(&self, path: &Path) -> Result<Library> {
        let target = path
            .to_str()
            .ok_or_else(|| Error::InvalidEdit("the copy's path isn't UTF-8".into()))?;
        self.conn.execute("VACUUM INTO ?1", [target])?;
        Library::open(path)
    }

    /// The rows a changeset changes, at most `limit` of them, and how many
    /// there are in all.
    pub fn describe(&self, changes: &[u8], limit: usize) -> Result<(Vec<RowChange>, usize)> {
        let mut columns: std::collections::HashMap<String, Vec<String>> = Default::default();
        let mut rows = Vec::new();
        let mut total = 0;
        let mut input: &[u8] = changes;
        let input: &mut dyn std::io::Read = &mut input;
        let mut it = ChangesetIter::start_strm(&input)?;
        while let Some(item) = it.next()? {
            total += 1;
            if rows.len() >= limit {
                continue;
            }
            let op = item.op()?;
            let table = op.table_name().to_string();
            if !columns.contains_key(&table) {
                let mut stmt = self
                    .conn
                    .prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
                let names = stmt
                    .query_map([], |r| r.get::<_, String>(1))?
                    .collect::<rusqlite::Result<_>>()?;
                columns.insert(table.clone(), names);
            }
            let names = &columns[&table];
            let code = op.code();
            let pk = item.pk()?;
            let mut row = RowChange {
                op: match code {
                    Action::SQLITE_INSERT => "insert",
                    Action::SQLITE_DELETE => "delete",
                    _ => "update",
                },
                table,
                key: Vec::new(),
                columns: Vec::new(),
            };
            for (i, name) in names.iter().enumerate() {
                let old = if code == Action::SQLITE_INSERT {
                    None
                } else {
                    item.old_value(i).ok().and_then(text)
                };
                let new = if code == Action::SQLITE_DELETE {
                    None
                } else {
                    item.new_value(i).ok().and_then(text)
                };
                if pk.get(i).is_some_and(|&k| k != 0) {
                    row.key
                        .push(old.clone().or(new.clone()).unwrap_or_default());
                }
                // An update has new values only for the columns it changed.
                let changed = code != Action::SQLITE_UPDATE || item.new_value(i).is_ok();
                if changed {
                    row.columns.push((name.clone(), old, new));
                }
            }
            rows.push(row);
        }
        Ok((rows, total))
    }

    /// Stages a change set; returns its id.
    pub fn stage_change_set(&self, title: &str, steps: &[StagedStep]) -> Result<i64> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO change_set (title, created_at, status) VALUES (?1, ?2, 'staged')",
            params![title, now_ms()],
        )?;
        let id = tx.last_insert_rowid();
        for (position, s) in steps.iter().enumerate() {
            tx.execute(
                "INSERT INTO change_set_step (change_set_id, position, command, input, note, unsure)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, position, s.command, s.input, s.note, s.unsure],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn change_set(&self, id: i64) -> Result<Option<ChangeSet>> {
        let Some(mut set) = self
            .conn
            .query_row(
                "SELECT id, title, created_at, status, edit_id, error FROM change_set WHERE id = ?1",
                [id],
                |r| {
                    Ok(ChangeSet {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        created_at: r.get(2)?,
                        status: r.get(3)?,
                        edit_id: r.get(4)?,
                        error: r.get(5)?,
                        steps: Vec::new(),
                    })
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare(
            "SELECT command, input, note, unsure FROM change_set_step
             WHERE change_set_id = ?1 ORDER BY position",
        )?;
        set.steps = stmt
            .query_map([id], |r| {
                Ok(StagedStep {
                    command: r.get(0)?,
                    input: r.get(1)?,
                    note: r.get(2)?,
                    unsure: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(set))
    }

    /// Change sets, newest first.
    pub fn change_sets(&self, limit: u32) -> Result<Vec<ChangeSet>> {
        let ids: Vec<i64> = self
            .conn
            .prepare("SELECT id FROM change_set ORDER BY id DESC LIMIT ?1")?
            .query_map([limit], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.into_iter()
            .filter_map(|id| self.change_set(id).transpose())
            .collect()
    }

    /// Records how a change set ended.
    pub fn close_change_set(
        &self,
        id: i64,
        status: &str,
        edit_id: Option<i64>,
        error: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE change_set SET status = ?2, edit_id = ?3, error = ?4 WHERE id = ?1",
            params![id, status, edit_id, error],
        )?;
        Ok(())
    }
}
