//! Backups: a snapshot of the whole library in one SQLite file, with the
//! small files kept next to it (settings) in a `backup_file` table.

use std::path::Path;

use rusqlite::{Connection, MAIN_DB, params};

use crate::{Error, Library, Result, SCHEMA_VERSION};

/// A file kept with a backup: its name and contents.
pub type BackupFile = (String, Vec<u8>);

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::InvalidEdit(format!("{} isn't a UTF-8 path", path.display())))
}

impl Library {
    /// Writes a snapshot of this library, and `files`, to `path` (replacing
    /// a file there).
    pub fn backup_to(&self, path: &Path, files: &[BackupFile]) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(path);
        self.conn.execute("VACUUM INTO ?1", [utf8(path)?])?;
        let copy = Connection::open(path)?;
        copy.execute_batch("CREATE TABLE backup_file (name TEXT PRIMARY KEY, data BLOB NOT NULL)")?;
        for (name, data) in files {
            copy.execute(
                "INSERT INTO backup_file VALUES (?1, ?2)",
                params![name, data],
            )?;
        }
        Ok(())
    }

    /// Replaces everything in this library with the backup at `path`
    /// (brought up to date if an older TuneOx wrote it), in place, so other
    /// connections see it too. Returns the files kept with it. The backup
    /// itself isn't changed.
    pub fn restore_from(&mut self, path: &Path) -> Result<Vec<BackupFile>> {
        let not_backup =
            || Error::InvalidEdit(format!("{} isn't a TuneOx library backup", path.display()));
        let work = std::env::temp_dir().join(format!("tuneox-restore-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&work);
        std::fs::copy(path, &work)?;
        let files = (|| -> Result<Vec<BackupFile>> {
            {
                let check = Connection::open(&work).map_err(|_| not_backup())?;
                let version: i64 = check
                    .query_row("PRAGMA user_version", [], |r| r.get(0))
                    .map_err(|_| not_backup())?;
                let tracks: i64 = check
                    .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'track'", [], |r| r.get(0))
                    .map_err(|_| not_backup())?;
                if version == 0 || tracks == 0 {
                    return Err(not_backup());
                }
                if version > SCHEMA_VERSION {
                    return Err(Error::InvalidEdit(
                        "this backup is from a newer TuneOx: update TuneOx first".into(),
                    ));
                }
            }
            // Brings an older backup's schema up to date.
            let upgraded = Library::open(&work)?;
            let conn = &upgraded.conn;
            let has_files: i64 = conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'backup_file'",
                [],
                |r| r.get(0),
            )?;
            let mut files = Vec::new();
            if has_files > 0 {
                let mut stmt = conn.prepare("SELECT name, data FROM backup_file")?;
                files = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                drop(stmt);
                conn.execute_batch("DROP TABLE backup_file")?;
            }
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
            drop(upgraded);
            self.conn
                .restore(MAIN_DB, &work, None::<fn(rusqlite::backup::Progress)>)?;
            Ok(files)
        })();
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", work.display()));
        }
        files
    }

    /// The local date and time, as `2026-12-10 1405`, for naming backups.
    pub fn local_stamp(&self) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT strftime('%Y-%m-%d %H%M', 'now', 'localtime')",
            [],
            |r| r.get(0),
        )?)
    }
}
