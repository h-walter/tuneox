//! Smart playlists: their tracks come from rules, worked out when read.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use tuneox_core::{PlaylistId, PlaylistKind, SmartContext, SmartRules, TrackId};

use crate::{Error, Library, Result};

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
        let mut tags: HashMap<TrackId, Vec<i64>> = HashMap::new();
        if rules
            .rules
            .iter()
            .any(|r| r.field == tuneox_core::SmartField::MyTag)
        {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT track_id, my_tag_id FROM track_my_tag")?;
            for row in stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
                let (track, tag) = row?;
                tags.entry(track).or_default().push(tag);
            }
        }
        let mut cutoffs: HashMap<u32, String> = HashMap::new();
        for r in rules
            .rules
            .iter()
            .filter(|r| r.op == tuneox_core::SmartOp::InLastDays)
        {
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
        let mut picked: Vec<_> = self
            .tracks(0, u32::MAX)?
            .into_iter()
            .filter(|t| {
                let ctx = SmartContext {
                    my_tags: tags.get(&t.id).map_or(&[], Vec::as_slice),
                    days_ago: &days_ago,
                };
                rules.matches(t, &ctx)
            })
            .map(|t| (t.info.date_added, t.id))
            .collect();
        if let Some(limit) = rules.limit {
            picked.sort_by(|a, b| b.cmp(a));
            picked.truncate(limit as usize);
        }
        Ok(picked.into_iter().map(|(_, id)| id).collect())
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
        let changed = self.conn.execute(
            "UPDATE playlist SET smart_rules = ?2 WHERE id = ?1 AND kind = 'smart'",
            params![id, rules.to_json()],
        )?;
        if changed == 0 {
            return Err(Error::InvalidEdit(format!(
                "playlist {id} isn't a smart playlist"
            )));
        }
        Ok(())
    }
}
