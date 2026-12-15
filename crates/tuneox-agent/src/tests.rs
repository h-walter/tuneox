use std::io::Cursor;
use std::sync::{Arc, Mutex};

use super::*;
use tuneox_commands::host::ProgressFn;

/// Records the commands the agent runs.
#[derive(Default)]
struct Rec(Vec<(String, Value)>);

impl Runner for Rec {
    fn run(&mut self, name: &str, input: Value, _: ProgressFn) -> Result<Value, String> {
        self.0.push((name.into(), input));
        Ok(json!({"id": 7}))
    }
}

fn sse(events: &[Value]) -> Box<dyn BufRead> {
    let s: String = events
        .iter()
        .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
        .collect();
    Box::new(Cursor::new(s.into_bytes()))
}

/// A reply that calls `tools` (name, input) after a bit of thinking.
fn calls(tools: &[(&str, Value)]) -> Vec<Value> {
    let mut ev = vec![
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 1000, "cache_read_input_tokens": 0, "output_tokens": 1}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "hm"}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    for (i, (name, input)) in tools.iter().enumerate() {
        let i = i + 1;
        let s = input
            .as_str()
            .map(String::from)
            .unwrap_or(input.to_string());
        let (a, b) = s.split_at(s.len() / 2);
        ev.extend([
            json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": format!("t{i}"), "name": name, "input": {}}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": a}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": b}}),
            json!({"type": "content_block_stop", "index": i}),
        ]);
    }
    ev.push(json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 1_000_000}}));
    ev
}

fn done(text: &str) -> Vec<Value> {
    vec![
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 0, "output_tokens": 1}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 0}}),
    ]
}

/// An agent that replays `replies` in order and keeps each request body.
fn agent(replies: Vec<Vec<Value>>) -> (Agent, Arc<Mutex<Vec<Value>>>) {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let keep = Arc::clone(&sent);
    let mut replies = replies.into_iter();
    let a = Agent::with_transport(Box::new(move |body| {
        keep.lock().unwrap().push(body.clone());
        Ok(sse(&replies.next().expect("no more replies")))
    }));
    (a, sent)
}

#[test]
fn reads_run_edits_are_staged_and_risky_commands_ask() {
    let (mut a, sent) = agent(vec![
        calls(&[
            ("search_tracks", json!({"text": "daft"})),
            ("update_tracks", json!({"ids": [1], "genre": "House"})),
            (
                "set_artwork",
                json!({"ids": [1], "image_path": "/x.jpg", "dry_run": true}),
            ),
            ("apply_change_set", json!({"id": 3})),
            ("export_usb", json!({})),
            ("bogus", json!("{not json")),
        ]),
        done("Staged it."),
    ]);
    let (mut rec, mut text, mut asked) = (Rec::default(), String::new(), Vec::new());
    let mut staged = None;
    let mut on = |e: Event| match e {
        Event::Text(t) => text.push_str(t),
        Event::Staged { change_set } => staged = Some(change_set.clone()),
        _ => {}
    };
    a.send("tidy up", &mut rec, &mut on, &mut |name, _| {
        asked.push(name.to_string());
        false
    })
    .unwrap();

    assert_eq!(text, "Staged it.");
    assert_eq!(asked, ["export_usb"]);
    let ran: Vec<&str> = rec.0.iter().map(|(n, _)| n.as_str()).collect();
    // The read and the dry run ran; the edit waited for the change set.
    assert_eq!(ran, ["search_tracks", "set_artwork", "stage_changes"]);
    assert_eq!(
        rec.0[2].1["steps"][0],
        json!({"command": "update_tracks", "input": {"ids": [1], "genre": "House"}})
    );
    assert_eq!(staged, Some(json!({"id": 7})));

    // The second request replays thinking with its signature and answers
    // every call, errors marked.
    let sent = sent.lock().unwrap();
    let msgs = sent[1]["messages"].as_array().unwrap();
    assert_eq!(
        msgs[1]["content"][0],
        json!({"type": "thinking", "thinking": "hm", "signature": "sig"})
    );
    let results = msgs[2]["content"].as_array().unwrap();
    let errors: Vec<bool> = results.iter().map(|r| r["is_error"] == true).collect();
    assert_eq!(errors, [false, false, false, true, true, true]);
    assert!(
        results[5]["content"]
            .as_str()
            .unwrap()
            .contains("INVALID_JSON")
    );
    // Tools keep their order between requests, for the prompt cache.
    assert_eq!(sent[0]["tools"], sent[1]["tools"]);
    // 1,000 input + 1M output tokens on Opus.
    assert!((a.cost.dollars - (1000.0 * 4.0 / 1e6 + 20.0)).abs() < 1e-9);
}

#[test]
fn apply_without_asking_runs_edits() {
    let (mut a, _) = agent(vec![
        calls(&[("update_tracks", json!({"ids": [1]}))]),
        done("Done."),
    ]);
    a.auto_apply = true;
    let mut rec = Rec::default();
    a.send("go", &mut rec, &mut |_| {}, &mut |_, _| true)
        .unwrap();
    let ran: Vec<&str> = rec.0.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(ran, ["update_tracks"]);
}

#[test]
fn a_declined_turn_is_dropped_and_lists_reach_the_window() {
    let refused = vec![
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 1, "output_tokens": 0}}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "refusal"}, "usage": {"output_tokens": 0}}),
    ];
    let (mut a, sent) = agent(vec![
        refused,
        calls(&[(
            "show_tracks",
            json!({"title": "Missing artwork", "track_ids": [3, 4]}),
        )]),
        done("Here they are."),
    ]);
    let mut events = Vec::new();
    let mut on = |e: Event| match e {
        Event::Refused => events.push("refused".to_string()),
        Event::ShowTracks { title, track_ids } => events.push(format!("{title}:{track_ids:?}")),
        _ => {}
    };
    a.send("hm", &mut Rec::default(), &mut on, &mut |_, _| true)
        .unwrap();
    assert!(
        a.messages().is_empty(),
        "the declined turn leaves nothing behind"
    );
    a.send("list them", &mut Rec::default(), &mut on, &mut |_, _| true)
        .unwrap();
    assert_eq!(events, ["refused", "Missing artwork:[3, 4]"]);
    assert_eq!(a.messages().len(), 4);

    let sent = sent.lock().unwrap();
    assert_eq!(sent[0]["fallbacks"], "default");
    let tools = sent[0]["tools"].as_array().unwrap();
    let deferred =
        |n: &str| tools.iter().find(|t| t["name"] == n).unwrap()["defer_loading"] == true;
    assert!(!deferred("search_tracks") && !deferred("stage_changes"));
    assert!(deferred("export_usb"), "the rest load through tool search");
    assert!(
        tools
            .iter()
            .any(|t| t["type"] == "tool_search_tool_bm25_20251119")
    );
}

#[test]
fn a_fallback_keeps_only_text_from_before_it() {
    let content = vec![
        json!({"type": "thinking", "thinking": "x", "signature": "s"}),
        json!({"type": "text", "text": "Looking"}),
        json!({"type": "tool_use", "id": "a", "name": "get_track", "input": {}}),
        json!({"type": "fallback", "from": {"model": "m1"}, "to": {"model": "m2"}}),
        json!({"type": "thinking", "thinking": "y", "signature": "t"}),
        json!({"type": "tool_use", "id": "b", "name": "get_track", "input": {}}),
    ];
    let kept: Vec<_> = after_fallback(content)
        .iter()
        .map(|b| b["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(kept, ["text", "fallback", "thinking", "tool_use"]);
}
