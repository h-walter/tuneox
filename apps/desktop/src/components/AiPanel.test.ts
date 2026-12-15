import { expect, test } from "bun:test";
import { chatItems, type Message } from "./AiPanel";

test("a saved chat comes back as the log it was", () => {
  const messages: Message[] = [
    { role: "user", content: "[Viewing: Collection]\n\nFind tracks without art" },
    {
      role: "assistant",
      content: [
        { type: "thinking", thinking: "" },
        { type: "text", text: "Looking." },
        { type: "tool_use", id: "a", name: "show_tracks", input: { title: "No art", track_ids: [1, 2] } },
      ],
    },
    { role: "user", content: [{ type: "tool_result", tool_use_id: "a", is_error: false, content: '{"shown":2}' }] },
    { role: "assistant", content: [{ type: "text", text: "Two tracks." }] },
  ];
  const items = chatItems(messages);
  expect(items.map((i) => i.role)).toEqual(["user", "assistant", "tool", "note", "assistant"]);
  expect(items[0]).toEqual({ role: "user", text: "Find tracks without art" });
  expect(items[2]).toMatchObject({ ok: true, result: '{"shown":2}' });
  expect(items[3]).toMatchObject({ show: { title: "No art", ids: [1, 2] } });
});
