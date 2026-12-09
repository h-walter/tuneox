//! The AI panel's plumbing: the chat runs here in the core, so the API key
//! never reaches the window. Its tools are the same registry commands,
//! run on the app's own contexts. The window hears `tuneox://agent` events.

use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};
use tuneox_agent::{Agent, Event, key};
use tuneox_commands::host::{ProgressFn, Runner};

use crate::{Contexts, Core};

#[derive(Default)]
pub struct Panel {
    /// The chat, kept between messages; `None` until the first one.
    agent: Mutex<Option<Agent>>,
    /// Waiting for the user to answer "may I?" for a stick write.
    answer: Mutex<Option<mpsc::Sender<bool>>>,
}

/// Tools run on the app's contexts, and the window reloads after edits.
struct AppRunner(Contexts);

impl Runner for AppRunner {
    fn run(&mut self, name: &str, input: Value, progress: ProgressFn) -> Result<Value, String> {
        crate::run_and_announce(&self.0, name, input, progress)
    }
}

/// The AI panel. Not a library command (an agent has no use for it), so it
/// sits beside `run_command`. Actions:
/// - `status` → `{has_key}`
/// - `set_key {key}` saves it in the Keychain (empty removes it)
/// - `send {text, model, auto_apply}` runs one turn → the cost so far
/// - `answer {yes}` answers a `confirm` event
/// - `reset` starts a new chat
#[tauri::command]
pub async fn agent(
    app: AppHandle,
    core: State<'_, Core>,
    panel: State<'_, Arc<Panel>>,
    action: String,
    input: Value,
) -> Result<Value, String> {
    match action.as_str() {
        "status" => Ok(json!({ "has_key": key::get().is_some() })),
        "set_key" => {
            key::set(input["key"].as_str().unwrap_or_default())?;
            *panel.agent.lock().map_err(|e| e.to_string())? = None;
            Ok(json!({ "has_key": key::get().is_some() }))
        }
        "reset" => {
            *panel.agent.lock().map_err(|e| e.to_string())? = None;
            Ok(json!({}))
        }
        "answer" => {
            if let Some(tx) = panel.answer.lock().map_err(|e| e.to_string())?.take() {
                let _ = tx.send(input["yes"] == true);
            }
            Ok(json!({}))
        }
        "send" => {
            let contexts = core.0.clone()?;
            let panel = Arc::clone(&panel);
            tauri::async_runtime::spawn_blocking(move || send(&app, &panel, contexts, &input))
                .await
                .map_err(|e| e.to_string())?
        }
        _ => Err(format!("unknown agent action {action}")),
    }
}

fn send(
    app: &AppHandle,
    panel: &Panel,
    contexts: Contexts,
    input: &Value,
) -> Result<Value, String> {
    let mut guard = panel.agent.lock().map_err(|e| e.to_string())?;
    if guard.is_none() {
        let key = key::get().ok_or("Add an Anthropic API key first")?;
        *guard = Some(Agent::new(key));
    }
    let agent = guard.as_mut().unwrap();
    if let Some(model) = input["model"].as_str() {
        agent.model = model.into();
    }
    agent.auto_apply = input["auto_apply"] == true;
    let emit = |v: Value| {
        let _ = app.emit("tuneox://agent", v);
    };
    let mut on = |e: Event| {
        emit(match e {
            Event::Text(text) => json!({ "kind": "text", "text": text }),
            Event::Tool { name, input } => json!({ "kind": "tool", "name": name, "input": input }),
            Event::ToolDone { name, ok, result } => {
                // The window shows a glimpse; Claude got all of it.
                let mut text = result.to_string();
                if text.len() > 2000 {
                    text.truncate(text.floor_char_boundary(2000));
                    text.push('…');
                }
                json!({ "kind": "tool_done", "name": name, "ok": ok, "result": text })
            }
            Event::Staged { change_set } => json!({ "kind": "staged", "change_set": change_set }),
            Event::Refused => json!({ "kind": "refused" }),
        })
    };
    let mut confirm = |name: &str, input: &Value| {
        let (tx, rx) = mpsc::channel();
        if let Ok(mut answer) = panel.answer.lock() {
            *answer = Some(tx);
        }
        emit(json!({ "kind": "confirm", "name": name, "input": input }));
        rx.recv().unwrap_or(false)
    };
    let text = input["text"].as_str().unwrap_or_default();
    let out = agent.send(text, &mut AppRunner(contexts), &mut on, &mut confirm);
    let c = agent.cost;
    let cost = json!({
        "input_tokens": c.input_tokens + c.cache_write_tokens,
        "cached_tokens": c.cache_read_tokens,
        "output_tokens": c.output_tokens,
        "web_searches": c.web_searches,
        "dollars": c.dollars,
    });
    emit(json!({ "kind": "cost", "cost": cost }));
    out.map(|()| cost)
}
