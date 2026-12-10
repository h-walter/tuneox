use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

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
    /// Long jobs that write to USB sticks, on a third library connection,
    /// so an export doesn't hold up browsing, waveforms or loading decks.
    background: Shared,
    /// Names of the commands that go to `player`: every deck, mixer and
    /// preview command, including the ones that also save to the library.
    player_commands: Arc<HashSet<&'static str>>,
    /// Commands that only read, so an outside caller running them doesn't
    /// make the window reload.
    reads: Arc<HashSet<&'static str>>,
    /// Commands that change the library, after which sticks are synced.
    edits: Arc<HashSet<&'static str>>,
}

/// Commands that run on [`Contexts::background`].
const BACKGROUND: [&str; 5] = [
    "export_usb",
    "add_to_device_playlist",
    "sync_usb_sticks",
    "import_usb_changes",
    "consolidate_tracks",
];

/// Commands that write sticks, so they don't sync sticks themselves.
const WRITE_STICKS: [&str; 2] = ["export_usb", "sync_usb_sticks"];

/// Edits that change nothing a stick holds, so they don't sync sticks: the
/// window runs some of them on its own (at launch, when a stick appears).
const NO_SYNC: [&str; 4] = [
    "analyze_tracks",
    "import_usb_history",
    "check_audio_quality",
    // Opening a stick mirrors its tracks into the library. Syncing after it
    // rewrote the stick, which reopened it: an endless loop.
    "import_usb_tracks",
];

/// How long after the last edit sticks are synced: edits made together
/// (a batch of tags, a run of cue changes) go to the stick in one go.
const SYNC_AFTER: Duration = Duration::from_secs(3);

/// Wakes the stick sync (see [`start_stick_sync`]).
static SYNC: OnceLock<mpsc::Sender<()>> = OnceLock::new();

impl Contexts {
    /// Runs a command on the context it belongs to, blocking until done.
    fn run(&self, name: &str, input: Value, mut progress: ProgressFn) -> Result<Value, String> {
        let background = BACKGROUND.contains(&name);
        let ctx = if background {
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
            .filter(|_| background)
            .and_then(|p| std::fs::File::open(p).ok());
        if background {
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
        if background {
            busy(Value::Null);
        }
        if out.is_ok()
            && self.edits.contains(name)
            && let Some(sync) = SYNC.get()
        {
            let _ = sync.send(());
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
    let saver = Saver::start(&path, engine, |failure| {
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
    library = library.with_analyzer(Analyzer::start(&path).map_err(|e| e.to_string())?);
    let background = Context::new(open()?, Some(path.clone()));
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
        edits: names(|c| {
            matches!(c.effect, Effect::Edit | Effect::Destructive)
                && !WRITE_STICKS.contains(&c.name)
                && !NO_SYNC.contains(&c.name)
        }),
    };
    start_stick_sync(&contexts);
    serve_library(&path, &contexts);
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

/// Keeps sticks TuneOx exported to up to date: a few seconds after the last
/// edit, each plugged-in stick this library exported to is exported to
/// again, which rewrites its library and copies only new audio. Sticks it
/// didn't write, or that another library wrote, are left alone.
fn start_stick_sync(contexts: &Contexts) {
    let (tx, rx) = mpsc::channel::<()>();
    if SYNC.set(tx).is_err() {
        return;
    }
    let contexts = contexts.clone();
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            // Wait for the edits to stop.
            while rx.recv_timeout(SYNC_AFTER).is_ok() {}
            let devices = contexts.run("list_devices", json!({}), Box::new(|_| {}));
            let sticks = devices
                .ok()
                .and_then(|d| d.get("devices").cloned())
                .and_then(|d| serde_json::from_value::<Vec<Value>>(d).ok())
                .unwrap_or_default();
            for stick in sticks.iter().filter(|d| d["tuneox"] == true) {
                let Some(path) = stick["path"].as_str() else {
                    continue;
                };
                match contexts.run("sync_usb_sticks", json!({ "path": path }), Box::new(|_| {})) {
                    Ok(out) => {
                        if let Some(app) = APP.get()
                            && out["sticks"][0]["export"].is_object()
                        {
                            let _ = app.emit("tuneox://stick-synced", json!({ "path": path }));
                        }
                    }
                    Err(e) => eprintln!("couldn't sync {path}: {e}"),
                }
            }
        }
    });
}

/// Forwards engine events to the window.
fn forward_events(app: &AppHandle, engine: &Engine) {
    let app = app.clone();
    engine.on_event(move |event| {
        let _ = match event {
            EngineEvent::Deck(deck) => app.emit("tuneox://deck", deck),
            EngineEvent::Mixer(mixer) => app.emit("tuneox://mixer", mixer),
            EngineEvent::Preview(preview) => app.emit("tuneox://preview", preview),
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
                && let Some(socket) = SERVING.get()
            {
                let _ = std::fs::remove_file(socket);
            }
        });
}
