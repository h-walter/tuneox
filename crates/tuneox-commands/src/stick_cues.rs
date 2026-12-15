//! Cue changes made on a player, brought home. Export records, per track,
//! the cues it left on the stick and the library's cues at that moment
//! (`PIONEER/TuneOx/cues.json`). Later, per track: if only the player
//! changed them, the player's cues replace the library's; if both changed,
//! the library keeps its cues and gains the player's new ones as memory cues,
//! so nothing is lost. Sticks TuneOx didn't export have no record and are
//! left alone.
//!
//! ponytail: assumes players save cues into the track's analysis files
//! (`cues_at`); not yet confirmed on hardware. If they're elsewhere, only
//! `cues_at` changes.

use std::collections::HashSet;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tuneox_core::{Cue, TrackId};

use crate::devices::{DeviceInput, cues_at};
use crate::export_usb::{analysis_dir, on_stick, write_atomic};
use crate::stick_edits::{grid_at, grid_hash};
use crate::{Command, Context, Effect, Result};

pub(crate) const RECORD: &str = "PIONEER/TuneOx/cues.json";

#[derive(Serialize, Deserialize)]
struct Written {
    /// The track's `.DAT` on the stick, as stored (`/PIONEER/USBANLZ/…`).
    analysis: String,
    track_id: TrackId,
    stick: Vec<Cue>,
    library: Vec<Cue>,
    /// Hashes of the beat grid on each side; absent in older records.
    #[serde(default)]
    stick_grid: Option<u64>,
    #[serde(default)]
    library_grid: Option<u64>,
}

/// Records what an export left on the stick: (library track, stored `.DAT`).
pub(crate) fn record(ctx: &Context, root: &Path, written: &[(TrackId, String)]) -> Result<()> {
    let mut out = Vec::with_capacity(written.len());
    for (track_id, analysis) in written {
        out.push(Written {
            stick: cues_at(&on_stick(root, analysis)),
            library: ctx.library.cues(*track_id)?,
            stick_grid: grid_at(&on_stick(root, analysis)).map(|g| grid_hash(&g)),
            library_grid: ctx.library.beat_grid(*track_id)?.map(|g| grid_hash(&g)),
            analysis: analysis.clone(),
            track_id: *track_id,
        });
    }
    let json = serde_json::to_vec(&out).map_err(|e| crate::Error::InvalidInput(e.to_string()))?;
    write_atomic(&root.join(RECORD), &json)
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct ImportUsbCuesOutput {
    /// Tracks whose cues were replaced by the player's.
    pub replaced: u32,
    /// Player cues added as memory cues to tracks also changed in TuneOx.
    pub added: u32,
    /// Tracks whose beat grid was replaced by the one edited on the stick.
    pub grids: u32,
}

/// Brings cue and beat grid changes made on the stick home.
pub(crate) fn import(ctx: &mut Context, root: &Path) -> Result<ImportUsbCuesOutput> {
    let mut out = ImportUsbCuesOutput::default();
    let Ok(bytes) = std::fs::read(root.join(RECORD)) else {
        return Ok(out);
    };
    let written: Vec<Written> = serde_json::from_slice(&bytes).unwrap_or_default();
    // Grids TuneOx changed on the stick, for records from before exports
    // noted grids.
    let saved: HashSet<String> = crate::stick_edits::saved(root)
        .into_iter()
        .filter(|(_, s)| s.grid_changed)
        .map(|(audio, _)| format!("{}/ANLZ0000.DAT", analysis_dir(&audio)))
        .collect();
    for w in written {
        let dat = on_stick(root, &w.analysis);
        let Some(track) = ctx.library.track(w.track_id)? else {
            continue;
        };
        if let Some(grid) = grid_at(&dat).filter(|_| !track.info.analysis_locked) {
            let (now, ours) = (
                Some(grid_hash(&grid)),
                ctx.library.beat_grid(w.track_id)?.map(|g| grid_hash(&g)),
            );
            let only_there = match w.stick_grid {
                Some(_) => now != w.stick_grid && ours == w.library_grid,
                None => saved.contains(&w.analysis),
            };
            if only_there && now != ours {
                ctx.library.edit_beat_grid(w.track_id, Some(&grid))?;
                out.grids += 1;
            }
        }
        let now = cues_at(&dat);
        if now == w.stick {
            continue;
        }
        let ours = ctx.library.cues(w.track_id)?;
        if ours == w.library {
            ctx.library.set_cues(w.track_id, &now)?;
            out.replaced += 1;
            continue;
        }
        for cue in now {
            if !ours.iter().any(|c| same_place(c, &cue)) {
                ctx.library.add_cue(
                    w.track_id,
                    &Cue {
                        hot_cue: None,
                        ..cue
                    },
                )?;
                out.added += 1;
            }
        }
    }
    Ok(out)
}

/// Within a millisecond: the stick stores milliseconds.
fn same_place(a: &Cue, b: &Cue) -> bool {
    let near = |x: i64, y: i64| (x - y).abs() <= 1000;
    near(a.start_us, b.start_us)
        && match (a.end_us, b.end_us) {
            (None, None) => true,
            (Some(x), Some(y)) => near(x, y),
            _ => false,
        }
}

pub struct ImportUsbCues;

impl Command for ImportUsbCues {
    const NAME: &'static str = "import_usb_cues";
    const DESCRIPTION: &'static str = "Brings cue and beat grid changes made on players (or saved with save_to_stick) home from a USB stick TuneOx exported to. Per track: if only the player changed its cues, they replace the library's; if both changed, the player's new cues are added as memory cues. Safe to run every time a stick is plugged in; the stick isn't changed.";
    const EFFECT: Effect = Effect::Edit;
    type Input = DeviceInput;
    type Output = ImportUsbCuesOutput;

    fn run(ctx: &mut Context, input: DeviceInput) -> Result<ImportUsbCuesOutput> {
        import(ctx, Path::new(&input.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_usb::{ExportUsb, ExportUsbInput, tests::setup};
    use tuneox_pioneer::pdb;

    /// An `.EXT` as a player would leave it: cues as (hot cue 0 = memory, ms).
    fn ext(cues: &[(u32, u32)]) -> Vec<u8> {
        let section = |fourcc: &[u8; 4], fields: &[u8], body: &[u8]| {
            let header = 12 + fields.len() as u32;
            [
                fourcc.as_slice(),
                &header.to_be_bytes(),
                &(header + body.len() as u32).to_be_bytes(),
                fields,
                body,
            ]
            .concat()
        };
        let entries: Vec<u8> = cues
            .iter()
            .flat_map(|&(hot, ms)| {
                let mut e = b"PCP2".to_vec();
                e.extend(16u32.to_be_bytes());
                e.extend(48u32.to_be_bytes());
                e.extend(hot.to_be_bytes());
                e.extend([1, 0, 0, 0]);
                e.extend(ms.to_be_bytes());
                e.extend(u32::MAX.to_be_bytes());
                e.extend([0; 12]);
                e.extend(0u32.to_be_bytes()); // no comment
                e.extend([0; 4]);
                e
            })
            .collect();
        let fields = [
            0u32.to_be_bytes().as_slice(),
            &(cues.len() as u16).to_be_bytes(),
            &[0, 0],
        ]
        .concat();
        let body = section(b"PCO2", &fields, &entries);
        [
            b"PMAI".as_slice(),
            &28u32.to_be_bytes(),
            &(28 + body.len() as u32).to_be_bytes(),
            &[0; 16],
            &body,
        ]
        .concat()
    }

    fn memory(ms: i64) -> Cue {
        Cue {
            hot_cue: None,
            start_us: ms * 1000,
            end_us: None,
            color: None,
            comment: None,
            active_loop: false,
        }
    }

    #[test]
    fn cue_changes_made_on_a_player_come_home() {
        let tmp = tempfile::tempdir().unwrap();
        let (music, stick) = (tmp.path().join("music"), tmp.path().join("STICK"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let mut ctx = setup(&music);
        let export = |ctx: &mut Context| {
            ExportUsb::run(
                ctx,
                ExportUsbInput {
                    path: stick.display().to_string(),
                    playlist_ids: None,
                    all_tracks: false,
                    replace_existing: false,
                    newer_players: Some(false),
                    dry_run: false,
                },
            )
            .unwrap()
        };
        export(&mut ctx);
        let a = ctx
            .library
            .tracks(0, 10)
            .unwrap()
            .into_iter()
            .find(|t| t.info.title == "A")
            .unwrap()
            .id;
        let lib = pdb::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let dat = lib
            .tracks
            .iter()
            .find(|t| t.title == "A")
            .unwrap()
            .analysis_path
            .clone()
            .unwrap();
        let ext_file = on_stick(&stick, &dat).with_extension("EXT");
        let input = || DeviceInput {
            path: stick.display().to_string(),
        };

        // Only the player changed A's cues: they replace the library's.
        std::fs::write(&ext_file, ext(&[(0, 5000)])).unwrap();
        let got = ImportUsbCues::run(&mut ctx, input()).unwrap();
        assert_eq!((got.replaced, got.added), (1, 0));
        assert_eq!(ctx.library.cues(a).unwrap(), [memory(5000)]);
        let again = ImportUsbCues::run(&mut ctx, input()).unwrap();
        assert_eq!(
            (again.replaced, again.added),
            (0, 0),
            "nothing new the second time"
        );

        // Both changed: TuneOx keeps its hot cue; the player's new hot cue
        // comes in as a memory cue.
        let hot = Cue {
            hot_cue: Some(0),
            ..memory(1000)
        };
        ctx.library.add_cue(a, &hot).unwrap();
        std::fs::write(&ext_file, ext(&[(0, 5000), (2, 8000)])).unwrap();
        let got = ImportUsbCues::run(&mut ctx, input()).unwrap();
        assert_eq!((got.replaced, got.added), (0, 1));
        let mut cues = ctx.library.cues(a).unwrap();
        cues.sort_by_key(|c| c.start_us);
        assert_eq!(cues, [hot, memory(5000), memory(8000)]);

        // Export brings nothing new home and records the stick as it is now.
        assert_eq!(export(&mut ctx).cue_changes, 0);
        assert_eq!(ImportUsbCues::run(&mut ctx, input()).unwrap().replaced, 0);

        // And the stick has the library's cues, so players show them.
        let place = |c: &Cue| (c.hot_cue, c.start_us);
        let mut on_stick: Vec<_> = cues_at(&on_stick(&stick, &dat)).iter().map(place).collect();
        on_stick.sort_by_key(|p| p.1);
        assert_eq!(on_stick, cues.iter().map(place).collect::<Vec<_>>());
    }

    #[test]
    fn a_stick_tuneox_never_exported_to_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = setup(tmp.path());
        let got = ImportUsbCues::run(
            &mut ctx,
            DeviceInput {
                path: tmp.path().display().to_string(),
            },
        )
        .unwrap();
        assert_eq!((got.replaced, got.added), (0, 0));
    }
}
