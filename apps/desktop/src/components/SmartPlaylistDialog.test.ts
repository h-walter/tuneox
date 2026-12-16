import { expect, test } from "bun:test";
import { ruleProblem } from "./SmartPlaylistDialog";

test("a rule that can't match says why", () => {
  expect(ruleProblem({ field: "genre", op: "contains", value: " " })).toContain("Genre");
  expect(ruleProblem({ field: "bpm", op: "between", value: "120", value2: "" })).toContain("both ends");
  expect(ruleProblem({ field: "bpm", op: "between", value: "130", value2: "99" })).toContain("back to front");
  expect(ruleProblem({ field: "bpm", op: "between", value: "99", value2: "130" })).toBeNull();
  expect(ruleProblem({ field: "genre", op: "empty", value: "" })).toBeNull();
});
