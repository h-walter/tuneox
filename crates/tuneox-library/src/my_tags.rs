//! My Tags: rekordbox's tag columns (Genre, Components, Situation, ...) and
//! the tags in each, with the tracks each tag is on. They come in with a
//! rekordbox import.

use rusqlite::{OptionalExtension, params};
use tuneox_core::TrackId;

use crate::{IN_COLLECTION, Import, Library, Result};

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
    pub fn my_tag_tracks(&self, tag: i64) -> Result<Vec<TrackId>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT track.id FROM track_my_tag x JOIN track ON track.id = x.track_id
             WHERE x.my_tag_id = ?1 AND {IN_COLLECTION} ORDER BY x.rowid"
        ))?;
        let rows = stmt.query_map([tag], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

impl Import<'_> {
    /// Inserts or updates a column (`parent` `None`) or tag by its source ID.
    pub fn upsert_my_tag(
        &self,
        source_id: &str,
        parent: Option<i64>,
        name: &str,
        position: u32,
    ) -> Result<i64> {
        let existing: Option<i64> = self
            .tx
            .prepare_cached(
                "SELECT id FROM my_tag WHERE source = ?1 AND source_library = ?2 AND source_id = ?3",
            )?
            .query_row(params![self.source, self.source_library, source_id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(id) = existing {
            self.tx
                .prepare_cached(
                    "UPDATE my_tag SET parent_id = ?2, name = ?3, position = ?4 WHERE id = ?1",
                )?
                .execute(params![id, parent, name, position])?;
            return Ok(id);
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
        Ok(self.tx.last_insert_rowid())
    }

    /// Sets which tracks have a tag.
    // ponytail: the source's assignments win; keep TuneOx's own once tags
    // can be edited here (G02).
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
