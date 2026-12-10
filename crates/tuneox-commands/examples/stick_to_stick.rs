//! End-to-end check of USB export: reads a rekordbox stick (never writing to
//! it), builds a scratch TuneOx library from it with the same playlists, then
//! exports chosen playlists to another folder or mounted image.
//!
//! `cargo run -p tuneox-commands --example stick_to_stick -- <source stick> <scratch library.db> <target> [playlist name…]`

use tuneox_commands::{
    Command, Context, ExportUsb, ExportUsbInput, ImportUsbTracks, ImportUsbTracksInput,
};
use tuneox_core::PlaylistKind;
use tuneox_library::Library;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, source, db, target, names @ ..] = &args[..] else {
        eprintln!("usage: stick_to_stick <source stick> <scratch library.db> <target> [playlist…]");
        std::process::exit(2);
    };
    let stick =
        tuneox_pioneer::pdb::read(format!("{source}/PIONEER/rekordbox/export.pdb")).unwrap();
    let mut ctx = Context::new(Library::open(db).unwrap(), None);
    let ids = ImportUsbTracks::run(
        &mut ctx,
        ImportUsbTracksInput {
            path: source.clone(),
            track_ids: stick.tracks.iter().map(|t| t.id).collect(),
        },
    )
    .unwrap()
    .track_ids;
    let library_id =
        |stick_id: u32| ids[stick.tracks.iter().position(|t| t.id == stick_id).unwrap()];

    let import = ctx.library.import("stick-playlists", source).unwrap();
    let mut wanted = Vec::new();
    for (n, p) in stick.playlists.iter().filter(|p| !p.is_folder).enumerate() {
        let kind = PlaylistKind::Playlist;
        let id = import
            .upsert_playlist(&p.id.to_string(), None, &p.name, kind, n as u32, None)
            .unwrap()
            .written()
            .unwrap()
            .id;
        let tracks: Vec<_> = p.track_ids.iter().map(|&t| library_id(t)).collect();
        import.replace_playlist_tracks(id, &tracks).unwrap();
        if names.is_empty() || names.contains(&p.name) {
            wanted.push(id);
        }
    }
    import.commit().unwrap();

    let out = ExportUsb::run(
        &mut ctx,
        ExportUsbInput {
            path: target.clone(),
            playlist_ids: Some(wanted),
            replace_existing: false,
            newer_players: None,
            dry_run: false,
        },
    )
    .unwrap();
    println!("{out:#?}");
}
