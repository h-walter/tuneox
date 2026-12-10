//! One process owns the library. While the desktop app runs, it serves the
//! command registry on a Unix socket beside the library file, and the CLI
//! and MCP server send their commands there, so an agent's edits show in
//! the app as they happen and nothing writes the database behind its back.
//! When the app isn't running they open the library themselves.
//!
//! The protocol is one JSON object per line. A request is `{"name", "input"}`;
//! the reply is any number of `{"progress": {stage, done, total}}` lines, then
//! `{"ok": output}` or `{"error": message}`. Only the user who owns the
//! library can connect (the socket is mode 0600).

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tuneox_library::Library;

use crate::{Command, Context, Progress};

pub type ProgressFn = Box<dyn FnMut(&Progress) + Send>;

/// Runs commands by name, wherever the library is: a [`Context`] in this
/// process, or [`Auto`], which uses the running app when there is one.
pub trait Runner {
    fn run(&mut self, name: &str, input: Value, progress: ProgressFn) -> Result<Value, String>;
}

impl Runner for Context {
    fn run(&mut self, name: &str, input: Value, progress: ProgressFn) -> Result<Value, String> {
        self.progress = progress;
        let out = crate::run_json(self, name, input).map_err(|e| e.to_string());
        self.set_progress(|_| {});
        out
    }
}

/// Where the app serving `library` listens.
pub fn socket_path(library: &Path) -> PathBuf {
    library.with_extension("sock")
}

/// A command to run, its input and where its progress goes; returns its output.
pub type Handler = dyn Fn(&str, Value, ProgressFn) -> Result<Value, String> + Send + Sync;

/// Serves commands for `library` on its socket, each connection on its own
/// thread, for as long as the process runs. Fails if another process already
/// serves it, or the socket can't be made.
pub fn serve(library: &Path, handler: Arc<Handler>) -> io::Result<()> {
    let path = socket_path(library);
    if UnixStream::connect(&path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "another TuneOx is already serving this library",
        ));
    }
    let _ = std::fs::remove_file(&path); // left behind by a crash
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let handler = Arc::clone(&handler);
            std::thread::spawn(move || {
                let _ = connection(stream, &*handler);
            });
        }
    });
    Ok(())
}

fn connection(stream: UnixStream, handler: &Handler) -> io::Result<()> {
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    for line in BufReader::new(stream).lines() {
        let reply = match serde_json::from_str::<Value>(&line?) {
            Ok(request) => {
                let name = request["name"].as_str().unwrap_or_default().to_string();
                let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
                let progress_to = Arc::clone(&writer);
                let progress: ProgressFn = Box::new(move |p| {
                    let _ = send(
                        &progress_to,
                        &json!({ "progress": { "stage": p.stage, "done": p.done, "total": p.total } }),
                    );
                });
                // Answered here: a long poll mustn't hold the app's library lock.
                let out = if name == crate::SubscribeEvents::NAME {
                    crate::events::run_json(input)
                } else {
                    handler(&name, input, progress)
                };
                match out {
                    Ok(output) => json!({ "ok": output }),
                    Err(e) => json!({ "error": e }),
                }
            }
            Err(e) => json!({ "error": format!("not a TuneOx request: {e}") }),
        };
        send(&writer, &reply)?;
    }
    Ok(())
}

fn send(writer: &Mutex<UnixStream>, message: &Value) -> io::Result<()> {
    let mut stream = writer.lock().unwrap_or_else(|e| e.into_inner());
    writeln!(stream, "{message}")
}

#[derive(Debug)]
pub enum RemoteError {
    /// No app is serving the library; nothing was sent.
    NotRunning,
    /// The app went away after the command was sent: it may or may not
    /// have run.
    Lost(io::Error),
    /// The command ran and failed.
    Failed(String),
}

/// Runs one command in the app serving `library`, on a fresh connection.
pub fn call(
    library: &Path,
    name: &str,
    input: Value,
    mut progress: ProgressFn,
) -> Result<Value, RemoteError> {
    let stream = UnixStream::connect(socket_path(library)).map_err(|_| RemoteError::NotRunning)?;
    let mut writer = stream.try_clone().map_err(RemoteError::Lost)?;
    writeln!(writer, "{}", json!({ "name": name, "input": input })).map_err(RemoteError::Lost)?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(RemoteError::Lost)? == 0 {
            return Err(RemoteError::Lost(io::ErrorKind::UnexpectedEof.into()));
        }
        let reply: Value =
            serde_json::from_str(&line).map_err(|e| RemoteError::Lost(io::Error::other(e)))?;
        if let Some(p) = reply.get("progress") {
            progress(&Progress {
                stage: p["stage"].as_str().unwrap_or_default(),
                done: p["done"].as_u64().unwrap_or(0),
                total: p["total"].as_u64().unwrap_or(0),
            });
        } else if let Some(e) = reply.get("error") {
            return Err(RemoteError::Failed(
                e.as_str().unwrap_or_default().to_string(),
            ));
        } else {
            return Ok(reply.get("ok").cloned().unwrap_or(Value::Null));
        }
    }
}

/// Runs each command in the app when it's running, else on the library
/// directly. Decides per command, so a long-lived MCP server moves to the
/// app when it opens and back when it quits.
pub struct Auto {
    path: PathBuf,
    /// Opened the first time the app isn't there; closed once it is.
    local: Option<Context>,
}

impl Auto {
    pub fn new(path: PathBuf) -> Self {
        Self { path, local: None }
    }
}

impl Runner for Auto {
    fn run(&mut self, name: &str, input: Value, progress: ProgressFn) -> Result<Value, String> {
        // `progress` is needed again if the app isn't there, so hand the
        // remote call a forwarder.
        let progress = Arc::new(Mutex::new(progress));
        let forward = Arc::clone(&progress);
        let remote: ProgressFn = Box::new(move |p| (forward.lock().unwrap())(p));
        match call(&self.path, name, input.clone(), remote) {
            Ok(output) => {
                self.local = None;
                Ok(output)
            }
            Err(RemoteError::Failed(e)) => {
                self.local = None;
                Err(e)
            }
            Err(RemoteError::Lost(e)) => Err(format!(
                "TuneOx quit while running {name} ({e}); check whether it finished before running it again"
            )),
            Err(RemoteError::NotRunning) => {
                if self.local.is_none() {
                    let library = Library::open(&self.path).map_err(|e| e.to_string())?;
                    self.local = Some(Context::new(library, Some(self.path.clone())));
                }
                let local: ProgressFn = Box::new(move |p| (progress.lock().unwrap())(p));
                self.local
                    .as_mut()
                    .expect("just opened")
                    .run(name, input, local)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_go_to_the_app_while_it_serves_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("library.db");
        let mut cli = Auto::new(path.clone());
        let noop = || -> ProgressFn { Box::new(|_| {}) };

        // No app: the CLI opens the library itself.
        let made = cli
            .run("create_playlist", json!({ "name": "Local" }), noop())
            .unwrap();
        assert_eq!(made["name"], "Local");
        assert!(cli.local.is_some());

        // The app starts and serves it: the next command runs there, with
        // its progress and errors coming back.
        let app = Arc::new(Mutex::new(Context::new(
            Library::open(&path).unwrap(),
            None,
        )));
        let served = Arc::clone(&app);
        let handler: Arc<Handler> = Arc::new(move |name, input, progress| {
            served.lock().unwrap().run(name, input, progress)
        });
        serve(&path, Arc::clone(&handler)).unwrap();
        assert!(
            serve(&path, handler).is_err(),
            "a second app doesn't take over the socket"
        );
        let got = cli
            .run("create_playlist", json!({ "name": "Via app" }), noop())
            .unwrap();
        assert!(cli.local.is_none(), "the CLI let go of the library");
        let names: Vec<_> = app
            .lock()
            .unwrap()
            .library
            .playlists()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Local", "Via app"]);
        assert_eq!(got["name"], "Via app");
        let err = cli.run("no_such_command", json!({}), noop()).unwrap_err();
        assert!(err.contains("unknown command"), "{err}");

        // A socket file left by a crashed app doesn't stop the CLI.
        drop(app);
        std::fs::remove_file(socket_path(&path)).unwrap();
        std::fs::write(socket_path(&path), "").unwrap();
        assert!(matches!(
            call(&path, "library_summary", json!({}), noop()),
            Err(RemoteError::NotRunning)
        ));
        cli.run("library_summary", json!({}), noop()).unwrap();
    }

    #[test]
    fn subscribers_hear_changes_made_through_the_app() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("library.db");
        let app = Arc::new(Mutex::new(Context::new(
            Library::open(&path).unwrap(),
            None,
        )));
        // The app's handler holds the library lock while it runs a command,
        // as the desktop does: a waiting subscriber mustn't block others.
        let handler: Arc<Handler> =
            Arc::new(move |name, input, progress| app.lock().unwrap().run(name, input, progress));
        serve(&path, handler).unwrap();
        let noop = || -> ProgressFn { Box::new(|_| {}) };

        let start = call(&path, "subscribe_events", json!({}), noop()).unwrap();
        assert_eq!(start["events"], json!([]));
        let cursor = start["cursor"].as_u64().unwrap();

        // A client polls with each returned cursor until it hears the change
        // (other tests in this process publish too).
        let watcher_path = path.clone();
        let watcher = std::thread::spawn(move || {
            let mut since = cursor;
            let mut heard = Vec::new();
            while !heard.iter().any(|c| c == "create_playlist") {
                let got = call(
                    &watcher_path,
                    "subscribe_events",
                    json!({ "since": since, "wait_ms": 10_000 }),
                    Box::new(|_| {}),
                )
                .unwrap();
                assert_eq!(got["missed"], false);
                since = got["cursor"].as_u64().unwrap();
                heard.extend(
                    got["events"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|e| e["command"].as_str().unwrap().to_string()),
                );
            }
            (heard, since)
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        let started = std::time::Instant::now();
        // Reads aren't reported, and run while the subscriber waits.
        call(&path, "library_summary", json!({}), noop()).unwrap();
        call(
            &path,
            "create_playlist",
            json!({ "name": "Watched" }),
            noop(),
        )
        .unwrap();
        let (heard, next) = watcher.join().unwrap();
        assert!(
            started.elapsed().as_secs() < 5,
            "the subscriber was answered when the change came"
        );
        assert!(!heard.iter().any(|c| c == "library_summary"), "{heard:?}");

        // A cursor ahead of the log (the app restarted since) answers at once.
        let quiet = call(
            &path,
            "subscribe_events",
            json!({ "since": next + 10_000, "wait_ms": 50 }),
            noop(),
        )
        .unwrap();
        assert_eq!(
            quiet["missed"], true,
            "a cursor from before a restart says so at once"
        );
    }
}
