# rekordbox 7.3: OneLibrary writer and "make Device Library and OneLibrary the same"

How rekordbox 7.3.0.0379 writes `exportLibrary.db` and reconciles a stick that has both USB formats. Written 2026-12-08 from a Ghidra pass through REA on the arm64 slice (SHA-256 `c5e06a0b…f5777`). The raw evidence bundle and the decompiled routine are in `.re/audit-2026-12-08/rb73/` (gitignored); this note is the summary in our own words.

**Confidence.** The class/function names and call order are observed. What each step does is inferred from names, call arguments and the UI strings next to them; nothing was run against a real stick. Treat the "what TuneOx should do" section as a design choice informed by this, not a copy of rekordbox's behavior.

## Where the code lives

- `db::DevSqliteDBController` (source file `rekordboxDevSqliteDB.cpp`) is the OneLibrary database layer: about 450 methods. Its nested `DevDBTables` types match the 22 tables in [usb-export.md](usb-export.md) one to one (`Album` … `Sort`, plus `HotCueBankList`/`HotCueBankListCUE`, `MyTagContent`, `HistoryContent`, `RecommendedLike`).
- `createTables` builds each `CREATE TABLE` from column-name strings held in the controller object, so the schema isn't readable as string literals. The schema from a real export (usb-export.md) remains our reference.
- The method list also tells us which fields rekordbox edits in place on a stick (`modifyBPM`, `modifyCueColor`, `modifyHotCueAutoLoad`, `modifyRating`, `modifyMyTagName`, `updateActiveCensor*`, `updateSamplerGain`, …) and which repairs it runs (`repairPlaylistTrackOrder`, `repairHistoryOrder`, `repairMyTagOrder`, `fixPlaylistTracksOrder`, `normalizeAllContentPathAndFilename`). Those repairs are a hint that real sticks end up with broken orderings; TuneOx's reader should tolerate them.
- `db::DeviceMasterDBController` is the stick as a whole, and `LibraryUnificationWindowManager` is the UI for the 7.3 merge. `PlaylistSyncManager` handles the older per-device playlist sync settings (and iTunes sync), including `mergeDevLibClassicToDevLibPlus`.

## The 7.3 merge ("Make Device Library and OneLibrary the same")

UI text in the binary describes it as overwriting the stick's playlists from rekordbox so that both formats show the same state, and offers "Convert to OneLibrary" for sticks that only have a Device Library.

The window gathers three lists, each in three versions: playlists, histories and hot cue bank lists, as found in the Device Library (`getDevLib*`), as found in OneLibrary (`getOneLib*`), and a suggested pick (`getRecommendLib*`). The user ticks which versions to keep, giving the "final" lists (`getFinal*`). `countDuplicatePlaylistPairs` and `addLabelToListItemNameIfNeed` suggest that when both formats have a playlist with the same name and different contents, the user keeps both and the names get a label. `listStorageLimitCheck` runs before writing. `autoUnification` / `forcedAutoUnification` skip the window.

The merge itself (`DeviceMasterDBController::unificateDeviceDB`, run on a background thread with progress) does this, in order:

1. Load the stick's collection and copy artwork files across.
2. Create a backup root folder in the **rekordbox collection**, recreate the parent folders, and import every kept playlist into it (`importDevicePlaylistForUnification`). Hot cue bank lists get the same treatment (`backupHCBList`), and kept histories go in through `importHistoryForUnification`. Histories are handled in batches near 999.
3. Record which side each kept playlist came from (Device Library / OneLibrary / other); this is only analytics.
4. **Clear the whole OneLibrary database** (`clearAllData`) and rewrite it from the stick's collection (`copyLibraryData`), then rebuild the list indexes.
5. Run `PRAGMA wal_checkpoint(FULL)` on both databases, so nothing is left only in a `-wal` file when the stick is pulled.

So rekordbox doesn't reconcile the two formats record by record. It pulls the user's chosen device-side playlists back into the computer library, then regenerates OneLibrary in full from one source of truth.

## What TuneOx should do

- Treat the TuneOx library as the only source of truth. Each export writes **both** formats from it in full (or a full rewrite of the changed lists), never one format from the other.
- Before overwriting a stick that already has playlists or history TuneOx didn't write, offer a "bring these back into my library" step: list Device Library and OneLibrary playlists side by side, flag same-name pairs with different contents, import the picks into a dated folder. That covers what rekordbox's merge window is for without a sync engine.
- Import stick history (players write it to the stick) into TuneOx's history on the same step.
- Finish every write with a full WAL checkpoint and close, so no `-wal`/`-shm` stays behind (matches the observation in usb-export.md).
- The stick reader must survive the orderings rekordbox repairs: gaps or duplicates in `sequenceNo` / track order.

## The Device Library side (`export.pdb`)

Traced from every reference to the `export.pdb` / `exportExt.pdb` path strings (Ghidra via REA, then mapped to symbols):

- There is no PDB writer in rekordbox's own code. The stick's Device Library is opened by `rekordboxDBController::startupDeviceDB`, the same controller class rekordbox uses for its own collection, through a small wrapper layer (`dsqlOpenDeviceDB`, `dsqlCloseDeviceDB`, `dsqlInsertLeftBuf_*`, `dsqlGetSortCategory`, 18 functions in all). `dsql` is DeviceSQL, the embedded database engine whose file format the PDB is. The page layout comes from that engine, linked into the binary without symbols, so rekordbox's code says nothing about the bytes on disk.
- Other code only checks the files: free-space checks before export (`isEnoughDeviceAvailSize`), write-access checks, deletion (`deleteDeviceDBFile`), and the merge pre-step (`preProcessForMergingDB`). Opening runs a "broken DB indicator file" check first, so rekordbox leaves a marker on sticks it considers corrupt.
- `DeviceMasterDBController` is the OneLibrary side itself: it derives from `DevSqliteDBController` (cross-checked by a second session). Internally rekordbox calls OneLibrary "Device Library Plus" (`_strDeviceLibraryPlus`; `PlaylistSyncManager::mergeDevLibClassicToDevLibPlus` = Device Library → OneLibrary). In the merge, `copyLibraryData(source, this)` rewrites OneLibrary from another `rekordboxDBController` held by the device object; which library that source is (the stick's Device Library through DeviceSQL, or the computer collection) wasn't pinned down. `execAutoMerageAllDeviceDB` / `mergeAllDevice*` (track, playlist, history, hot cue bank list, My Tag, colour, image, sort/category) merge several device databases into OneLibrary. The `ExtData.edb` / `LocalData.edb` files (with `.backup*.edb` copies) are separate and weren't traced.
- `preProcessForMergingDB` is the "import library from a stick" path: it requires both `export.pdb` and `exportExt.pdb`, checks free space, then merges into the local library on a thread.
- 7.3 adds a stick file not seen in the 7.2.19 reference export: **`rekordbox/exportSyncCore.db`**. Its references weren't traced (the Ghidra bridge hit its reply limit on that search); probably the bookkeeping for keeping the two formats aligned. Check for it on a stick exported by 7.3.
  - A strings pass (file offsets, no Ghidra) places it in two spots. One is the stick path table, next to `/export.pdb`, `/rekordbox/export.pdb` and `/rekordbox/exportLibrary.db`, so it's a file rekordbox expects on every stick. The other is the 7.3 merge's message block, next to the labels `OneLib`, `Merged`, `Backup during updates`, `DB corruption` and `DeviceLibBackupPreMerge`, the `wal_checkpoint(FULL)` statement, "Playlist Conflict" and "Updating USB storage device…". So it belongs to the merge/update flow, not to playback.
  - No `CREATE TABLE` for it exists in the main binary, and no bundled framework or dylib mentions it. Its schema is either built at runtime or it's a copy of another library file. A 7.3 stick (WALTER, copied to `.re/fixtures/stick-WALTER-7.3/`) has it at 172 KB. It has no SQLite header, so it's encrypted like `exportLibrary.db`; reading it needs the key. The same stick has `PIONEER/DeviceLibBackup/rbDevLibBaInfo_<pc id>.json`: a stick UUID, the filesystem, the backup zip name kept on the computer, separate `background_color` / `background_color_libplus` values, and `merged_device: 1` after the merge.
  - The only symbol with "export sync" in its name is `DatabaseMediator::enableTrialExportSync`, which points to sync tied to a trial plan. `backupDeviceLibrary` is the cloud upload (it uses an HTTP progress window), not the pre-merge backup.

What this means for TuneOx: the Device Library writer has to be our own implementation of the PDB page format, built from the published reader-side work (Deep Symmetry's analysis, rekordcrate) and checked byte-for-byte against real exports. rekordbox's code offers no shortcut here.

## Still unknown

- ~~What `exportSyncCore.db` holds~~ Answered: the same key, schema and rows as `exportLibrary.db`. Sticks from 7.2 don't have it, so players don't need it ([docs/specs/usb-export.md](../docs/specs/usb-export.md)).
- Whether the PDB is rewritten in full on each export or updated in place by the DeviceSQL engine.

- The rule behind the suggested pick (`getRecommendLib*`): newest, largest, or something else.
- How labels are added to duplicate names. The backup label strings are `DeviceLibBackupPreMerge` and "Backup during updates"; the folder layout is still unconfirmed.

## Stick limits (from 7.3 strings)

rekordbox enforces these on export and warns when it trims. TuneOx's exporter should apply the same caps, because players likely assume them:

- 10,000 tracks per playlist. Extra tracks are removed from the stick's copy of the playlist, with a warning.
- 1,000 lists/folders ("A maximum of 1,000 lists/folders can be saved").
- 999 history entries per stick.
- Filesystems named in the export code: FAT32, FAT16, FAT12, exFAT, HFS+. Path length and invalid-character checks exist ("Path exceeds the maximum limit", "Invalid characters").
- Quitting mid-export asks for confirmation ("Writing to the device…"), so the write isn't treated as atomic.
- What the `createNewList` type codes 2 and 4 are (probably playlist and hot cue bank list).
