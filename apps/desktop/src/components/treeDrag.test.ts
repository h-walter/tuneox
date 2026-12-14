import { expect, test } from "bun:test";
import { rowZone } from "./treeDrag";

test("a row splits into above / below, or above / into / below", () => {
  const row = { getBoundingClientRect: () => ({ top: 100, height: 20 }) } as unknown as Element;
  expect([102, 108, 112, 118].map((y) => rowZone(row, y, false))).toEqual(["before", "before", "after", "after"]);
  expect([102, 108, 112, 118].map((y) => rowZone(row, y, true))).toEqual(["before", "into", "into", "after"]);
});
