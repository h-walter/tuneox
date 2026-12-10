//! What changed, for clients that watch: every command that changes
//! something (an edit, a deck or mixer move, an export) is logged here by
//! the process that ran it. While the app serves the library that is the
//! app, so a CLI or MCP client calling `subscribe_events` hears the window's
//! changes, the AI panel's and other clients' alike.
//!
//! `subscribe_events` is a long poll rather than a stream so it works the
//! same over MCP, the CLI and the socket: give the cursor from the last call
//! and it returns what happened since, waiting until something does.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Command, Context, Effect, Result};

/// How many events are kept for clients that fall behind.
const KEEP: usize = 1000;
const MAX_WAIT_MS: u64 = 60_000;

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Event {
    /// Counts up from 1 in this process.
    pub seq: u64,
    /// The command that made the change, e.g. `update_tracks` or `deck_load`.
    pub command: String,
    /// Milliseconds since the Unix epoch.
    pub at_ms: u64,
}

struct Log {
    next: u64,
    events: VecDeque<Event>,
}

static LOG: Mutex<Log> = Mutex::new(Log {
    next: 1,
    events: VecDeque::new(),
});
static ARRIVED: Condvar = Condvar::new();

fn log() -> std::sync::MutexGuard<'static, Log> {
    LOG.lock().unwrap_or_else(|e| e.into_inner())
}

/// Records that `command` changed something.
pub(crate) fn publish(command: &str) {
    let mut log = log();
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let seq = log.next;
    log.next += 1;
    log.events.push_back(Event {
        seq,
        command: command.to_string(),
        at_ms,
    });
    if log.events.len() > KEEP {
        log.events.pop_front();
    }
    ARRIVED.notify_all();
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubscribeEventsInput {
    /// The cursor from the previous call. Leave out on the first call: it
    /// returns at once with no events and the cursor to start from.
    #[serde(default)]
    pub since: Option<u64>,
    /// How long to wait for something to happen, in milliseconds (default
    /// 30000, at most 60000). 0 returns at once.
    #[serde(default)]
    pub wait_ms: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SubscribeEventsOutput {
    /// Changes after `since`, oldest first; empty if the wait ran out.
    pub events: Vec<Event>,
    /// Pass as `since` next time.
    pub cursor: u64,
    /// Some changes after `since` are no longer kept: re-read what you need.
    pub missed: bool,
}

/// What happened after `since`, waiting up to `wait` for something to.
pub fn wait(input: &SubscribeEventsInput) -> SubscribeEventsOutput {
    let mut log = log();
    let Some(since) = input.since else {
        return SubscribeEventsOutput {
            events: vec![],
            cursor: log.next - 1,
            missed: false,
        };
    };
    // A cursor from before this process started (the app restarted) is
    // ahead of the log: answer at once.
    let stale = since >= log.next;
    let wait = Duration::from_millis(input.wait_ms.unwrap_or(30_000).min(MAX_WAIT_MS));
    let deadline = Instant::now() + wait;
    while !stale && log.next - 1 <= since {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        log = ARRIVED
            .wait_timeout(log, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    let oldest = log.events.front().map_or(log.next, |e| e.seq);
    SubscribeEventsOutput {
        events: log
            .events
            .iter()
            .filter(|e| e.seq > since)
            .cloned()
            .collect(),
        cursor: log.next - 1,
        missed: stale || since + 1 < oldest,
    }
}

/// `subscribe_events` by name and JSON, for hosts that answer it without
/// taking a [`Context`] (a 30 s wait mustn't hold the library's lock).
pub fn run_json(input: serde_json::Value) -> std::result::Result<serde_json::Value, String> {
    let input = match input {
        serde_json::Value::Null => serde_json::Value::Object(Default::default()),
        other => other,
    };
    let input: SubscribeEventsInput = serde_json::from_value(input).map_err(|e| e.to_string())?;
    Ok(serde_json::to_value(wait(&input)).expect("outputs serialize"))
}

pub struct SubscribeEvents;

impl Command for SubscribeEvents {
    const NAME: &'static str = "subscribe_events";
    const DESCRIPTION: &'static str = "Watch for changes: returns the commands that changed the library, the decks \
        or the mixer since `since`, waiting up to wait_ms for one. Call first without `since` to get a cursor, then \
        call again with the returned cursor each time. While the TuneOx app is open this sees changes made in its \
        window, its AI panel and by other clients; otherwise only this process's own. When `missed` is true, \
        re-read what you need. Analysis finishing in the background isn't reported.";
    const EFFECT: Effect = Effect::Read;
    type Input = SubscribeEventsInput;
    type Output = SubscribeEventsOutput;

    fn run(_: &mut Context, input: SubscribeEventsInput) -> Result<SubscribeEventsOutput> {
        Ok(wait(&input))
    }
}
