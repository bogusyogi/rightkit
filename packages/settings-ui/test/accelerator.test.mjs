import { test } from "node:test";
import assert from "node:assert/strict";
import { acceleratorFromEvent, chordKeys, sameChord } from "../dist/accelerator.js";
import { createPatchedSettings } from "../dist/value-store.js";
import { isMissingCommand } from "../dist/errors.js";

const key = (code, mods = {}) => ({ code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

test("an accelerator needs a modifier and a known key", () => {
  assert.equal(acceleratorFromEvent(key("KeyV", { ctrlKey: true, shiftKey: true }), "Win"), "Ctrl+Shift+V");
  assert.equal(acceleratorFromEvent(key("Comma", { metaKey: true }), "Cmd"), "Cmd+,");
  assert.equal(acceleratorFromEvent(key("KeyV"), "Win"), null);
  assert.equal(acceleratorFromEvent(key("ShiftLeft", { shiftKey: true }), "Win"), null);
});

test("chords compare without regard to modifier order or case", () => {
  assert.deepEqual(chordKeys("Ctrl++"), ["Ctrl", "+"]);
  assert.equal(sameChord("Ctrl+Shift+V", "shift+ctrl+v"), true);
  assert.equal(sameChord("Ctrl+V", "Ctrl+Shift+V"), false);
});

test("a refused patch puts the old value back", async () => {
  const settings = createPatchedSettings({ load: async () => ({ a: 1 }), apply: async () => Promise.reject(new Error("no")) });
  await settings.load();
  await settings.patch("a", 2);
  assert.deepEqual(settings.store.get(), { values: { a: 1 }, error: "no" });
});

test("a missing command is told apart from a failure", () => {
  assert.equal(isMissingCommand("command set_x not found"), true);
  assert.equal(isMissingCommand(new Error("disk full")), false);
});
