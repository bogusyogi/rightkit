import { test } from "node:test";
import assert from "node:assert/strict";
import { isWindowsPttKeyEvent } from "./ptt.js";

test("the Windows push-to-talk preview accepts only the configured key", () => {
  assert.equal(isWindowsPttKeyEvent("AltRight", "ralt"), true);
  assert.equal(isWindowsPttKeyEvent("AltLeft", "ralt"), false);
  assert.equal(isWindowsPttKeyEvent("AltLeft", "lalt"), true);
  assert.equal(isWindowsPttKeyEvent("AltRight", "lalt"), false);
  assert.equal(isWindowsPttKeyEvent("ControlLeft", "ralt"), false);
  assert.equal(isWindowsPttKeyEvent("ControlRight", "rctrl"), true);
  assert.equal(isWindowsPttKeyEvent("ControlLeft", "rctrl"), false);
});
