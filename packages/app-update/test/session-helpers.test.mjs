import { test } from "node:test";
import assert from "node:assert/strict";
import { busyWhenStateIn, desktopUpdatePlatform, updateSessionLog } from "../dist/session-helpers.js";

test("busy states are the app's", () => {
  const busy = busyWhenStateIn(["recording"]);
  assert.equal(busy({ state: "recording" }), true);
  assert.equal(busy({ state: "idle" }), false);
  assert.equal(busy(null), false);
});

test("only desktop platforms are asked about", () => {
  assert.deepEqual(["macos", "windows", "ios"].map(desktopUpdatePlatform), ["macos", "windows", null]);
});

test("the log gets the kind and only an error's text", () => {
  const lines = [];
  const log = updateSessionLog((status, message) => lines.push([status, message]));
  log.onTransition({ kind: "ready", message: "no" });
  log.onTransition({ kind: "error", message: "bad" });
  log.onError(new Error("boom"));
  assert.deepEqual(lines, [["ready", undefined], ["error", "bad"], ["error", "Error: boom"]]);
});
