import { test } from "node:test";
import assert from "node:assert/strict";
import { crashDetails } from "../dist/lib/crashSubsystem.js";

test("crash details are the heading, the message and the stack", () => {
  assert.equal(crashDetails("Pane: Files", { message: "boom", stack: "at x" }), "Pane: Files\nboom\nat x");
  assert.equal(crashDetails("Pane: Files", { message: "boom" }), "Pane: Files\nboom\n");
});
