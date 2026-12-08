use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tuneox_audio::{Engine, EngineEvent, MixerSettingsUpdate};
use tuneox_commands::{Analyzer, Context, Saver};
use tuneox_library::Library;

type Shared = Arc<Mutex<Context>>;

/// The window's app handle, for events from background threads.
static APP: OnceLock<AppHandle> = OnceLock::new();

/// The command contexts, or why the library couldn't be opened.
struct Core(Result<Contexts, String>);

#[derive(Clone)]
struct Contexts {
    /// Library work: imports, searches, edits.
    library: Shared,
    /// Deck and mixer commands, on their own library connection and sharing
    /// the audio engine, so a long import never holds up a deck.
    player: Shared,
    /// Names of the commands that go to `player`: every deck, mixer and
    /// preview command, including the ones that also save to the library.
    player_commands: Arc<HashSet<&'static str>>,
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
    let ctx = if contexts.player_commands.contains(name.as_str()) {
        contexts.player
    } else {
        contexts.library
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut ctx = ctx
            .lock()
            .map_err(|_| "the library is unavailable after an earlier crash".to_string())?;
        let events = app.clone();
        let command = name.clone();
        ctx.set_progress(move |p| {
            let _ = events.emit(
                "tuneox://progress",
                json!({ "command": command, "stage": p.stage, "done": p.done, "total": p.total }),
            );
        });
        let result = tuneox_commands::run_json(&mut ctx, &name, input).map_err(|e| e.to_string());
        ctx.set_progress(|_| {});
        result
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
        if let Some(app) = APP.get() {
            let _ = app.emit("tuneox://save-failed", failure);
        }
    })
    .map_err(|e| e.to_string())?;
    player = player.with_saver(saver);
    // TuneOx's own analysis runs on background threads, off the command lock.
    library = library.with_analyzer(Analyzer::start(&path).map_err(|e| e.to_string())?);
    let player_commands = tuneox_commands::catalog()
        .into_iter()
        .filter(|c| c.player)
        .map(|c| c.name)
        .collect();
    Ok(Contexts {
        library: Arc::new(Mutex::new(library)),
        player: Arc::new(Mutex::new(player)),
        player_commands: Arc::new(player_commands),
    })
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
        .invoke_handler(tauri::generate_handler![run_command])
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
        });
}
