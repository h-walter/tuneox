//! Smart playlists: their tracks come from rules, worked out when read.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use tuneox_core::{
    GroupField, GroupValues, MusicalKey, Playlist, PlaylistId, PlaylistKind, SmartContext,
    SmartField, SmartFolder, SmartOp, SmartRules, Track, TrackId, TrackInfo,
};

use crate::{Error, IN_COLLECTION, Library, Result};

/// The collection as smart rules read it, with the tracks of each value of
/// the [`INDEXED`] fields.
pub(crate) struct Index {
    stamp: (i64, u64),
    tracks: Vec<Track>,
    tags: HashMap<TrackId, Vec<i64>>,
    by_text: HashMap<(u8, String), Vec<usize>>,
}

type Text = fn(&TrackInfo) -> Option<&str>;
/// The text fields a smart folder can group by.
const INDEXED: &[(SmartField, Text)] = &[
    (SmartField::Genre, |i| i.genre.as_deref()),
    (SmartField::Artist, |i| i.artist.as_deref()),
    (SmartField::Label, |i| i.label.as_deref()),
];

impl Library {
    /// A smart playlist's rules; `None` if it isn't one, or holds rules
    /// TuneOx can't read (imported from rekordbox).
    pub fn smart_rules(&self, id: PlaylistId) -> Result<Option<SmartRules>> {
        let stored: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT smart_rules FROM playlist WHERE id = ?1 AND kind = 'smart'",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(stored.flatten().as_deref().and_then(SmartRules::parse))
    }

    /// The collection tracks a smart playlist's rules pick, in the order
    /// they were added (newest first with a limit).
    pub(crate) fn smart_tracks(&self, rules: &SmartRules) -> Result<Vec<TrackId>> {
        let mut cutoffs: HashMap<u32, String> = HashMap::new();
        for r in rules.rules.iter().filter(|r| r.op == SmartOp::InLastDays) {
            if let Ok(days) = r.value.trim().parse::<u32>() {
                let date = self.conn.query_row(
                    "SELECT date('now', 'localtime', ?1)",
                    [format!("-{days} days")],
                    |r| r.get(0),
                )?;
                cutoffs.insert(days, date);
            }
        }
        let days_ago = |d: u32| cutoffs.get(&d).cloned().unwrap_or_default();

        let stamp = self.stamp()?;
        let mut held = self.smart.borrow_mut();
        if held.as_ref().is_none_or(|i| i.stamp != stamp) {
            *held = Some(self.index(stamp)?);
        }
        let index = held.as_ref().expect("just filled");
        let matches = |t: &Track| {
            let ctx = SmartContext {
                my_tags: index.tags.get(&t.id).map_or(&[], Vec::as_slice),
                days_ago: &days_ago,
            };
            rules.matches(t, &ctx)
        };
        // "Genre is Techno" needs no look at the other genres' tracks: a
        // smart folder has hundreds of these.
        let narrow = rules
            .rules
            .iter()
            .filter(|_| !rules.any)
            .find(|r| r.op == SmartOp::Is && INDEXED.iter().any(|(f, _)| *f == r.field));
        let mut picked: Vec<&Track> = match narrow {
            Some(r) => index
                .by_text
                .get(&(r.field as u8, r.value.trim().to_lowercase()))
                .into_iter()
                .flatten()
                .map(|&i| &index.tracks[i])
                .filter(|t| matches(t))
                .collect(),
            None => index.tracks.iter().filter(|t| matches(t)).collect(),
        };
        if let Some(limit) = rules.limit {
            picked.sort_by(|a, b| (&b.info.date_added, b.id).cmp(&(&a.info.date_added, a.id)));
            picked.truncate(limit as usize);
        }
        let ids = picked.into_iter().map(|t| t.id).collect();
        // Inside a transaction what was read may yet be rolled back, which
        // the stamp wouldn't show.
        if !self.conn.is_autocommit() {
            *held = None;
        }
        Ok(ids)
    }

    /// Changes whenever the library does, on this connection or another.
    fn stamp(&self) -> Result<(i64, u64)> {
        let other = self
            .conn
            .pragma_query_value(None, "data_version", |r| r.get(0))?;
        Ok((other, self.conn.total_changes()))
    }

    fn index(&self, stamp: (i64, u64)) -> Result<Index> {
        let tracks = self.tracks(0, u32::MAX)?;
        let mut tags: HashMap<TrackId, Vec<i64>> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare_cached("SELECT track_id, my_tag_id FROM track_my_tag")?;
        for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (track, tag) = row?;
            tags.entry(track).or_default().push(tag);
        }
        let mut by_text: HashMap<(u8, String), Vec<usize>> = HashMap::new();
        for (i, t) in tracks.iter().enumerate() {
            for (field, text) in INDEXED {
                if let Some(text) = text(&t.info) {
                    let key = (*field as u8, text.trim().to_lowercase());
                    by_text.entry(key).or_default().push(i);
                }
            }
        }
        Ok(Index {
            stamp,
            tracks,
            tags,
            by_text,
        })
    }

    /// A new smart playlist at the end of `parent`. Returns its ID.
    pub fn create_smart_playlist(
        &self,
        parent: Option<PlaylistId>,
        name: &str,
        rules: &SmartRules,
    ) -> Result<PlaylistId> {
        let id = self.create_playlist(parent, name, PlaylistKind::Playlist)?;
        self.conn.execute(
            "UPDATE playlist SET kind = 'smart', smart_rules = ?2 WHERE id = ?1",
            params![id, rules.to_json()],
        )?;
        Ok(id)
    }

    /// Replaces a smart playlist's rules.
    pub fn set_smart_rules(&self, id: PlaylistId, rules: &SmartRules) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if self
            .smart_rules(id)?
            .is_some_and(|r| r.rules != rules.rules)
        {
            hide_group(&tx, id)?;
        }
        let changed = tx.execute(
            "UPDATE playlist SET smart_rules = ?2 WHERE id = ?1 AND kind = 'smart'",
            params![id, rules.to_json()],
        )?;
        if changed == 0 {
            return Err(Error::InvalidEdit(format!(
                "playlist {id} isn't a smart playlist"
            )));
        }
        tx.commit()?;
        Ok(())
    }

    /// Makes `folder` keep a smart playlist per value of `field`, bringing
    /// back any the user took out, and fills it.
    pub fn set_smart_folder(
        &self,
        folder: PlaylistId,
        field: GroupField,
        bpm_step: u32,
    ) -> Result<()> {
        let smart = SmartFolder {
            group_by: field,
            bpm_step,
            hidden: Vec::new(),
        };
        let changed = self.conn.execute(
            "UPDATE playlist SET smart_rules = ?2 WHERE id = ?1 AND kind = 'folder'",
            params![folder, smart.to_json()],
        )?;
        if changed == 0 {
            return Err(Error::InvalidEdit(format!("{folder} isn't a folder")));
        }
        self.refresh_smart_folders(true)
    }

    /// Gives every smart folder a playlist for each value its field has in
    /// the collection now. With `tidy`, the ones it made that no track
    /// matches any more go, unless they were renamed.
    pub fn refresh_smart_folders(&self, tidy: bool) -> Result<()> {
        let folders = |conn: &rusqlite::Connection| -> Result<Vec<(PlaylistId, SmartFolder)>> {
            let mut stmt = conn.prepare_cached(
                "SELECT id, smart_rules FROM playlist
                 WHERE kind = 'folder' AND smart_rules IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
            let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, f)| Some((id, SmartFolder::parse(&f)?)))
                .collect())
        };
        if folders(&self.conn)?.is_empty() {
            return Ok(());
        }
        // Read again under the write lock: analysis threads call this too,
        // and two mustn't both add the same playlist.
        let tx = self.conn.unchecked_transaction()?;
        for (folder, smart) in folders(&tx)? {
            let wanted = groups(&tx, &smart)?;
            let mut stmt = tx.prepare_cached(
                "SELECT id, smart_rules, edited FROM playlist
                 WHERE parent_id = ?1 AND kind = 'smart' AND smart_rules IS NOT NULL",
            )?;
            let held: Vec<(PlaylistId, SmartRules, bool)> = stmt
                .query_map([folder], |r| {
                    Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter_map(|(id, rules, edited)| Some((id, SmartRules::parse(&rules)?, edited)))
                .collect();
            for (name, rules) in &wanted {
                if held.iter().any(|(_, h, _)| h.rules == rules.rules)
                    || smart.hidden.contains(&rules.rules)
                {
                    continue;
                }
                // Last in line: where it shows is worked out when read
                // (`order_groups`), so adding one touches no other row and
                // can't stand in the way of undoing an older edit.
                tx.execute(
                    "INSERT INTO playlist (uuid, parent_id, position, name, kind, smart_rules)
                     VALUES (?1, ?2, (SELECT count(*) FROM playlist WHERE parent_id = ?2), ?3,
                             'smart', ?4)",
                    params![
                        uuid::Uuid::now_v7().to_string(),
                        folder,
                        name,
                        rules.to_json()
                    ],
                )?;
            }
            for (id, rules, edited) in &held {
                if tidy
                    && rules.auto
                    && !edited
                    && !wanted.iter().any(|(_, w)| w.rules == rules.rules)
                {
                    tx.execute("DELETE FROM playlist WHERE id = ?1", [id])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts the playlists of each smart folder in their field's order (A–Z,
    /// round the wheel, upwards), anything else in it after them.
    pub(crate) fn order_groups(&self, lists: &mut Vec<Playlist>) -> Result<()> {
        let folders: Vec<PlaylistId> = lists
            .iter()
            .filter(|p| p.group_by.is_some())
            .map(|p| p.id)
            .collect();
        for folder in folders {
            let mut order = HashMap::new();
            for p in lists.iter().filter(|p| p.parent_id == Some(folder)) {
                let rules = self.smart_rules(p.id)?.filter(|r| r.auto);
                order.insert(
                    p.id,
                    rules.map_or((1, (p.position, String::new())), |r| (0, r.group_order())),
                );
            }
            let start = lists.iter().position(|p| p.id == folder).unwrap_or(0) + 1;
            // Parents come before everything inside them: move each child
            // with what it holds.
            let mut blocks: Vec<Vec<Playlist>> = Vec::new();
            let mut end = start;
            let mut inside = std::collections::HashSet::from([folder]);
            while let Some(p) = lists.get(end) {
                if !p.parent_id.is_some_and(|id| inside.contains(&id)) {
                    break;
                }
                inside.insert(p.id);
                match blocks.last_mut() {
                    Some(block) if p.parent_id != Some(folder) => block.push(p.clone()),
                    _ => blocks.push(vec![p.clone()]),
                }
                end += 1;
            }
            blocks.sort_by(|a, b| order.get(&a[0].id).cmp(&order.get(&b[0].id)));
            for (i, block) in blocks.iter_mut().enumerate() {
                block[0].position = i as u32;
            }
            lists.splice(start..end, blocks.into_iter().flatten());
        }
        Ok(())
    }
}

/// The groups a smart folder should hold: one per value in the collection.
fn groups(conn: &rusqlite::Connection, folder: &SmartFolder) -> Result<Vec<(String, SmartRules)>> {
    let column = match folder.group_by {
        GroupField::Genre => "genre",
        GroupField::Artist => "artist",
        GroupField::Label => "label",
        GroupField::Key => "musical_key",
        GroupField::Bpm => "bpm",
        GroupField::Year => "year",
    };
    // The first spelling added names the group.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {column} FROM track WHERE {IN_COLLECTION} GROUP BY {column} ORDER BY min(id)"
    ))?;
    let mut rows = stmt.query([])?;
    let mut out: Vec<(String, SmartRules)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(r) = rows.next()? {
        let mut v = GroupValues::default();
        let text: Option<String>;
        match folder.group_by {
            GroupField::Bpm => v.bpm = r.get(0)?,
            GroupField::Year => v.year = r.get(0)?,
            field => {
                text = r.get(0)?;
                let text = text.as_deref();
                match field {
                    GroupField::Genre => v.genre = text,
                    GroupField::Artist => v.artist = text,
                    GroupField::Label => v.label = text,
                    _ => v.key = text.and_then(MusicalKey::parse),
                }
            }
        }
        let group = folder.group_by.group(&v, folder.bpm_step);
        if seen.insert(group.1.to_json()) {
            out.push(group);
        }
    }
    Ok(out)
}

/// Before playlist `id` leaves its folder or changes rules: if that's a
/// smart folder, it won't make the playlist again.
pub(crate) fn hide_group(tx: &rusqlite::Connection, id: PlaylistId) -> Result<()> {
    let found: Option<(PlaylistId, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT f.id, f.smart_rules, p.smart_rules FROM playlist p
             JOIN playlist f ON f.id = p.parent_id
             WHERE p.id = ?1 AND p.kind = 'smart' AND f.kind = 'folder'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((folder, Some(smart), Some(rules))) = found else {
        return Ok(());
    };
    if let (Some(mut smart), Some(rules)) = (SmartFolder::parse(&smart), SmartRules::parse(&rules))
        && !smart.hidden.contains(&rules.rules)
    {
        smart.hidden.push(rules.rules);
        tx.execute(
            "UPDATE playlist SET smart_rules = ?2 WHERE id = ?1",
            params![folder, smart.to_json()],
        )?;
    }
    Ok(())
}
