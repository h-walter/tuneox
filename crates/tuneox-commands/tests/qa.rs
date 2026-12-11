//! Hands-on QA against a copy of a real library, for the parity checklist's
//! manual checks. Never point it at the library itself: it edits.
//!
//! ```sh
//! sqlite3 -readonly "file:$HOME/Library/Application Support/TuneOx/library.db?mode=ro" ".backup /tmp/qa.db"
//! TUNEOX_QA_LIBRARY=/tmp/qa.db cargo test --release -p tuneox-commands --test qa -- --ignored --nocapture
//! ```
//!
//! Decks use an offline (silent) engine, so this measures the command path
//! the desktop's deck commands take, not the audio device.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tuneox_audio::Engine;
use tuneox_commands::{Context, Saver, run_json};
use tuneox_library::Library;

fn qa_library() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("TUNEOX_QA_LIBRARY")?);
    let real = dirs_library();
    assert!(
        real.as_deref() != Some(path.as_path()),
        "TUNEOX_QA_LIBRARY must be a copy, not the library itself"
    );
    Some(path)
}

fn dirs_library() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join("Library/Application Support/TuneOx/library.db"))
}

/// Tracks whose files are on this machine: (id, path, seconds).
fn local_tracks(library: &Library) -> Vec<(i64, PathBuf, f64)> {
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let page = library.tracks(offset, 1000).unwrap();
        if page.is_empty() {
            return out;
        }
        offset += page.len() as u32;
        for t in page {
            let path = PathBuf::from(&t.info.path);
            if path.is_file() {
                out.push((t.id, path, t.info.duration_secs.unwrap_or(0.0)));
            }
        }
    }
}

fn run(ctx: &mut Context, name: &str, input: Value) -> Value {
    run_json(ctx, name, input).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn summary(times: &mut [Duration]) -> String {
    times.sort();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
    format!(
        "{} commands: p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
        times.len(),
        at(0.5),
        at(0.99),
        at(1.0)
    )
}

fn deck_context(path: &Path) -> (Context, Engine) {
    let engine = Engine::offline(48_000);
    let saver = Saver::start(path, Some(engine.clone()), |failure| {
        panic!("a deck save failed: {failure:?}")
    })
    .unwrap();
    let ctx = Context::new(Library::open(path).unwrap(), Some(path.to_path_buf()))
        .with_engine(engine.clone())
        .with_saver(saver);
    (ctx, engine)
}

fn render(engine: &Engine, seconds: f64) {
    let mut out = vec![0.0; (seconds * 48_000.0) as usize * 2];
    engine.render(&mut out);
}

/// A round of transport and cue commands on deck 1, each timed. The hot
/// cue on pad P is stored and deleted again, so it saves twice.
fn deck_round(ctx: &mut Context, engine: &Engine, rounds: usize, times: &mut Vec<Duration>) {
    for i in 0..rounds {
        let commands: [(&str, Value); 8] = [
            ("deck_play", json!({ "deck": 1 })),
            (
                "deck_seek",
                json!({ "deck": 1, "position_us": (i as i64 % 60) * 1_000_000 }),
            ),
            ("deck_beat_jump", json!({ "deck": 1, "beats": 4 })),
            (
                "deck_hot_cue",
                json!({ "deck": 1, "slot": 15, "action": "press" }),
            ),
            (
                "deck_hot_cue",
                json!({ "deck": 1, "slot": 15, "action": "release" }),
            ),
            ("deck_hot_cue_delete", json!({ "deck": 1, "slot": 15 })),
            ("deck_pause", json!({ "deck": 1 })),
            ("mixer_set", json!({ "crossfader": (i % 3) as f64 - 1.0 })),
        ];
        for (name, input) in commands {
            let started = Instant::now();
            run(ctx, name, input);
            times.push(started.elapsed());
            render(engine, 0.005);
        }
    }
}

/// D01, I02, V03: load-to-playable, and deck command latency with the
/// library write-locked and under analysis and import load.
#[test]
#[ignore = "needs TUNEOX_QA_LIBRARY"]
fn deck_latency_under_load() {
    let Some(path) = qa_library() else { return };
    let (mut ctx, engine) = deck_context(&path);
    let tracks = local_tracks(&ctx.library);
    assert!(!tracks.is_empty(), "no track files on this machine");

    // D01: how soon a loaded track plays, on the longest MP3s.
    let mut mp3s: Vec<_> = tracks
        .iter()
        .filter(|t| {
            t.1.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
        })
        .collect();
    mp3s.sort_by(|a, b| b.2.total_cmp(&a.2));
    for (id, file, secs) in mp3s.iter().take(5) {
        let started = Instant::now();
        run(&mut ctx, "deck_load", json!({ "deck": 1, "track_id": id }));
        let returned = started.elapsed();
        run(&mut ctx, "deck_play", json!({ "deck": 1 }));
        while engine.deck(1).unwrap().position_us == 0
            && started.elapsed() < Duration::from_secs(10)
        {
            render(&engine, 0.002);
        }
        let playing = started.elapsed();
        engine
            .wait_until_loaded(1, Duration::from_secs(30))
            .unwrap();
        let decoded = started.elapsed();
        run(&mut ctx, "deck_pause", json!({ "deck": 1 }));
        eprintln!(
            "D01 load {:.0} s MP3: deck_load returns in {:.1} ms, plays after {:.1} ms, fully decoded after {:.0} ms ({})",
            secs,
            returned.as_secs_f64() * 1e3,
            playing.as_secs_f64() * 1e3,
            decoded.as_secs_f64() * 1e3,
            file.file_name().unwrap().to_string_lossy()
        );
    }

    let (id, _, _) = tracks.iter().find(|t| t.2 > 90.0).unwrap_or(&tracks[0]);
    run(&mut ctx, "deck_load", json!({ "deck": 1, "track_id": id }));
    engine
        .wait_until_loaded(1, Duration::from_secs(30))
        .unwrap();

    let mut times = Vec::new();
    deck_round(&mut ctx, &engine, 20, &mut times);
    eprintln!("baseline     {}", summary(&mut times));

    // I02: another connection holds the write lock, as an import does.
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut times = Vec::new();
    deck_round(&mut ctx, &engine, 40, &mut times);
    eprintln!("I02 locked   {}", summary(&mut times));
    // A cue edit is still queued (the lock holds it). Loading another
    // track doesn't wait for it; reloading that track waits for the lock.
    run(
        &mut ctx,
        "deck_hot_cue",
        json!({ "deck": 1, "slot": 15, "action": "press" }),
    );
    let other = tracks.iter().find(|t| t.0 != *id).unwrap().0;
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        lock.execute_batch("COMMIT").unwrap();
    });
    for (what, track) in [("another track", other), ("the edited track", *id)] {
        let started = Instant::now();
        run(
            &mut ctx,
            "deck_load",
            json!({ "deck": 2, "track_id": track }),
        );
        eprintln!(
            "I02 deck_load of {what} with a cue save queued behind a 2 s lock: {:.1} ms",
            started.elapsed().as_secs_f64() * 1e3
        );
    }
    release.join().unwrap();
    ctx.flush_saves();
    run(
        &mut ctx,
        "deck_hot_cue_delete",
        json!({ "deck": 1, "slot": 15 }),
    );
    ctx.flush_saves();

    // V03: analysis on every core but one, and an import-like writer
    // rewriting every track's row (and its search index) back to back.
    let stop = Arc::new(AtomicBool::new(false));
    let cores = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .saturating_sub(1)
        .max(1);
    let mut load = Vec::new();
    for t in 0..cores {
        let files: Vec<PathBuf> = tracks
            .iter()
            .skip(t)
            .step_by(cores)
            .map(|t| t.1.clone())
            .collect();
        let stop = stop.clone();
        load.push(std::thread::spawn(move || {
            for file in files.iter().cycle() {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let _ = tuneox_audio::analyze_file(file);
            }
        }));
    }
    let writes = {
        let (stop, path) = (stop.clone(), path.clone());
        std::thread::spawn(move || {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.busy_timeout(Duration::from_secs(60)).unwrap();
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                conn.execute_batch("BEGIN IMMEDIATE; UPDATE track SET title = title; COMMIT;")
                    .unwrap();
                n += 1;
            }
            n
        })
    };
    std::thread::sleep(Duration::from_secs(2));
    let mut times = Vec::new();
    deck_round(&mut ctx, &engine, 80, &mut times);
    stop.store(true, Ordering::Relaxed);
    let rewrites = writes.join().unwrap();
    for t in load {
        t.join().unwrap();
    }
    eprintln!(
        "V03 loaded   {} ({cores} analysis threads, {rewrites} whole-library rewrites)",
        summary(&mut times)
    );
    ctx.flush_saves();
    let p99 = times[(times.len() - 1) * 99 / 100];
    assert!(p99 < Duration::from_millis(10), "p99 {p99:?} under load");
}

/// I12: with a library served the way the app serves it, the `tuneox`
/// CLI's commands go to that process: a deck it loads is the app's deck.
#[test]
#[ignore = "needs TUNEOX_QA_LIBRARY and a built tuneox CLI"]
fn the_cli_drives_the_app_serving_the_library() {
    use std::sync::Mutex;
    use tuneox_commands::host::{self, Runner};
    let Some(path) = qa_library() else { return };
    let cli = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/tuneox");
    assert!(
        cli.is_file(),
        "build it: cargo build --release -p tuneox-cli"
    );
    let (ctx, engine) = deck_context(&path);
    let id = local_tracks(&ctx.library)[0].0;
    let app = Arc::new(Mutex::new(ctx));
    host::serve(
        &path,
        Arc::new(
            move |name: &str, input: Value, progress: host::ProgressFn| {
                app.lock().unwrap().run(name, input, progress)
            },
        ),
    )
    .unwrap();
    let started = Instant::now();
    let out = std::process::Command::new(&cli)
        .args([
            "run",
            "deck_load",
            &json!({ "deck": 1, "track_id": id }).to_string(),
        ])
        .env("TUNEOX_LIBRARY", &path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    eprintln!(
        "I12 `tuneox run deck_load` through the app's socket: {:.0} ms",
        started.elapsed().as_secs_f64() * 1e3
    );
    assert_eq!(
        engine.deck(1).unwrap().track_id,
        Some(id),
        "the serving process's deck has it"
    );
    let _ = std::fs::remove_file(host::socket_path(&path));
}

/// A10: the app's background analysis (its worker threads) over every local
/// track of the copy. Clear the copy's `analysis_dir` first so none is skipped.
#[test]
#[ignore = "needs TUNEOX_QA_LIBRARY"]
fn background_analysis_throughput() {
    let Some(path) = qa_library() else { return };
    let analyzer = tuneox_commands::Analyzer::start(&path, None).unwrap();
    let mut ctx =
        Context::new(Library::open(&path).unwrap(), Some(path.clone())).with_analyzer(analyzer);
    let tracks = local_tracks(&ctx.library);
    let ids: Vec<i64> = tracks.iter().map(|t| t.0).collect();
    let hours: f64 = tracks.iter().map(|t| t.2).sum::<f64>() / 3600.0;
    let started = Instant::now();
    let queued = run(&mut ctx, "analyze_tracks", json!({ "ids": ids }))["count"]
        .as_u64()
        .unwrap();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let s = run(&mut ctx, "analysis_status", json!({}));
        if s["queued"] == 0 && s["running"] == 0 {
            let took = started.elapsed().as_secs_f64();
            eprintln!(
                "A10 {queued} tracks ({hours:.1} h of audio) in {took:.0} s: {:.0} tracks/min, {:.0}x real time, {} failed",
                queued as f64 * 60.0 / took,
                hours * 3600.0 / took,
                s["failed"]
            );
            assert!(s["done"].as_u64().unwrap() > 0);
            return;
        }
    }
}
