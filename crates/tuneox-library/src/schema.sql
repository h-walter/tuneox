-- TuneOx library schema, version 4 (migrations from older versions are in lib.rs).
-- Positions are microseconds; per-beat tempos are BPM x 100; timestamps are
-- unix milliseconds.

CREATE TABLE track (
    id            INTEGER PRIMARY KEY,
    uuid          TEXT NOT NULL UNIQUE,
    path          TEXT NOT NULL UNIQUE,
    title         TEXT NOT NULL DEFAULT '',
    artist        TEXT,
    album         TEXT,
    genre         TEXT,
    label         TEXT,
    remixer       TEXT,
    comment       TEXT,
    musical_key   TEXT,
    bpm           REAL,
    duration_secs REAL,
    rating        INTEGER NOT NULL DEFAULT 0,
    color         TEXT,
    file_type     TEXT,
    sample_rate   INTEGER,
    bit_depth     INTEGER,
    bitrate       INTEGER,
    file_size     INTEGER,
    play_count    INTEGER NOT NULL DEFAULT 0,
    year          INTEGER,
    track_number  INTEGER,
    date_added    TEXT,
    auto_gain_db  REAL,
    -- Set once the track's cues / gain are edited in TuneOx; re-imports then keep them.
    cues_edited   INTEGER NOT NULL DEFAULT 0,
    gain_edited   INTEGER NOT NULL DEFAULT 0,
    -- Set once the track's tags (title, artist, …) are edited in TuneOx.
    meta_edited   INTEGER NOT NULL DEFAULT 0,
    -- Set once the track's beat grid is edited in TuneOx; its BPM follows it.
    grid_edited   INTEGER NOT NULL DEFAULT 0,
    -- Analysis leaves the BPM, key and grid alone; the grid can't be edited.
    analysis_locked INTEGER NOT NULL DEFAULT 0,
    -- Set once the track is pointed at a copy in the TuneOx folder; re-imports keep the path.
    path_edited   INTEGER NOT NULL DEFAULT 0,
    -- Removed from the collection: when it went to the trash (ms), or -1 once
    -- the trash was emptied (kept so a re-import doesn't bring it back).
    trashed_at    INTEGER,
    -- Folder holding this track's analysis files (ANLZ0000.DAT/.EXT/.2EX).
    analysis_dir  TEXT,
    composer      TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE INDEX track_bpm ON track (bpm);
CREATE INDEX track_key ON track (musical_key);

-- Where a track came from, so re-imports update instead of duplicating.
CREATE TABLE track_source (
    source         TEXT NOT NULL,   -- e.g. 'rekordbox'
    source_library TEXT NOT NULL,   -- e.g. rekordbox djmdProperty.DBID
    source_id      TEXT NOT NULL,   -- e.g. djmdContent.ID
    track_id       INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    PRIMARY KEY (source, source_library, source_id)
);

CREATE TABLE cue (
    id          INTEGER PRIMARY KEY,
    track_id    INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    hot_cue     INTEGER,            -- 0 = A ... 15 = P; NULL for memory cues
    start_us    INTEGER NOT NULL,
    end_us      INTEGER,            -- loop end; NULL for cue points
    color       INTEGER,
    comment     TEXT,
    active_loop INTEGER NOT NULL DEFAULT 0, -- memory loop that engages when reached
    source_kind INTEGER             -- raw kind from the import source, if any
);

CREATE INDEX cue_track ON cue (track_id);

CREATE TABLE beat_grid (
    track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    -- Its rekordbox analysis went missing, unreadable or empty on re-import.
    stale    INTEGER NOT NULL DEFAULT 0,
    beats    BLOB NOT NULL          -- tuneox_core::BeatGrid::to_bytes
);

CREATE TABLE playlist (
    id             INTEGER PRIMARY KEY,
    uuid           TEXT NOT NULL UNIQUE,
    parent_id      INTEGER REFERENCES playlist (id) ON DELETE CASCADE,
    position       INTEGER NOT NULL,
    name           TEXT NOT NULL,
    kind           TEXT NOT NULL,   -- 'folder' | 'playlist' | 'smart'
    color          INTEGER,         -- rekordbox's icon colours: 1 pink … 8 purple
    smart_rules    TEXT,
    source         TEXT,
    source_library TEXT,
    source_id      TEXT,
    -- Set once renamed, moved or its tracks changed in TuneOx; re-imports then keep it.
    edited         INTEGER NOT NULL DEFAULT 0,
    UNIQUE (source, source_library, source_id)
);

-- Imported playlists deleted in TuneOx, so re-imports don't bring them back.
CREATE TABLE playlist_tombstone (
    source         TEXT NOT NULL,
    source_library TEXT NOT NULL,
    source_id      TEXT NOT NULL,
    PRIMARY KEY (source, source_library, source_id)
);

CREATE TABLE playlist_track (
    playlist_id INTEGER NOT NULL REFERENCES playlist (id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    track_id    INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, position)
);

CREATE INDEX playlist_track_track ON playlist_track (track_id);

-- Where trashed tracks were in playlists, so restoring puts them back.
CREATE TABLE trash_entry (
    id          INTEGER PRIMARY KEY,  -- undo records only tables with one
    track_id    INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    playlist_id INTEGER NOT NULL REFERENCES playlist (id) ON DELETE CASCADE,
    position    INTEGER NOT NULL
);

-- TuneOx's own analysis, for tracks without rekordbox's: when it ran, what
-- failed, the loudness and the waveforms (records as tuneox_core::Waveform).
CREATE TABLE analysis (
    track_id           INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    analyzed_at        INTEGER NOT NULL,
    error              TEXT,
    loudness_lufs      REAL,
    three_band_preview BLOB,
    three_band_detail  BLOB,
    rgb_detail         BLOB,
    blue_detail        BLOB,
    -- Detected key and how clearly it won (0–1).
    musical_key        TEXT,
    key_confidence     REAL
);

-- TuneOx's audio embedding per track (little-endian f32s), for Track
-- Suggestion; also for tracks with rekordbox analysis.
CREATE TABLE IF NOT EXISTS track_embedding (
    track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    vector   BLOB NOT NULL
);

-- Stem levels a hot cue sets when it's pressed (rekordbox's Stem Cue).
CREATE TABLE IF NOT EXISTS stem_cue (
    track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    hot_cue  INTEGER NOT NULL,
    vocals   REAL NOT NULL,
    drums    REAL NOT NULL,
    bass     REAL NOT NULL,
    other    REAL NOT NULL,
    PRIMARY KEY (track_id, hot_cue)
);
CREATE TABLE IF NOT EXISTS tag_list (
    position INTEGER PRIMARY KEY,
    track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE
);

-- Phrases edited in TuneOx (JSON), used instead of rekordbox's.
CREATE TABLE IF NOT EXISTS track_phrase (
    track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    phrases  TEXT NOT NULL
);

-- EDIT mode: a track rearranged by beats (JSON), rendered on request.
CREATE TABLE IF NOT EXISTS track_edit (
    track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    edit     TEXT NOT NULL
);

-- Play history: sessions players recorded on sticks (history.rs).
CREATE TABLE history (
    id          INTEGER PRIMARY KEY,
    source      TEXT NOT NULL,
    name        TEXT NOT NULL,
    imported_at INTEGER NOT NULL
);

CREATE TABLE history_entry (
    history_id INTEGER NOT NULL REFERENCES history (id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    track_id   INTEGER REFERENCES track (id) ON DELETE SET NULL,
    title      TEXT NOT NULL,
    artist     TEXT NOT NULL,
    PRIMARY KEY (history_id, position)
);

-- My Tags (my_tags.rs): rekordbox's tag columns (Genre, Situation, ...)
-- and the tags in them, with the tracks each is on.
CREATE TABLE my_tag (
    id             INTEGER PRIMARY KEY,
    parent_id      INTEGER REFERENCES my_tag (id) ON DELETE CASCADE, -- NULL: a column
    position       INTEGER NOT NULL,
    name           TEXT NOT NULL,
    source         TEXT,
    source_library TEXT,
    source_id      TEXT,
    edited         INTEGER NOT NULL DEFAULT 0, -- changed in TuneOx: re-imports keep it
    UNIQUE (source, source_library, source_id)
);

-- Imported My Tags deleted in TuneOx, so re-imports don't bring them back.
CREATE TABLE my_tag_tombstone (
    source         TEXT NOT NULL,
    source_library TEXT NOT NULL,
    source_id      TEXT NOT NULL,
    PRIMARY KEY (source, source_library, source_id)
);

CREATE TABLE track_my_tag (
    track_id  INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    my_tag_id INTEGER NOT NULL REFERENCES my_tag (id) ON DELETE CASCADE,
    PRIMARY KEY (my_tag_id, track_id)
);

-- Library edits, newest last, each as an SQLite changeset so it can be
-- undone and redone (undo.rs).
CREATE TABLE edit_log (
    id      INTEGER PRIMARY KEY,
    command TEXT NOT NULL,
    made_at INTEGER NOT NULL,
    rows    INTEGER NOT NULL,
    undone  INTEGER NOT NULL DEFAULT 0,
    changes BLOB NOT NULL
);

-- Tags written into audio files, with the values they replaced, so undo
-- can put them back. Belongs to an edit_log row.
CREATE TABLE file_write (
    id       INTEGER PRIMARY KEY,
    edit_id  INTEGER,         -- edit_log.id; null while its command runs
    track_id INTEGER NOT NULL,
    path     TEXT NOT NULL,
    before   TEXT NOT NULL,   -- JSON: the tag values it replaced
    after    TEXT NOT NULL    -- JSON: the values it wrote
);
CREATE INDEX file_write_edit ON file_write (edit_id);

-- Edits staged for review, applied as one undo step (change_sets.rs).
CREATE TABLE change_set (
    id         INTEGER PRIMARY KEY,
    title      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    status     TEXT NOT NULL,   -- staged, applied, discarded, failed
    edit_id    INTEGER,         -- edit_log.id once applied
    error      TEXT
);
CREATE TABLE change_set_step (
    change_set_id INTEGER NOT NULL REFERENCES change_set (id) ON DELETE CASCADE,
    position      INTEGER NOT NULL,
    command       TEXT NOT NULL,
    input         TEXT NOT NULL,   -- JSON
    note          TEXT,            -- e.g. where an image came from
    unsure        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (change_set_id, position)
);

CREATE VIRTUAL TABLE track_search USING fts5 (
    title, artist, album, genre, label, remixer, comment,
    content = 'track', content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER track_search_insert AFTER INSERT ON track BEGIN
    INSERT INTO track_search (rowid, title, artist, album, genre, label, remixer, comment)
    VALUES (new.id, new.title, new.artist, new.album, new.genre, new.label, new.remixer, new.comment);
END;

CREATE TRIGGER track_search_delete AFTER DELETE ON track BEGIN
    INSERT INTO track_search (track_search, rowid, title, artist, album, genre, label, remixer, comment)
    VALUES ('delete', old.id, old.title, old.artist, old.album, old.genre, old.label, old.remixer, old.comment);
END;

CREATE TRIGGER track_search_update AFTER UPDATE ON track BEGIN
    INSERT INTO track_search (track_search, rowid, title, artist, album, genre, label, remixer, comment)
    VALUES ('delete', old.id, old.title, old.artist, old.album, old.genre, old.label, old.remixer, old.comment);
    INSERT INTO track_search (rowid, title, artist, album, genre, label, remixer, comment)
    VALUES (new.id, new.title, new.artist, new.album, new.genre, new.label, new.remixer, new.comment);
END;

CREATE TABLE track_check (
    track_id   INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    cutoff_hz  INTEGER,   -- where the sound stops; NULL: nothing above 11 kHz
    file_size  INTEGER,   -- the file measured; another size is checked again
    checked_at INTEGER NOT NULL
);
CREATE TABLE track_issue_dismissed (
    track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    issue    TEXT NOT NULL,
    PRIMARY KEY (track_id, issue)
);

-- Hot cue bank lists: named sets of pads to load onto a deck.
CREATE TABLE hot_cue_bank (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    source_id TEXT,  -- rekordbox's djmdHotCueBanklist.ID, if imported
    position  INTEGER NOT NULL
);
-- A bank's pads (0 = A … 15 = P), each a spot in a track.
CREATE TABLE hot_cue_bank_cue (
    bank_id  INTEGER NOT NULL REFERENCES hot_cue_bank (id) ON DELETE CASCADE,
    slot     INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    start_us INTEGER NOT NULL,
    end_us   INTEGER,
    color    INTEGER,
    comment  TEXT,
    PRIMARY KEY (bank_id, slot)
);

-- Censor regions (rekordbox's Active Censor): played backwards or muted.
CREATE TABLE censor (
    id        INTEGER PRIMARY KEY,
    track_id  INTEGER NOT NULL REFERENCES track (id) ON DELETE CASCADE,
    start_us  INTEGER NOT NULL,
    end_us    INTEGER NOT NULL,
    reverse   INTEGER NOT NULL,
    source_id TEXT   -- rekordbox's djmdActiveCensor.ID, if imported
);
CREATE INDEX censor_track ON censor (track_id);
-- Saved sampler sequencer patterns (JSON: bars, hits, the slots' tracks).
CREATE TABLE sequencer_pattern (
    id      INTEGER PRIMARY KEY,
    name    TEXT NOT NULL UNIQUE,
    pattern TEXT NOT NULL
);

-- Vocal regions TuneOx detected (JSON), for tracks without rekordbox's.
CREATE TABLE track_vocal (
    track_id INTEGER PRIMARY KEY REFERENCES track (id) ON DELETE CASCADE,
    regions  TEXT NOT NULL
);
