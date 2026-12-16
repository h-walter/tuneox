import { expect, test } from "bun:test";
import { placeTip } from "./tooltip";

const win = { width: 1000, height: 600 };
const size = { width: 200, height: 30 };

test("a tip sits under its control, inside the window", () => {
  expect(placeTip({ left: 400, top: 100, width: 100, height: 20 }, size, win)).toEqual({ left: 350, top: 126 });
  // At the left and right edges it moves in; at the bottom it goes above.
  expect(placeTip({ left: 0, top: 100, width: 20, height: 20 }, size, win).left).toBe(6);
  expect(placeTip({ left: 980, top: 100, width: 20, height: 20 }, size, win).left).toBe(794);
  expect(placeTip({ left: 400, top: 570, width: 100, height: 20 }, size, win).top).toBe(534);
});
