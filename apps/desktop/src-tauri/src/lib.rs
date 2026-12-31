use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tuneox_audio::{Engine, EngineEvent, MixerSettingsUpdate};
use tuneox_commands::host::{self, ProgressFn, Runner};
use tuneox_commands::{Analyzer, Context, Effect, Saver};
use tuneox_library::Library;

mod agent;

type Shared = Arc<Mutex<Context>>;

/// The window's app handle, for events from background threads.
static APP: OnceLock<AppHandle> = OnceLock::new();

/// The socket this process serves the library on, removed when it quits.
static SERVING: OnceLock<std::path::PathBuf> = OnceLock::new();

/// The command contexts, or why the library couldn't be opened.
pub(crate) struct Core(Result<Contexts, String>);

#[derive(Clone)]
pub(crate) struct Contexts {
    /// Library work: imports, searches, edits.
    library: Shared,
    /// Deck and mixer commands, on their own library connection and sharing
    /// the audio engine, so a long import never holds up a deck.
    player: Shared,
    /// Long jobs that write to USB sticks or read many audio files, on a
    /// third library connection, so they don't hold up browsing, waveforms
    /// or loading decks.
    background: Shared,
    /// Names of the commands that go to `player`: every deck, mixer and
    /// preview command, including the ones that also save to the library.
    player_commands: Arc<HashSet<&'static str>>,
    /// Commands that only read, so an outside caller running them doesn't
    /// make the window reload.
    reads: Arc<HashSet<&'static str>>,
    /// The library file; app data such as the assistant's chat sits beside it.
    pub(crate) path: Arc<std::path::PathBuf>,
}

/// Commands that run on [`Contexts::background`].
const BACKGROUND: [&str; 6] = [
    "export_usb",
    "save_to_stick",
    "add_to_device_playlist",
    "sync_usb_sticks",
    "import_usb_changes",
    "consolidate_tracks",
];

/// Commands that read audio files for a while, run on
/// [`Contexts::background`] (without the busy notice) so the decks' track
/// data, waveforms and cues never wait behind them on the library lock.
const OFF_LIBRARY: [&str; 1] = ["check_audio_quality"];

impl Contexts {
    /// Runs a command on the context it belongs to, blocking until done.
    fn run(&self, name: &str, input: Value, mut progress: ProgressFn) -> Result<Value, String> {
        // A long poll: answered without taking a context's lock.
        if name == "subscribe_events" {
            return tuneox_commands::events::run_json(input);
        }
        // These look at the newest edit, which may be a cue still on its way
        // from a deck. Waited for without the player's lock: decks play on.
        if matches!(name, "undo" | "redo" | "list_history_of_edits") {
            let saves = self.player.lock().ok().and_then(|p| p.pending_saves());
            if let Some(saves) = saves {
                saves.wait();
            }
        }
        let background = BACKGROUND.contains(&name);
        // The Export window's size check: quick, and it writes nothing.
        let dry_run = input.get("dry_run").and_then(Value::as_bool) == Some(true);
        let writes = background && !dry_run;
        let ctx = if background || OFF_LIBRARY.contains(&name) {
            &self.background
        } else if self.player_commands.contains(name) {
            &self.player
        } else {
            &self.library
        };
        // While a stick is being written, the window shows it and says why
        // loading from that stick is slow.
        let stick = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string);
        // An open handle on the stick makes macOS refuse to eject it while
        // it's written, naming TuneOx as the app using it.
        let _hold = stick
            .as_ref()
            .filter(|_| writes)
            .and_then(|p| std::fs::File::open(p).ok());
        if writes {
            let command = name.to_string();
            let path = stick.clone();
            let mut report = progress;
            progress = Box::new(move |p| {
                busy(
                    json!({ "command": command, "path": path, "stage": p.stage, "done": p.done, "total": p.total }),
                );
                report(p);
            });
            busy(
                json!({ "command": name, "path": stick, "stage": "starting", "done": 0, "total": 0 }),
            );
        }
        let out = ctx
            .lock()
            .map_err(|_| "the library is unavailable after an earlier crash".to_string())
            .and_then(|mut ctx| ctx.run(name, input, progress));
        if writes {
            busy(Value::Null);
        }
        out
    }
}

/// Runs any TuneOx command by name. The UI is a client of the same command
/// registry as the CLI and MCP server; progress arrives as
/// `tuneox://progress` events, deck, mixer and preview player state as
/// `tuneox://deck`, `tuneox://mixer` and `tuneox://preview`.
#[tauri::command]
async fn run_command(
    app: AppHandle,
    core: State<'_, Core>,
    name: String,
    input: Value,
) -> Result<Value, String> {
    let contexts = core.0.clone()?;
    tauri::async_runtime::spawn_blocking(move || {
        let command = name.clone();
        contexts.run(
            &name,
            input,
            Box::new(move |p| {
                let _ = app.emit(
                    "tuneox://progress",
                    json!({ "command": command, "stage": p.stage, "done": p.done, "total": p.total }),
                );
            }),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

fn open_contexts() -> Result<Contexts, String> {
    let path = Library::default_path().ok_or("no default library location on this OS")?;
    let open = || Library::open(&path).map_err(|e| e.to_string());
    let mut player = Context::new(open()?, Some(path.clone()));
    let mut library = Context::new(open()?, Some(path.clone()));
    // Started at launch so the window gets deck events from the start. It
    // returns at once; the device opens in the background.
    let engine = match player.engine() {
        Ok(engine) => Some(engine.clone()),
        Err(e) => {
            eprintln!("audio engine unavailable: {e}");
            None
        }
    };
    if let Some(engine) = &engine {
        library = library.with_engine(engine.clone());
    }
    // Deck edits save in the background so a deck never waits on SQLite;
    // a failed save resets the decks and tells the window.
    let saver = Saver::start(&path, engine.clone(), |failure| {
        eprintln!(
            "couldn't save {} on track {}: {}",
            failure.what, failure.track_id, failure.error
        );
        if let Some(app) = APP.get() {
            let _ = app.emit("tuneox://save-failed", failure);
        }
    })
    .map_err(|e| e.to_string())?;
    player = player.with_saver(saver);
    // TuneOx's own analysis runs on background threads, off the command lock.
    let analyzer = Analyzer::start(&path, engine.clone()).map_err(|e| e.to_string())?;
    // The player's too: loading a stick track on a deck queues its own waveforms.
    player = player.with_analyzer(analyzer.clone());
    library = library.with_analyzer(analyzer.clone());
    // The background's too: a stick copy waits for new tracks' analysis.
    let mut background = Context::new(open()?, Some(path.clone())).with_analyzer(analyzer.clone());
    if let Some(engine) = &engine {
        // Not for deck commands: so a stick's cue edits show on the decks.
        background = background.with_engine(engine.clone());
    }
    let catalog = tuneox_commands::catalog();
    let names = |keep: fn(&tuneox_commands::CommandInfo) -> bool| {
        Arc::new(catalog.iter().filter(|c| keep(c)).map(|c| c.name).collect())
    };
    let contexts = Contexts {
        library: Arc::new(Mutex::new(library)),
        player: Arc::new(Mutex::new(player)),
        background: Arc::new(Mutex::new(background)),
        player_commands: names(|c| c.player),
        reads: names(|c| c.effect == Effect::Read),
        path: Arc::new(path.clone()),
    };
    serve_library(&path, &contexts);
    // MIDI controllers drive the player like the window does.
    let midi = contexts.clone();
    tuneox_commands::midi::install(tuneox_commands::midi::MidiHost::start(
        move |name, input| midi.run(name, input, Box::new(|_| {})).ok(),
        Some(tuneox_commands::midi::store_path(&path)),
    ));
    Ok(contexts)
}

/// Serves the library to the CLI and MCP server while the app runs, so
/// they use this process instead of opening the database themselves. The
/// window hears `tuneox://library-changed` after each change they make.
fn serve_library(path: &std::path::Path, contexts: &Contexts) {
    let contexts = contexts.clone();
    let served = host::serve(
        path,
        Arc::new(move |name, input, progress| run_and_announce(&contexts, name, input, progress)),
    );
    match served {
        Ok(()) => {
            let _ = SERVING.set(host::socket_path(path));
        }
        Err(e) => eprintln!("not serving the library to the CLI and MCP server: {e}"),
    }
}

/// Runs a command for someone other than the window (the CLI, an MCP
/// client, the AI panel) and tells the window when it changed something.
pub(crate) fn run_and_announce(
    contexts: &Contexts,
    name: &str,
    input: Value,
    progress: ProgressFn,
) -> Result<Value, String> {
    let out = contexts.run(name, input, progress);
    if out.is_ok()
        && !contexts.reads.contains(name)
        && let Some(app) = APP.get()
    {
        let _ = app.emit("tuneox://library-changed", json!({ "command": name }));
    }
    out
}

/// Tells the window what a background job is doing (`null` when it's done).
fn busy(state: Value) {
    if let Some(app) = APP.get() {
        let _ = app.emit("tuneox://busy", state);
    }
}

/// The window's size in points, kept for the next launch. Not while it's
/// full screen or zoomed: that isn't a size someone chose.
static WINDOW_SIZE: Mutex<Option<(f64, f64)>> = Mutex::new(None);

/// Where the window's size is kept: beside the library.
fn window_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    let contexts = app.state::<Core>().0.as_ref().ok()?.path.clone();
    Some(contexts.with_file_name("window.json"))
}

/// Gives the window the size it had last time, cut to fit the screen.
fn restore_window_size(app: &AppHandle) {
    let saved = window_file(app)
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice::<(f64, f64)>(&b).ok());
    let (Some((mut width, mut height)), Some(window)) = (saved, app.get_webview_window("main"))
    else {
        return;
    };
    if let Ok(Some(screen)) = window.current_monitor() {
        let size = screen.size().to_logical::<f64>(screen.scale_factor());
        (width, height) = (width.min(size.width), height.min(size.height));
    }
    let _ = window.set_size(tauri::LogicalSize::new(width, height));
}

/// Forwards engine events to the window.
fn forward_events(app: &AppHandle, engine: &Engine) {
    let app = app.clone();
    engine.on_event(move |event| {
        let _ = match event {
            EngineEvent::Deck(deck) => app.emit("tuneox://deck", deck),
            EngineEvent::Mixer(mixer) => app.emit("tuneox://mixer", mixer),
            EngineEvent::Preview(preview) => app.emit("tuneox://preview", preview),
            EngineEvent::Levels(levels) => app.emit("tuneox://levels", levels),
        };
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let contexts = open_contexts();
    let engine = contexts.as_ref().ok().and_then(|c| {
        c.player
            .lock()
            .ok()
            .and_then(|ctx| ctx.running_engine().cloned())
    });

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Core(contexts))
        .manage(Arc::new(agent::Panel::default()))
        .setup(move |app| {
            let _ = APP.set(app.handle().clone());
            restore_window_size(app.handle());
            if let Some(engine) = &engine {
                forward_events(app.handle(), engine);
                // For testing without sound: TUNEOX_MUTED=1 starts with the
                // master volume at 0.
                if std::env::var_os("TUNEOX_MUTED").is_some_and(|v| v != "0") {
                    let _ = engine.set_mixer(MixerSettingsUpdate {
                        master_volume: Some(0.0),
                        ..Default::default()
                    });
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Resized(size) = event
                && !window.is_fullscreen().unwrap_or(false)
                && !window.is_maximized().unwrap_or(false)
                && let Ok(scale) = window.scale_factor()
                && let Ok(mut kept) = WINDOW_SIZE.lock()
            {
                let size = size.to_logical::<f64>(scale);
                *kept = Some((size.width, size.height));
            }
        })
        .invoke_handler(tauri::generate_handler![run_command, agent::agent])
        .build(tauri::generate_context!())
        .expect("error while building TuneOx")
        .run(|app, event| {
            // Deck edits still queued for the library are written before quitting.
            if let RunEvent::Exit = event
                && let Ok(contexts) = &app.state::<Core>().0
                && let Ok(player) = contexts.player.lock()
            {
                player.flush_saves();
            }
            if let RunEvent::Exit = event
                && let Some(size) = WINDOW_SIZE.lock().ok().and_then(|s| *s)
                && let Some(file) = window_file(app)
                && let Ok(json) = serde_json::to_vec(&size)
            {
                let _ = std::fs::write(file, json);
            }
            if let RunEvent::Exit = event
                && let Some(socket) = SERVING.get()
            {
                let _ = std::fs::remove_file(socket);
            }
        });
}
