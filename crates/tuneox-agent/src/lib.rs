//! TuneOx's AI agent: Claude over the Messages API, with every registry
//! command as a tool. The loop runs here, in the core, so the key never
//! reaches the web view and `tuneox agent` runs the same agent as the panel.
//!
//! Approvals follow each command's effect: reads run; edits are staged in a
//! change set for review unless the chat applies without asking;
//! destructive and stick writes ask every time; playback only when allowed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::time::Duration;

use serde_json::{Value, json};
use tuneox_commands::Effect;
use tuneox_commands::host::Runner;

pub mod key;

const API: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2026-10-21";
/// Server-side fallback: a request Claude's classifiers decline is re-run
/// on the model Anthropic recommends for that kind of refusal.
const BETAS: &str = "server-side-fallback-2026-07-01";
/// Tools always loaded; the other commands are found with tool search, so
/// a few hundred schemas don't fill every request.
const LOADED: &[&str] = &[
    "search_tracks",
    "list_tracks",
    "get_track",
    "stage_changes",
    "set_artwork",
];
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
/// Largest image `download_image` keeps.
const MAX_IMAGE: u64 = 20 << 20;
/// Asked about every time, even when the chat applies without asking:
/// they write to sticks or delete for good.
const ALWAYS_ASK: &[&str] = &[
    "export_usb",
    "copy_usb_tracks",
    "create_device_playlist",
    "rename_device_playlist",
    "move_device_playlist",
    "delete_device_playlist",
    "add_to_device_playlist",
    "remove_from_device_playlist",
    "group_into_playlists",
    "undo_device_edit",
    "save_to_stick",
    "empty_trash",
];

const SYSTEM: &str = "You are the assistant inside TuneOx, a DJ library app (an open-source rekordbox alternative). \
Your tools are TuneOx's own commands; they act on the user's library and audio files.\n\
- Tags and artwork are written into the audio files themselves (only the tag section). Every change is backed up and can be undone.\n\
- Unless the user switched on \"apply without asking\", edits are reviewed before they happen. Group related edits with stage_changes, \
giving each step a note (where the data came from, why it matches) and unsure: true when you're not confident. \
Other edit calls are staged too, and the user applies them from the review screen; never call apply_change_set yourself then.\n\
- For artwork: find the cover with web_search (Cover Art Archive, Bandcamp, Discogs, iTunes and the label's site are good sources), \
fetch it with download_image, then use the returned path with set_artwork. Look up one album once, not once per track. \
Images must be JPEG or PNG, at least 300 px and roughly square; prefer 500 px or more.\n\
- Never invent metadata. If you can't find something, say so.\n\
- Your tools are a search away: most TuneOx commands load only when tool search finds them, so search for one before saying TuneOx can't do something.\n\
- When your answer is a list of tracks (a search, duplicates, tracks missing something), also call show_tracks so the user sees them in the track list.\n\
- Keep replies short. Name counts and what you couldn't do.";

/// What the agent reports while it works, for the panel or the CLI.
pub enum Event<'a> {
    /// Part of the reply.
    Text(&'a str),
    /// A tool is about to run (or be staged).
    Tool { name: &'a str, input: &'a Value },
    /// It finished; `result` is what Claude sees.
    ToolDone {
        name: &'a str,
        ok: bool,
        result: &'a Value,
    },
    /// Edits waiting for review in this change set.
    Staged { change_set: &'a Value },
    /// Claude declined the request.
    Refused,
    /// Tracks for the window to list, as a temporary view.
    ShowTracks {
        title: &'a str,
        track_ids: &'a [i64],
    },
}

/// Tokens and dollars spent in this chat.
#[derive(Debug, Default, Clone, Copy)]
pub struct Cost {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub web_searches: u64,
    pub dollars: f64,
}

/// Sends one request body and returns the server-sent event stream.
/// Swappable for tests (and, later, other providers).
pub type Transport = Box<dyn FnMut(&Value) -> Result<Box<dyn BufRead>, String> + Send>;

pub struct Agent {
    pub model: String,
    /// `low`, `medium` or `high`.
    pub effort: String,
    /// Edits run right away instead of being staged for review.
    pub auto_apply: bool,
    /// Deck and preview commands may run.
    pub allow_playback: bool,
    pub cost: Cost,
    messages: Vec<Value>,
    tools: Vec<Value>,
    effects: HashMap<&'static str, Effect>,
    transport: Transport,
}

impl Agent {
    pub fn new(api_key: String) -> Self {
        Self::with_transport(http(api_key))
    }

    pub fn with_transport(transport: Transport) -> Self {
        let catalog = tuneox_commands::catalog();
        let effects = catalog.iter().map(|c| (c.name, c.effect)).collect();
        // Same order every request, or the prompt cache never hits.
        let mut tools: Vec<Value> = catalog
            .iter()
            .map(|c| {
                json!({
                    "name": c.name,
                    "description": c.description,
                    "input_schema": c.input_schema,
                    "eager_input_streaming": true,
                    "defer_loading": !LOADED.contains(&c.name),
                })
            })
            .collect();
        tools.push(json!({
            "name": "download_image",
            "description": "Downloads a cover image (JPEG or PNG, up to 20 MB) from a URL you found and returns its path on disk, for set_artwork. Call it with the direct image URL, not a web page.",
            "input_schema": {"type": "object", "properties": {"url": {"type": "string", "description": "http(s) URL of the image file"}}, "required": ["url"]},
            "eager_input_streaming": true,
        }));
        tools.push(json!({
            "name": "show_tracks",
            "description": "Shows tracks in TuneOx's track list as a temporary view, titled as you say, for the user to look through, play or select. Use it whenever your answer is a list of tracks.",
            "input_schema": {"type": "object", "properties": {
                "title": {"type": "string", "description": "A short title, e.g. 'Missing artwork'"},
                "track_ids": {"type": "array", "items": {"type": "integer"}}
            }, "required": ["title", "track_ids"]},
            "eager_input_streaming": true,
        }));
        tools.push(
            json!({"type": "tool_search_tool_bm25_20251119", "name": "tool_search_tool_bm25"}),
        );
        tools.push(json!({"type": "web_search_20260209", "name": "web_search"}));
        tools.push(json!({"type": "web_fetch_20260209", "name": "web_fetch"}));
        Self {
            model: DEFAULT_MODEL.into(),
            effort: "medium".into(),
            auto_apply: false,
            allow_playback: false,
            cost: Cost::default(),
            messages: Vec::new(),
            tools,
            effects,
            transport,
        }
    }

    /// The conversation so far, in Messages API form.
    pub fn messages(&self) -> &[Value] {
        &self.messages
    }

    /// Carries on a conversation kept from before (`messages()`).
    pub fn restore(&mut self, messages: Vec<Value>) {
        self.messages = messages;
    }

    /// One user turn: talks to Claude and runs its tools until it's done.
    /// `confirm` is asked before destructive and stick-writing commands.
    pub fn send(
        &mut self,
        text: &str,
        runner: &mut dyn Runner,
        on: &mut dyn FnMut(Event),
        confirm: &mut dyn FnMut(&str, &Value) -> bool,
    ) -> Result<(), String> {
        let before = self.messages.len();
        self.messages.push(json!({"role": "user", "content": text}));
        let mut staged: Vec<Value> = Vec::new();
        let out = self.turn(runner, on, confirm, &mut staged);
        // A failed or declined turn leaves no half-finished exchange (a tool
        // call without its result) for the next request to trip over.
        if !matches!(out, Ok(true)) {
            self.messages.truncate(before);
        }
        let out = out.map(|_| ());
        if !staged.is_empty() {
            let input = json!({"title": "Changes from the assistant", "steps": staged});
            let set = runner.run("stage_changes", input, Box::new(|_| {}))?;
            on(Event::Staged { change_set: &set });
        }
        out
    }

    fn turn(
        &mut self,
        runner: &mut dyn Runner,
        on: &mut dyn FnMut(Event),
        confirm: &mut dyn FnMut(&str, &Value) -> bool,
        staged: &mut Vec<Value>,
    ) -> Result<bool, String> {
        loop {
            let body = json!({
                "model": self.model,
                "fallbacks": "default",
                "max_tokens": 32000,
                "stream": true,
                "cache_control": {"type": "ephemeral"},
                "output_config": {"effort": self.effort},
                "system": SYSTEM,
                "tools": self.tools,
                "messages": self.messages,
            });
            let stream = (self.transport)(&body)?;
            let (content, stop, usage) = read_stream(stream, on)?;
            self.add_usage(&usage);
            if stop == "refusal" {
                // Every model in the fallback chain declined: drop the turn.
                on(Event::Refused);
                return Ok(false);
            }
            let content = after_fallback(content);
            self.messages
                .push(json!({"role": "assistant", "content": content}));
            match stop.as_str() {
                "tool_use" => {}
                // The server paused its own tool loop; send it back as is.
                "pause_turn" => continue,
                "max_tokens" => return Err("the reply was cut off (max_tokens)".into()),
                _ => return Ok(true),
            }
            let mut results = Vec::new();
            for block in content.iter().filter(|b| b["type"] == "tool_use") {
                let name = block["name"].as_str().unwrap_or_default();
                let input = &block["input"];
                on(Event::Tool { name, input });
                let out = if name == "show_tracks" {
                    show_tracks(input, on)
                } else {
                    self.call(name, input, runner, confirm, staged)
                };
                let (ok, result) = match out {
                    Ok(v) => (true, v),
                    Err(e) => (false, json!({"error": e})),
                };
                on(Event::ToolDone {
                    name,
                    ok,
                    result: &result,
                });
                results.push(json!({
                    "type": "tool_result",
                    "tool_use_id": block["id"],
                    "is_error": !ok,
                    "content": result.to_string(),
                }));
            }
            self.messages
                .push(json!({"role": "user", "content": results}));
        }
    }

    fn call(
        &mut self,
        name: &str,
        input: &Value,
        runner: &mut dyn Runner,
        confirm: &mut dyn FnMut(&str, &Value) -> bool,
        staged: &mut Vec<Value>,
    ) -> Result<Value, String> {
        if let Some(raw) = input.get("INVALID_JSON") {
            return Err(format!("INVALID_JSON: {raw}"));
        }
        if name == "download_image" {
            return download_image(input["url"].as_str().unwrap_or_default());
        }

        let effect = *self.effects.get(name).ok_or("no such tool")?;
        let run = |runner: &mut dyn Runner| runner.run(name, input.clone(), Box::new(|_| {}));
        let ask = ALWAYS_ASK.contains(&name)
            || matches!(effect, Effect::Destructive | Effect::DeviceWrite);
        match effect {
            Effect::Read => run(runner),
            _ if ask => {
                if confirm(name, input) {
                    run(runner)
                } else {
                    Err("the user said no".into())
                }
            }
            Effect::Edit if self.auto_apply || input["dry_run"] == true => run(runner),
            Effect::Edit if name == "apply_change_set" => {
                Err("the user applies change sets from the review screen".into())
            }
            // Change sets, undo and analysis can't be staged; they run.
            Effect::Edit if tuneox_commands::NOT_STAGEABLE.contains(&name) => run(runner),
            Effect::Edit => {
                staged.push(json!({"command": name, "input": input}));
                Ok(
                    json!({"staged": true, "note": "Staged for the user's review; nothing has changed yet."}),
                )
            }
            Effect::Destructive | Effect::DeviceWrite => unreachable!(),
            Effect::Playback if self.allow_playback => run(runner),
            Effect::Playback => Err("the user hasn't let the assistant control the decks".into()),
        }
    }

    fn add_usage(&mut self, u: &Value) {
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let (input, output) = (n("input_tokens"), n("output_tokens"));
        let (read, write) = (
            n("cache_read_input_tokens"),
            n("cache_creation_input_tokens"),
        );
        let searches = u["server_tool_use"]["web_search_requests"]
            .as_u64()
            .unwrap_or(0);
        // Dollars per million tokens: input, output, cache read.
        let (pi, po, pr) = match self.model.as_str() {
            m if m.contains("haiku") => (0.10, 0.50, 0.01),
            m if m.contains("sonnet") => (2.0, 10.0, 0.10),
            _ => (4.0, 20.0, 0.20),
        };
        let c = &mut self.cost;
        c.input_tokens += input;
        c.output_tokens += output;
        c.cache_read_tokens += read;
        c.cache_write_tokens += write;
        c.web_searches += searches;
        // Cache writes cost 1.25x input; web search is $10 per 1,000.
        c.dollars +=
            (input as f64 * pi + write as f64 * pi * 1.25 + read as f64 * pr + output as f64 * po)
                / 1e6
                + searches as f64 * 0.01;
    }
}

/// The real transport: Anthropic's API, retrying overloads a few times.
fn http(api_key: String) -> Transport {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    Box::new(move |body| {
        for attempt in 0..4 {
            let mut resp = agent
                .post(API)
                .header("x-api-key", &api_key)
                .header("anthropic-version", VERSION)
                .header("anthropic-beta", BETAS)
                .send_json(body)
                .map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            if status == 200 {
                return Ok(
                    Box::new(BufReader::new(resp.into_body().into_reader())) as Box<dyn BufRead>
                );
            }
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            if matches!(status, 429 | 500 | 529) && attempt < 3 {
                std::thread::sleep(Duration::from_secs(2 << attempt));
                continue;
            }
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from))
                .unwrap_or(text);
            return Err(format!("Claude API {status}: {msg}"));
        }
        unreachable!()
    })
}

/// Rebuilds the assistant message from the event stream, passing text on
/// as it arrives. Returns its content blocks, stop reason and usage.
fn read_stream(
    stream: Box<dyn BufRead>,
    on: &mut dyn FnMut(Event),
) -> Result<(Vec<Value>, String, Value), String> {
    let mut blocks: Vec<Value> = Vec::new();
    let mut partial: Vec<String> = Vec::new();
    let mut stop = String::new();
    let mut usage = json!({});
    for line in stream.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        let ev: Value = serde_json::from_str(data).map_err(|e| e.to_string())?;
        let i = ev["index"].as_u64().unwrap_or(0) as usize;
        match ev["type"].as_str().unwrap_or_default() {
            "message_start" => usage = ev["message"]["usage"].clone(),
            "content_block_start" => {
                blocks.push(ev["content_block"].clone());
                partial.push(String::new());
            }
            "content_block_delta" => {
                let (b, d) = (&mut blocks[i], &ev["delta"]);
                match d["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let t = d["text"].as_str().unwrap_or_default();
                        on(Event::Text(t));
                        append(b, "text", t);
                    }
                    "input_json_delta" => {
                        partial[i].push_str(d["partial_json"].as_str().unwrap_or_default())
                    }
                    "thinking_delta" => {
                        append(b, "thinking", d["thinking"].as_str().unwrap_or_default())
                    }
                    "signature_delta" => b["signature"] = d["signature"].clone(),
                    "citations_delta" => {
                        if !b["citations"].is_array() {
                            b["citations"] = json!([]);
                        }
                        b["citations"]
                            .as_array_mut()
                            .unwrap()
                            .push(d["citation"].clone());
                    }
                    _ => {}
                }
            }
            "content_block_stop" if !partial[i].is_empty() => {
                // Inputs stream unvalidated: a bad one goes back as an error.
                blocks[i]["input"] = serde_json::from_str(&partial[i])
                    .unwrap_or_else(|_| json!({"INVALID_JSON": partial[i]}));
            }
            "message_delta" => {
                stop = ev["delta"]["stop_reason"]
                    .as_str()
                    .unwrap_or_default()
                    .into();
                for (k, v) in ev["usage"].as_object().into_iter().flatten() {
                    usage[k] = v.clone();
                }
            }
            "error" => return Err(format!("Claude API: {}", ev["error"]["message"])),
            _ => {}
        }
    }
    Ok((blocks, stop, usage))
}

/// The window lists the tracks; Claude hears how many.
fn show_tracks(input: &Value, on: &mut dyn FnMut(Event)) -> Result<Value, String> {
    let ids: Vec<i64> = input["track_ids"]
        .as_array()
        .ok_or("track_ids must be a list of track ids")?
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let title = input["title"].as_str().unwrap_or("From the assistant");
    on(Event::ShowTracks {
        title,
        track_ids: &ids,
    });
    Ok(json!({"shown": ids.len()}))
}

/// After a model declined part-way and a fallback model carried on, what
/// the declined model produced before the last `fallback` block can't be
/// sent back except its text (and paired server-tool blocks): its
/// thinking and tool calls go. The `fallback` block stays where it was.
fn after_fallback(content: Vec<Value>) -> Vec<Value> {
    let Some(last) = content.iter().rposition(|b| b["type"] == "fallback") else {
        return content;
    };
    let results: std::collections::HashSet<String> = content
        .iter()
        .filter_map(|b| b["tool_use_id"].as_str().map(String::from))
        .collect();
    content
        .into_iter()
        .enumerate()
        .filter(|(i, b)| {
            *i >= last
                || match b["type"].as_str().unwrap_or_default() {
                    "text" | "fallback" => true,
                    "server_tool_use" => b["id"].as_str().is_some_and(|id| results.contains(id)),
                    t => t.ends_with("_tool_result"),
                }
        })
        .map(|(_, b)| b)
        .collect()
}

fn append(block: &mut Value, key: &str, s: &str) {
    let old = block[key].as_str().unwrap_or_default();
    block[key] = Value::String(format!("{old}{s}"));
}

/// Fetches an image the agent found, checks it's a JPEG or PNG and saves it
/// to a temporary file. `set_artwork` checks the size and keeps its own copy.
fn download_image(url: &str) -> Result<Value, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("only http(s) URLs".into());
    }
    let mut resp = ureq::get(url).call().map_err(|e| e.to_string())?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_IMAGE)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let ext = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if bytes.starts_with(b"\x89PNG") {
        "png"
    } else {
        return Err("not a JPEG or PNG (was it a web page?)".into());
    };
    let dir = std::env::temp_dir().join("tuneox-agent");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!("{nanos}.{ext}"));
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(json!({"path": path, "bytes": bytes.len()}))
}

#[cfg(test)]
mod tests;
