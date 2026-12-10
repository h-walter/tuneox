import { expect, test } from "bun:test";
import { meterFill } from "../components/decks/MixerPanel";

test("meters run from −48 dBFS to full scale", () => {
  expect(meterFill(0)).toBe(0);
  expect(meterFill(1)).toBe(1);
  expect(meterFill(2)).toBe(1);
  expect(meterFill(Math.pow(10, -24 / 20))).toBeCloseTo(0.5);
  expect(meterFill(Math.pow(10, -60 / 20))).toBe(0);
});
