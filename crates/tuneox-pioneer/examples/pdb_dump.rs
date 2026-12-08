//! Prints what's in a Device Library export: `cargo run -p tuneox-pioneer --example pdb_dump -- <export.pdb>`
fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: pdb_dump <export.pdb>");
    let lib = tuneox_pioneer::pdb::read(&path).unwrap();
    println!(
        "{} tracks, {} playlists",
        lib.tracks.len(),
        lib.playlists.len()
    );
    for t in lib.tracks.iter().take(5) {
        println!(
            "  {:?} – {} | {:?} {:?} {:?} | {}",
            t.artist, t.title, t.bpm, t.key, t.genre, t.path
        );
        println!("    anlz {:?}", t.analysis_path);
    }
    for p in &lib.playlists {
        println!(
            "  [{}<-{}] {}{} ({} tracks)",
            p.id,
            p.parent_id,
            if p.is_folder { "📁 " } else { "" },
            p.name,
            p.track_ids.len()
        );
    }
    for h in &lib.histories {
        println!(
            "  history {} {} ({} tracks)",
            h.id,
            h.name,
            h.track_ids.len()
        );
    }
}
