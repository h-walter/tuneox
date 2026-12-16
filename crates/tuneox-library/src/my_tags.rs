//! My Tags: rekordbox's tag columns (Genre, Components, Situation, ...) and
//! the tags in each, with the tracks each tag is on. They come in with a
//! rekordbox import and can be edited here; an imported column or tag
//! edited in TuneOx is kept as TuneOx has it by re-imports, and one deleted
//! here leaves a tombstone so re-imports don't bring it back.

use rusqlite::{OptionalExtension, Transaction, params};
use tuneox_core::TrackId;

use crate::{Error, IN_COLLECTION, Import, Library, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct MyTag {
    pub id: i64,
    /// The column a tag is in; `None` for a column.
    pub parent_id: Option<i64>,
    pub name: String,
    /// Order within its column (or among columns).
    pub position: u32,
    /// Collection tracks with this tag.
    pub tracks: u32,
}

/// What a re-import did with a column or tag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MyTagUpsert {
    Written(i64),
    /// Edited in TuneOx: left as it is, tracks too.
    Kept(i64),
}

impl Library {
    /// Every column and tag: columns first, then tags, each in order.
    pub fn my_tags(&self) -> Result<Vec<MyTag>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.id, m.parent_id, m.name, m.position,
                (SELECT count(*) FROM track_my_tag x JOIN track ON track.id = x.track_id
                 WHERE x.my_tag_id = m.id AND {IN_COLLECTION})
             FROM my_tag m ORDER BY m.parent_id IS NOT NULL, m.parent_id, m.position, m.id"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(MyTag {
                id: r.get(0)?,
                parent_id: r.get(1)?,
                name: r.get(2)?,
                position: r.get(3)?,
                tracks: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Collection tracks with this tag, oldest tagged first.
    /// Tracks sharing a My Tag with `track`.
    pub fn sharing_my_tag(&self, track: TrackId) -> Result<Vec<TrackId>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT b.track_id FROM track_my_tag a
             JOIN track_my_tag b ON b.my_tag_id = a.my_tag_id
             WHERE a.track_id = ?1 AND b.track_id != ?1",
        )?;
        let rows = stmt.query_map([track], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn my_tag_tracks(&self, tag: i64) -> Result<Vec<TrackId>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT track.id FROM track_my_tag x JOIN track ON track.id = x.track_id
             WHERE x.my_tag_id = ?1 AND {IN_COLLECTION} ORDER BY x.rowid"
        ))?;
        let rows = stmt.query_map([tag], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds a column (`column` `None`) or a tag at the end of a column.
    pub fn create_my_tag(&self, column: Option<i64>, name: &str) -> Result<i64> {
        let name = check_name(name)?;
        let tx = self.conn.unchecked_transaction()?;
        if let Some(c) = column {
            check_column(&tx, c)?;
        }
        check_unique(&tx, column, name, None)?;
        tx.execute(
            "INSERT INTO my_tag (parent_id, position, name, edited)
             VALUES (?1, (SELECT coalesce(max(position) + 1, 0) FROM my_tag WHERE parent_id IS ?1), ?2, 1)",
            params![column, name],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    pub fn rename_my_tag(&self, id: i64, name: &str) -> Result<()> {
        let name = check_name(name)?;
        let tx = self.conn.unchecked_transaction()?;
        let parent = parent_of(&tx, id)?;
        check_unique(&tx, parent, name, Some(id))?;
        tx.execute(
            "UPDATE my_tag SET name = ?2, edited = 1 WHERE id = ?1",
            params![id, name],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Moves a column among the columns, or a tag to `position` in `column`
    /// (its own column when `None`). `position` counts from 0; past the end
    /// means last.
    pub fn move_my_tag(&self, id: i64, column: Option<i64>, position: u32) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let from = parent_of(&tx, id)?;
        let to = match (from, column) {
            (None, Some(_)) => {
                return Err(Error::InvalidEdit(
                    "a column can't go inside another".into(),
                ));
            }
            (None, None) => None,
            (Some(own), c) => Some(c.unwrap_or(own)),
        };
        if let Some(c) = to {
            check_column(&tx, c)?;
        }
        if from != to {
            let name: String =
                tx.query_row("SELECT name FROM my_tag WHERE id = ?1", [id], |r| r.get(0))?;
            check_unique(&tx, to, &name, Some(id))?;
        }
        let mut siblings: Vec<i64> = tx
            .prepare(
                "SELECT id FROM my_tag WHERE parent_id IS ?1 AND id != ?2 ORDER BY position, id",
            )?
            .query_map(params![to, id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        siblings.insert((position as usize).min(siblings.len()), id);
        tx.execute(
            "UPDATE my_tag SET parent_id = ?2 WHERE id = ?1",
            params![id, to],
        )?;
        for (i, s) in siblings.iter().enumerate() {
            tx.execute(
                "UPDATE my_tag SET position = ?2, edited = 1 WHERE id = ?1",
                params![s, i as i64],
            )?;
        }
        if from != to {
            renumber(&tx, from)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes a tag, or a column with its tags. Returns how many went.
    pub fn delete_my_tag(&self, id: i64) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        let parent = parent_of(&tx, id)?;
        tx.execute(
            "INSERT OR IGNORE INTO my_tag_tombstone (source, source_library, source_id)
             SELECT source, source_library, source_id FROM my_tag
             WHERE (id = ?1 OR parent_id = ?1) AND source IS NOT NULL",
            [id],
        )?;
        let gone: u64 = tx.query_row(
            "SELECT count(*) FROM my_tag WHERE id = ?1 OR parent_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM my_tag WHERE id = ?1", [id])?;
        renumber(&tx, parent)?;
        tx.commit()?;
        Ok(gone)
    }

    /// Puts a tag on tracks. Returns how many didn't have it.
    pub fn tag_tracks(&self, tag: i64, tracks: &[TrackId]) -> Result<u64> {
        self.change_tag(
            tag,
            tracks,
            "INSERT OR IGNORE INTO track_my_tag (my_tag_id, track_id) VALUES (?1, ?2)",
        )
    }

    /// Takes a tag off tracks. Returns how many had it.
    pub fn untag_tracks(&self, tag: i64, tracks: &[TrackId]) -> Result<u64> {
        self.change_tag(
            tag,
            tracks,
            "DELETE FROM track_my_tag WHERE my_tag_id = ?1 AND track_id = ?2",
        )
    }

    fn change_tag(&self, tag: i64, tracks: &[TrackId], sql: &str) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        if parent_of(&tx, tag)?.is_none() {
            return Err(Error::InvalidEdit(
                "that's a column; tracks get the tags in it".into(),
            ));
        }
        let mut changed = 0;
        for &track in tracks {
            if !tx
                .prepare_cached("SELECT 1 FROM track WHERE id = ?1")?
                .exists([track])?
            {
                return Err(Error::NoTrack(track));
            }
            changed += tx.prepare_cached(sql)?.execute(params![tag, track])? as u64;
        }
        tx.execute("UPDATE my_tag SET edited = 1 WHERE id = ?1", [tag])?;
        tx.commit()?;
        Ok(changed)
    }

    /// The tags each of these tracks has.
    pub fn tags_of(&self, tracks: &[TrackId]) -> Result<Vec<(TrackId, i64)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT track_id, my_tag_id FROM track_my_tag WHERE track_id = ?1")?;
        let mut out = Vec::new();
        for &t in tracks {
            for row in stmt.query_map([t], |r| Ok((r.get(0)?, r.get(1)?)))? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// rekordbox's "Add My Tag to the Comments": puts each track's tags at the
    /// front of its comment as `/* Techno / Synth */` (column order, then tag
    /// order), replacing a block already there; with `on` false, or for a
    /// track with no tags, takes the block off. Only the library's comment
    /// changes, not the audio file. Does every track with tags or a block.
    /// Returns how many comments changed.
    pub fn sync_my_tag_comments(&self, on: bool) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(TrackId, Option<String>, Option<String>)> = tx
            .prepare(
                "SELECT t.id, t.comment,
                    (SELECT group_concat(name, ' / ') FROM (
                        SELECT m.name FROM track_my_tag x
                        JOIN my_tag m ON m.id = x.my_tag_id JOIN my_tag c ON c.id = m.parent_id
                        WHERE x.track_id = t.id ORDER BY c.position, c.id, m.position, m.id))
                 FROM track t
                 WHERE t.comment LIKE '/*%' OR EXISTS (SELECT 1 FROM track_my_tag x WHERE x.track_id = t.id)",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut changed = 0;
        for (id, comment, tags) in rows {
            let next = tag_comment(comment.as_deref(), tags.as_deref().filter(|_| on));
            if next != comment {
                tx.prepare_cached("UPDATE track SET comment = ?2 WHERE id = ?1")?
                    .execute(params![id, next])?;
                changed += 1;
            }
        }
        tx.commit()?;
        Ok(changed)
    }
}

impl Import<'_> {
    /// Inserts or updates a column (`parent` `None`) or tag by its source ID.
    /// `None` when it was deleted in TuneOx; `Kept` when TuneOx edited it,
    /// which leaves it (and its tracks) alone.
    pub fn upsert_my_tag(
        &self,
        source_id: &str,
        parent: Option<i64>,
        name: &str,
        position: u32,
    ) -> Result<Option<MyTagUpsert>> {
        let key = params![self.source, self.source_library, source_id];
        if self
            .tx
            .prepare_cached(
                "SELECT 1 FROM my_tag_tombstone
                 WHERE source = ?1 AND source_library = ?2 AND source_id = ?3",
            )?
            .exists(key)?
        {
            return Ok(None);
        }
        let existing: Option<(i64, bool)> = self
            .tx
            .prepare_cached(
                "SELECT id, edited FROM my_tag
                 WHERE source = ?1 AND source_library = ?2 AND source_id = ?3",
            )?
            .query_row(key, |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((id, true)) = existing {
            return Ok(Some(MyTagUpsert::Kept(id)));
        }
        if let Some((id, false)) = existing {
            self.tx
                .prepare_cached(
                    "UPDATE my_tag SET parent_id = ?2, name = ?3, position = ?4 WHERE id = ?1",
                )?
                .execute(params![id, parent, name, position])?;
            return Ok(Some(MyTagUpsert::Written(id)));
        }
        self.tx
            .prepare_cached(
                "INSERT INTO my_tag (parent_id, position, name, source, source_library, source_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                parent,
                position,
                name,
                self.source,
                self.source_library,
                source_id
            ])?;
        Ok(Some(MyTagUpsert::Written(self.tx.last_insert_rowid())))
    }

    /// Sets which tracks have a tag (one not edited in TuneOx).
    pub fn set_my_tag_tracks(&self, tag: i64, tracks: &[TrackId]) -> Result<()> {
        self.tx
            .prepare_cached("DELETE FROM track_my_tag WHERE my_tag_id = ?1")?
            .execute([tag])?;
        let mut insert = self.tx.prepare_cached(
            "INSERT OR IGNORE INTO track_my_tag (my_tag_id, track_id) VALUES (?1, ?2)",
        )?;
        for track in tracks {
            insert.execute(params![tag, track])?;
        }
        Ok(())
    }
}

/// A comment with its `/* … */` My Tag block replaced by `tags` (or taken
/// off when `None`). Empty comes back as `None`.
fn tag_comment(comment: Option<&str>, tags: Option<&str>) -> Option<String> {
    let mut rest = comment.unwrap_or("").trim();
    if let Some(after) = rest
        .strip_prefix("/*")
        .and_then(|r| r.find("*/").map(|i| &r[i + 2..]))
    {
        rest = after.trim_start();
    }
    let out = match tags {
        Some(t) if rest.is_empty() => format!("/* {t} */"),
        Some(t) => format!("/* {t} */ {rest}"),
        None => rest.to_string(),
    };
    (!out.is_empty()).then_some(out)
}

/// A column's parent is `None`; errors if there's no such tag.
fn parent_of(tx: &Transaction, id: i64) -> Result<Option<i64>> {
    tx.query_row("SELECT parent_id FROM my_tag WHERE id = ?1", [id], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or_else(|| Error::InvalidEdit(format!("there's no My Tag {id}")))
}

fn check_column(tx: &Transaction, id: i64) -> Result<()> {
    match parent_of(tx, id)? {
        None => Ok(()),
        Some(_) => Err(Error::InvalidEdit(format!(
            "My Tag {id} is a tag, not a column"
        ))),
    }
}

/// Two tags in one column (or two columns) can't share a name, ignoring case.
fn check_unique(
    tx: &Transaction,
    parent: Option<i64>,
    name: &str,
    except: Option<i64>,
) -> Result<()> {
    let taken: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM my_tag WHERE parent_id IS ?1 AND lower(name) = lower(?2) AND id IS NOT ?3)",
        params![parent, name, except],
        |r| r.get(0),
    )?;
    if !taken {
        return Ok(());
    }
    let place = match parent {
        None => "a column".to_string(),
        Some(c) => {
            let column: String =
                tx.query_row("SELECT name FROM my_tag WHERE id = ?1", [c], |r| r.get(0))?;
            format!("a tag in {column}")
        }
    };
    Err(Error::InvalidEdit(format!(
        "There's already {place} called \"{name}\""
    )))
}

fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::InvalidEdit("a My Tag needs a name".into()));
    }
    Ok(name)
}

fn renumber(tx: &Transaction, parent: Option<i64>) -> Result<()> {
    let ids: Vec<i64> = tx
        .prepare_cached("SELECT id FROM my_tag WHERE parent_id IS ?1 ORDER BY position, id")?
        .query_map([parent], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for (i, id) in ids.into_iter().enumerate() {
        tx.execute(
            "UPDATE my_tag SET position = ?2 WHERE id = ?1",
            params![id, i as i64],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod comment_tests {
    use super::tag_comment;

    #[test]
    fn my_tag_block_goes_in_front_and_comes_off() {
        assert_eq!(
            tag_comment(Some("great intro"), Some("Techno / Synth")).as_deref(),
            Some("/* Techno / Synth */ great intro")
        );
        assert_eq!(
            tag_comment(Some("/* Old */ great intro"), Some("New")).as_deref(),
            Some("/* New */ great intro")
        );
        assert_eq!(
            tag_comment(Some("/* Old */ great intro"), None).as_deref(),
            Some("great intro")
        );
        assert_eq!(tag_comment(None, Some("A")).as_deref(), Some("/* A */"));
        assert_eq!(tag_comment(Some("/* A */"), None), None);
        assert_eq!(
            tag_comment(Some("not /* a block */"), None).as_deref(),
            Some("not /* a block */")
        );
    }
}
