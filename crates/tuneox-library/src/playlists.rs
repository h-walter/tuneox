//! Playlist and folder edits made in TuneOx. Each runs in one transaction.
//! An edited imported playlist is marked so re-imports keep it; a deleted one
//! leaves a tombstone so re-imports don't bring it back.

use rusqlite::{OptionalExtension, Transaction, params};
use tuneox_core::{PlaylistId, PlaylistKind, TrackId};

use crate::{Error, Library, Result};

impl Library {
    /// Creates an empty playlist or folder at the end of `parent` (a folder,
    /// or the top level). Returns its ID.
    pub fn create_playlist(
        &self,
        parent: Option<PlaylistId>,
        name: &str,
        kind: PlaylistKind,
    ) -> Result<PlaylistId> {
        if kind == PlaylistKind::Smart {
            return Err(Error::InvalidEdit(
                "a smart playlist needs rules: use create_smart_playlist".into(),
            ));
        }
        let name = check_name(name)?;
        let tx = self.conn.unchecked_transaction()?;
        check_folder(&tx, parent)?;
        tx.execute(
            "INSERT INTO playlist (uuid, parent_id, position, name, kind)
             VALUES (?1, ?2, (SELECT count(*) FROM playlist WHERE parent_id IS ?2), ?3, ?4)",
            params![
                uuid::Uuid::now_v7().to_string(),
                parent,
                name,
                kind.as_str()
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// Sets a playlist's or folder's icon colour (1–8, rekordbox's palette;
    /// `None` for the default). Not an edit that keeps rekordbox's version
    /// of the playlist out on re-import.
    pub fn set_playlist_color(&self, id: PlaylistId, color: Option<u8>) -> Result<()> {
        if color.is_some_and(|c| !(1..=8).contains(&c)) {
            return Err(Error::InvalidEdit(
                "playlist colours are 1 (pink) to 8 (purple)".into(),
            ));
        }
        if self.conn.execute(
            "UPDATE playlist SET color = ?2 WHERE id = ?1",
            params![id, color],
        )? == 0
        {
            return Err(Error::NoPlaylist(id));
        }
        Ok(())
    }

    pub fn rename_playlist(&self, id: PlaylistId, name: &str) -> Result<()> {
        let name = check_name(name)?;
        let tx = self.conn.unchecked_transaction()?;
        kind_of(&tx, id)?;
        tx.execute(
            "UPDATE playlist SET name = ?2, edited = 1 WHERE id = ?1",
            params![id, name],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Moves a playlist or folder into `parent` (a folder, or the top level)
    /// at `position` among its new siblings (default: last).
    pub fn move_playlist(
        &self,
        id: PlaylistId,
        parent: Option<PlaylistId>,
        position: Option<u32>,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        kind_of(&tx, id)?;
        check_folder(&tx, parent)?;
        if let Some(parent) = parent {
            let inside: bool = tx.query_row(
                "WITH RECURSIVE sub (id) AS (
                     SELECT ?1 UNION ALL SELECT p.id FROM playlist p JOIN sub ON p.parent_id = sub.id
                 )
                 SELECT ?2 IN (SELECT id FROM sub)",
                params![id, parent],
                |r| r.get(0),
            )?;
            if inside {
                return Err(Error::InvalidEdit(
                    "a folder can't be moved into itself or a folder inside it".into(),
                ));
            }
        }
        let old_parent: Option<PlaylistId> =
            tx.query_row("SELECT parent_id FROM playlist WHERE id = ?1", [id], |r| {
                r.get(0)
            })?;
        if old_parent != parent {
            crate::smart::hide_group(&tx, id)?;
        }
        // Out of the old siblings, then a gap at the new position.
        tx.execute(
            "UPDATE playlist SET parent_id = ?2, position = -1, edited = 1 WHERE id = ?1",
            params![id, parent],
        )?;
        renumber(&tx, old_parent)?;
        let siblings: u32 = tx.query_row(
            "SELECT count(*) FROM playlist WHERE parent_id IS ?1 AND id != ?2",
            params![parent, id],
            |r| r.get(0),
        )?;
        let position = position.unwrap_or(siblings).min(siblings);
        tx.execute(
            "UPDATE playlist SET position = position + 1
             WHERE parent_id IS ?1 AND id != ?2 AND position >= ?3",
            params![parent, id, position],
        )?;
        tx.execute(
            "UPDATE playlist SET position = ?2 WHERE id = ?1",
            params![id, position],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a playlist, or a folder with everything in it. The tracks stay
    /// in the collection. Returns how many playlists and folders went.
    pub fn delete_playlist(&self, id: PlaylistId) -> Result<u64> {
        let tx = self.conn.unchecked_transaction()?;
        kind_of(&tx, id)?;
        let parent: Option<PlaylistId> =
            tx.query_row("SELECT parent_id FROM playlist WHERE id = ?1", [id], |r| {
                r.get(0)
            })?;
        let tree = "WITH RECURSIVE sub (id) AS (
                SELECT ?1 UNION ALL SELECT p.id FROM playlist p JOIN sub ON p.parent_id = sub.id
            )";
        tx.execute(
            &format!(
                "{tree} INSERT OR IGNORE INTO playlist_tombstone (source, source_library, source_id)
                 SELECT source, source_library, source_id FROM playlist
                 WHERE id IN (SELECT id FROM sub) AND source IS NOT NULL"
            ),
            [id],
        )?;
        let deleted: u64 =
            tx.query_row(&format!("{tree} SELECT count(*) FROM sub"), [id], |r| {
                r.get(0)
            })?;
        crate::smart::hide_group(&tx, id)?;
        // Everything under it goes with it (ON DELETE CASCADE).
        tx.execute("DELETE FROM playlist WHERE id = ?1", [id])?;
        renumber(&tx, parent)?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Replaces a playlist's tracks (in order; a track may appear more than
    /// once). Only plain playlists hold tracks.
    pub fn set_playlist_tracks(&self, id: PlaylistId, tracks: &[TrackId]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        match kind_of(&tx, id)? {
            PlaylistKind::Playlist => {}
            PlaylistKind::Folder => {
                return Err(Error::InvalidEdit(
                    "folders hold playlists, not tracks".into(),
                ));
            }
            PlaylistKind::Smart => {
                return Err(Error::InvalidEdit(
                    "a smart playlist's tracks come from its rules".into(),
                ));
            }
        }
        {
            let mut exists = tx.prepare_cached("SELECT 1 FROM track WHERE id = ?1")?;
            for &track in tracks {
                if !exists.exists([track])? {
                    return Err(Error::NoTrack(track));
                }
            }
        }
        tx.execute("DELETE FROM playlist_track WHERE playlist_id = ?1", [id])?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO playlist_track (playlist_id, position, track_id) VALUES (?1, ?2, ?3)",
            )?;
            for (position, track) in tracks.iter().enumerate() {
                insert.execute(params![id, position as i64, track])?;
            }
        }
        tx.execute("UPDATE playlist SET edited = 1 WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }
}

fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::InvalidEdit("a playlist needs a name".into()));
    }
    Ok(name)
}

fn kind_of(tx: &Transaction, id: PlaylistId) -> Result<PlaylistKind> {
    let kind: Option<String> = tx
        .query_row("SELECT kind FROM playlist WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?;
    kind.and_then(|k| PlaylistKind::parse(&k))
        .ok_or(Error::NoPlaylist(id))
}

fn check_folder(tx: &Transaction, parent: Option<PlaylistId>) -> Result<()> {
    match parent {
        Some(parent) if kind_of(tx, parent)? != PlaylistKind::Folder => Err(Error::InvalidEdit(
            format!("{parent} is a playlist, not a folder; only folders hold playlists"),
        )),
        _ => Ok(()),
    }
}

/// Renumbers a parent's children 0, 1, 2… keeping their order. A child at
/// position -1 (being moved) is left out.
fn renumber(tx: &Transaction, parent: Option<PlaylistId>) -> Result<()> {
    let ids: Vec<PlaylistId> = tx
        .prepare_cached(
            "SELECT id FROM playlist WHERE parent_id IS ?1 AND position >= 0
             ORDER BY position, id",
        )?
        .query_map([parent], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut update = tx.prepare_cached("UPDATE playlist SET position = ?2 WHERE id = ?1")?;
    for (position, id) in ids.into_iter().enumerate() {
        update.execute(params![id, position as i64])?;
    }
    Ok(())
}
