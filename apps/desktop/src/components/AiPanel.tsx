// The AI panel: a chat with Claude, which uses TuneOx's commands as tools.
// The chat runs in the core (the key never comes here); this shows it.

import { useEffect, useRef, useState } from "react";
import { agent, onAgent, type AgentCost, type AgentEvent } from "../api";

export type Item =
  | { role: "user"; text: string }
  | { role: "assistant"; text: string }
  | { role: "tool"; name: string; input: unknown; ok?: boolean; result?: string }
  | { role: "note"; text: string; review?: boolean; show?: { title: string; ids: number[] } };

const MODELS: [string, string][] = [
  ["claude-opus-5-5", "Opus 5.5"],
  ["claude-sonnet-5-5", "Sonnet 5.5"],
  ["claude-haiku-5-5", "Haiku 5.5"],
];

const RECIPES: [string, string][] = [
  ["Find missing artwork", "Find tracks without artwork and find covers for them."],
  ["Clean up tags", "Look for messy tags (capitalisation, stray spaces, 'feat.' in titles, missing genres) and suggest fixes."],
  ["Find duplicates", "Find tracks that look like duplicates of each other and tell me which to keep."],
  ["What did I play last weekend?", "What did I play last weekend? List the sets."],
];

export function AiPanel({
  hidden,
  context,
  onReview,
  onShowTracks,
}: {
  hidden: boolean;
  /** What the user is looking at, sent with each message. */
  context: () => string;
  onReview: () => void;
  /** Lists tracks the assistant found in the track list. */
  onShowTracks: (title: string, ids: number[]) => void;
}) {
  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [keyInput, setKeyInput] = useState("");
  const [items, setItems] = useState<Item[]>([]);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<{ name: string; input: unknown } | null>(null);
  const [model, setModel] = useState(() => localStorage.getItem("ai-model") ?? MODELS[0][0]);
  const [autoApply, setAutoApply] = useState(false);
  const [cost, setCost] = useState<AgentCost | null>(null);
  const [error, setError] = useState<string | null>(null);
  const end = useRef<HTMLDivElement>(null);
  const showRef = useRef(onShowTracks);
  showRef.current = onShowTracks;

  useEffect(() => {
    agent<{ has_key: boolean }>("status").then((s) => setHasKey(s.has_key), () => setHasKey(false));
    // The chat from before (kept beside the library), until New chat.
    agent<{ messages: Message[] }>("history").then((h) => setItems((items) => (items.length ? items : chatItems(h.messages))), () => {});
    const unlisten = onAgent((e) => {
      if (e.kind === "show_tracks") showRef.current(e.title, e.track_ids);
      setItems((items) => apply(items, e, setConfirm, setCost));
    });
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);

  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [items, confirm]);

  const saveKey = async (key: string) => {
    setError(null);
    try {
      const s = await agent<{ has_key: boolean }>("set_key", { key });
      setHasKey(s.has_key);
      setKeyInput("");
    } catch (e) {
      setError(String(e));
    }
  };

  const send = async (message: string) => {
    if (!message.trim() || busy) return;
    setText("");
    setError(null);
    setItems((items) => [...items, { role: "user", text: message }]);
    setBusy(true);
    try {
      await agent("send", { text: `[${context()}]\n\n${message}`, model, auto_apply: autoApply });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      setConfirm(null);
    }
  };

  const answer = (yes: boolean) => {
    setConfirm(null);
    agent("answer", { yes });
  };

  const newChat = async () => {
    await agent("reset");
    setItems([]);
    setCost(null);
    setError(null);
  };

  return (
    <aside className="ai-panel" hidden={hidden}>
      <div className="ai-head">
        <strong>Assistant</strong>
        <select
          value={model}
          onChange={(e) => {
            setModel(e.target.value);
            localStorage.setItem("ai-model", e.target.value);
          }}
          title="Opus is the most capable; Sonnet costs half; Haiku is for bulk jobs"
        >
          {MODELS.map(([id, label]) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
        <button className="link-button" onClick={newChat} disabled={busy || items.length === 0}>
          New chat
        </button>
      </div>

      {hasKey === false ? (
        <form
          className="ai-key"
          onSubmit={(e) => {
            e.preventDefault();
            saveKey(keyInput);
          }}
        >
          <p>
            The assistant uses Claude, from Anthropic. Paste an API key from{" "}
            <span className="mono">console.anthropic.com</span>. It's kept in your Mac's Keychain, and usage is billed
            to that account.
          </p>
          <input
            type="password"
            placeholder="sk-ant-…"
            value={keyInput}
            onChange={(e) => setKeyInput(e.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
          <button className="primary" disabled={!keyInput.trim()}>
            Save key
          </button>
          {error && <p className="ai-error">{error}</p>}
        </form>
      ) : (
        <>
          <div className="ai-log">
            {items.length === 0 && (
              <div className="ai-recipes">
                <p className="muted">
                  Ask for anything TuneOx can do. It sees the open playlist and the tracks you've selected. Edits wait
                  for your review.
                </p>
                {RECIPES.map(([label, prompt]) => (
                  <button key={label} className="ai-recipe" onClick={() => send(prompt)}>
                    {label}
                  </button>
                ))}
              </div>
            )}
            {items.map((item, i) => (
              <ItemView key={i} item={item} onReview={onReview} onShow={onShowTracks} />
            ))}
            {confirm && (
              <div className="ai-confirm">
                <div>
                  Allow <strong>{confirm.name.replace(/_/g, " ")}</strong>?
                </div>
                <pre>{JSON.stringify(confirm.input, null, 2)}</pre>
                <button className="primary" onClick={() => answer(true)}>
                  Allow
                </button>
                <button className="link-button" onClick={() => answer(false)}>
                  Don't allow
                </button>
              </div>
            )}
            {busy && !confirm && <div className="ai-working muted">Working…</div>}
            {error && <p className="ai-error">{error}</p>}
            <div ref={end} />
          </div>
          <form
            className="ai-input"
            onSubmit={(e) => {
              e.preventDefault();
              send(text);
            }}
          >
            <textarea
              value={text}
              rows={3}
              placeholder="Fix the artwork on these…"
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  send(text);
                }
              }}
            />
            <div className="ai-input-row">
              <label title="Edits happen right away instead of waiting in Review changes. Stick writes still ask.">
                <input type="checkbox" checked={autoApply} onChange={(e) => setAutoApply(e.target.checked)} /> Apply
                without asking
              </label>
              <button className="primary" disabled={busy || !text.trim()}>
                Send
              </button>
            </div>
            {cost && (
              <div className="ai-cost muted">
                ${cost.dollars.toFixed(2)} · {(cost.input_tokens + cost.cached_tokens).toLocaleString()} in (
                {cost.cached_tokens.toLocaleString()} cached) · {cost.output_tokens.toLocaleString()} out
                {cost.web_searches > 0 && ` · ${cost.web_searches} searches`}
              </div>
            )}
          </form>
        </>
      )}
    </aside>
  );
}

/** Folds one event from the core into the chat. */
function apply(
  items: Item[],
  e: AgentEvent,
  setConfirm: (c: { name: string; input: unknown }) => void,
  setCost: (c: AgentCost) => void,
): Item[] {
  const last = items[items.length - 1];
  switch (e.kind) {
    case "text":
      if (last?.role === "assistant") return [...items.slice(0, -1), { ...last, text: last.text + e.text }];
      return [...items, { role: "assistant", text: e.text }];
    case "tool":
      return [...items, { role: "tool", name: e.name, input: e.input }];
    case "tool_done": {
      // The newest unfinished line for this tool.
      const pending = (it: Item) => it.role === "tool" && it.name === e.name && it.ok === undefined;
      let i = items.length - 1;
      while (i >= 0 && !pending(items[i])) i--;
      const tool = items[i];
      if (tool?.role !== "tool") return items;
      const next = [...items];
      next[i] = { ...tool, ok: e.ok, result: e.result };
      return next;
    }
    case "staged":
      return [...items, { role: "note", text: "Changes are waiting for your review.", review: true }];
    case "refused":
      return [
        ...items,
        { role: "note", text: "Claude declined this request, and so did the fallback model. Try asking another way." },
      ];
    case "show_tracks":
      return [
        ...items,
        {
          role: "note",
          text: `Listed ${e.track_ids.length} track${e.track_ids.length === 1 ? "" : "s"}: ${e.title}.`,
          show: { title: e.title, ids: e.track_ids },
        },
      ];
    case "confirm":
      setConfirm({ name: e.name, input: e.input });
      return items;
    case "cost":
      setCost(e.cost);
      return items;
  }
}

function ItemView({
  item,
  onReview,
  onShow,
}: {
  item: Item;
  onReview: () => void;
  onShow: (title: string, ids: number[]) => void;
}) {
  switch (item.role) {
    case "user":
      return <div className="ai-user">{item.text}</div>;
    case "assistant":
      return <div className="ai-assistant">{item.text}</div>;
    case "tool":
      return (
        <details className={`ai-tool${item.ok === false ? " failed" : ""}`}>
          <summary>
            {item.ok === undefined ? "…" : item.ok ? "✓" : "✕"} {item.name.replace(/_/g, " ")}
          </summary>
          <pre>{JSON.stringify(item.input, null, 2)}</pre>
          {item.result && <pre>{item.result}</pre>}
        </details>
      );
    case "note":
      return (
        <div className="ai-note">
          {item.text}{" "}
          {item.review && (
            <button className="link-button review-button" onClick={onReview}>
              Review
            </button>
          )}
          {item.show && (
            <button className="link-button review-button" onClick={() => onShow(item.show!.title, item.show!.ids)}>
              Show
            </button>
          )}
        </div>
      );
  }
}

/** A message as the Messages API keeps it (the core's saved chat). */
export interface Message {
  role: "user" | "assistant";
  content: string | { type: string; [key: string]: unknown }[];
}

/** The chat log rebuilt from saved messages: what was said, the tools used and their results. */
export function chatItems(messages: Message[]): Item[] {
  const items: Item[] = [];
  const calls = new Map<string, number>();
  for (const m of messages) {
    if (typeof m.content === "string") {
      // Each message went with "[what the user was looking at]" first.
      if (m.role === "user") items.push({ role: "user", text: m.content.replace(/^\[[\s\S]*?\]\n\n/, "") });
      continue;
    }
    for (const b of m.content) {
      if (b.type === "text" && typeof b.text === "string" && b.text)
        items.push({ role: m.role === "user" ? "user" : "assistant", text: b.text });
      else if (b.type === "tool_use") {
        calls.set(String(b.id), items.length);
        items.push({ role: "tool", name: String(b.name), input: b.input });
        if (b.name === "show_tracks") {
          const input = b.input as { title?: string; track_ids?: number[] };
          const ids = input.track_ids ?? [];
          items.push({
            role: "note",
            text: `Listed ${ids.length} track${ids.length === 1 ? "" : "s"}: ${input.title ?? ""}.`,
            show: { title: input.title ?? "From the assistant", ids },
          });
        }
      } else if (b.type === "tool_result") {
        const i = calls.get(String(b.tool_use_id));
        const call = i === undefined ? undefined : items[i];
        if (call?.role === "tool") items[i!] = { ...call, ok: !b.is_error, result: String(b.content).slice(0, 2000) };
      }
    }
  }
  return items;
}
