//! Reads a stick's export.pdb and writes it again with TuneOx's writer, for
//! checking the writer against other readers:
//! `cargo run -p tuneox-pioneer --example pdb_rewrite -- in/export.pdb out/dir`
//! writes `out/dir/export.pdb` and `out/dir/exportExt.pdb`.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, out] = &args[..] else {
        eprintln!("usage: pdb_rewrite <export.pdb> <output dir>");
        std::process::exit(2);
    };
    let lib = tuneox_pioneer::pdb::read(input).expect("read");
    std::fs::create_dir_all(out).expect("mkdir");
    let dir = std::path::Path::new(out);
    std::fs::write(
        dir.join("export.pdb"),
        tuneox_pioneer::pdb_write::write_export(&lib),
    )
    .expect("write");
    std::fs::write(
        dir.join("exportExt.pdb"),
        tuneox_pioneer::pdb_write::write_export_ext(),
    )
    .expect("write");
    println!(
        "{} tracks, {} playlists",
        lib.tracks.len(),
        lib.playlists.len()
    );
}
