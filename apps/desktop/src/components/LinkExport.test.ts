import { expect, test } from "bun:test";
import { playerLabel } from "./LinkExport";

test("link export lists devices by role and number", () => {
  expect(playerLabel({ number: 2, name: "CDJ-3000", ip: "169.254.1.2", kind: "player" })).toBe("Player 2 · CDJ-3000");
  expect(playerLabel({ number: 33, name: "", ip: "169.254.1.9", kind: "mixer" })).toBe("Mixer 33 · 169.254.1.9");
});
