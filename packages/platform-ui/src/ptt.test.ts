import { test } from "node:test";
import assert from "node:assert/strict";
import { isWindowsPttKeyEvent, pushToTalkKeyName } from "./ptt.js";

test("the Windows push-to-talk preview accepts only the configured key", () => {
  assert.equal(isWindowsPttKeyEvent("AltRight", "ralt"), true);
  assert.equal(isWindowsPttKeyEvent("AltLeft", "ralt"), false);
  assert.equal(isWindowsPttKeyEvent("AltLeft", "lalt"), true);
  assert.equal(isWindowsPttKeyEvent("AltRight", "lalt"), false);
  assert.equal(isWindowsPttKeyEvent("ControlLeft", "ralt"), false);
  assert.equal(isWindowsPttKeyEvent("ControlRight", "rctrl"), true);
  assert.equal(isWindowsPttKeyEvent("ControlLeft", "rctrl"), false);
});

test("names the push-to-talk key, falling back where the hook does", () => {
  assert.equal(pushToTalkKeyName("macos", "ctrl"), "Control");
  assert.equal(pushToTalkKeyName("macos", "lalt"), "Left Option");
  assert.equal(pushToTalkKeyName("macos", "rctrl"), "Control");
  assert.equal(pushToTalkKeyName("windows", "lalt"), "Left Alt");
  assert.equal(pushToTalkKeyName("windows", "rctrl"), "Right Ctrl");
  assert.equal(pushToTalkKeyName("windows", "ctrl"), "Right Alt");
});
