import { describe, expect, mock, test } from "bun:test";
import { emptyMixer, type MixerState } from "./types";

// The engine refuses every mixer change. The rest of the module stays, since
// the mock also reaches test files that run after this one.
const real = { ...(await import("./commands")) };
mock.module("./commands", () => ({
  ...real,
  commands: { ...real.commands, mixer: () => Promise.reject(new Error("invalid input: refused")) },
}));
const { mixerSet } = await import("./actions");
const { store } = await import("./store");

describe("mixer", () => {
  test("rejected mixer change restores the previous value", async () => {
    const engine: MixerState = emptyMixer();
    engine.channels[0].volume = 1;
    store.applyMixer(engine);

    mixerSet({ deck: 1, volume: 0.25 });
    expect(store.mixer.channels[0].volume).toBe(0.25);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(store.mixer.channels[0].volume).toBe(1);
  });
});
