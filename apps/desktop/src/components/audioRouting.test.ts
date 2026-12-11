import { expect, test } from "bun:test";
import { pairs } from "./AudioDialog";

test("output pairs a device offers", () => {
  expect(pairs(2)).toEqual([1]);
  expect(pairs(6)).toEqual([1, 3, 5]);
  expect(pairs(5)).toEqual([1, 3]);
});
