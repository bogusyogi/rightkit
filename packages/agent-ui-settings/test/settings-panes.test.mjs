import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { settleShortcutRecordingState, updateShortcutRecordingState } from "../dist/components/settings/keyboard/shortcutRecording.js";
import { readShortcutOverrides, SHORTCUT_OVERRIDES_STORAGE_KEY } from "../dist/components/settings/keyboard/shortcutOverrides.js";
import { diagnosticsCardStatusClass, diagnosticsLabel, diagnosticsStatusClass } from "../dist/components/settings/tabs/shared.js";
import { summarizeAppleSync } from "../dist/hooks/useAppleSync.js";
import { telegramReadiness } from "../dist/components/settings/tabs/remote/telegramRules.js";
import CliUpdatePanel from "../dist/components/settings/cliUpdate/CliUpdatePanel.js";
import { largestGpuMemoryMb, localModelVram } from "../dist/components/settings/tabs/models/localModelVram.js";
const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
function withStorage(entries, run) {
  const values = new Map(Object.entries(entries));
  globalThis.localStorage = {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, String(value)),
    removeItem: (key) => values.delete(key),
    clear: () => values.clear(),
  };
  try {
    return run();
  } finally {
    delete globalThis.localStorage;
  }
}
const empty = { chords: [], livePreview: null, settled: false };
const key = (name, modifiers = {}) => ({
  key: name, code: /^[a-z]$/i.test(name) ? `Key${name.toUpperCase()}` : name,
  repeat: false, isComposing: false, altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, ...modifiers,
});
const down = (state, event) => updateShortcutRecordingState(state, event, "keydown");
test("held modifiers are previewed and cleared on release", () => {
  const pressed = down(empty, key("Control", { ctrlKey: true, shiftKey: true }));
  assert.equal(pressed.livePreview, "mod+shift");
  assert.equal(updateShortcutRecordingState(pressed, key("Control"), "keyup").livePreview, null);
});
test("recording waits after the first chord and settles after the second", () => {
  const first = down(empty, key("s", { ctrlKey: true }));
  const second = down(first, key("p"));
  const third = down(second, key("x"));
  assert.deepEqual([first.chords, first.settled], [["mod+s"], false]);
  assert.deepEqual([second.chords, second.settled], [["mod+s", "p"], true]);
  assert.deepEqual([third.chords, third.settled], [["x"], false]);
});
test("a single chord can be settled by timeout or Confirm", () => {
  const waiting = down(empty, key("s", { ctrlKey: true }));
  assert.deepEqual(settleShortcutRecordingState(waiting), { chords: ["mod+s"], livePreview: null, settled: true });
});
test("at most three keys are recorded, and repeats and IME input are ignored", () => {
  const previous = { chords: ["mod+k"], livePreview: null, settled: false };
  assert.deepEqual(down(previous, key("s", { ctrlKey: true, shiftKey: true })).chords, ["mod+k", "mod+shift+s"]);
  assert.deepEqual(down(previous, key("s", { ctrlKey: true, metaKey: true, shiftKey: true })).chords, ["mod+k"]);
  assert.deepEqual(down(empty, { ...key("k", { ctrlKey: true }), repeat: true }), empty);
  assert.deepEqual(down(empty, { ...key("k", { ctrlKey: true }), isComposing: true }), empty);
});
test("Enter and Escape are recorded and Backspace removes the last chord", () => {
  assert.deepEqual(down(empty, key("Enter")).chords, ["enter"]);
  assert.deepEqual(down(empty, key("Escape")).chords, ["escape"]);
  assert.deepEqual(down({ chords: ["mod+k", "mod+p"], livePreview: null, settled: true }, key("Backspace")), { chords: ["mod+k"], livePreview: null, settled: false });
  assert.deepEqual(down({ chords: ["mod+k"], livePreview: null, settled: false }, key("Backspace")), empty);
});
test("a malformed stored shortcut file is ignored", () => {
  withStorage({ [SHORTCUT_OVERRIDES_STORAGE_KEY]: "not json" }, () => {
    assert.deepEqual(readShortcutOverrides({ open_settings: "mod+comma" }), { open_settings: "mod+comma" });
  });
});
test("pass, warn and block are labelled", () => {
  assert.deepEqual(["pass", "warn", "block"].map(diagnosticsLabel), ["Pass", "Warn", "Block"]);
});
test("warn is never coloured like success or the accent", () => {
  for (const classes of [diagnosticsStatusClass("warn"), diagnosticsCardStatusClass("warn")]) {
    assert.match(classes, /warning/);
    assert.doesNotMatch(classes, /\baccent\b|accent-2/);
  }
});
test("pass is coloured as success and block as danger", () => {
  assert.match(diagnosticsStatusClass("pass"), /accent-2/);
  assert.match(diagnosticsStatusClass("block"), /danger/);
  assert.match(diagnosticsCardStatusClass("pass"), /accent-2/);
  assert.match(diagnosticsCardStatusClass("block"), /danger/);
});
const sync = (over = {}) => ({ keychainSyncEnabled: false, proResolutionEnabled: false, keychainReady: true, keychainDetail: null, consumptionSuppressed: false, proResolutionStatus: "off", supported: true, ...over });
test("Apple sync reports Off, On and the worst failing channel", () => {
  assert.deepEqual(summarizeAppleSync(sync()), { text: "Off", tone: "muted" });
  const on = { keychainSyncEnabled: true, proResolutionEnabled: true, proResolutionStatus: "ok" };
  assert.deepEqual(summarizeAppleSync(sync(on)), { text: "On", tone: "ok" });
  assert.deepEqual(summarizeAppleSync(sync({ ...on, keychainReady: false, keychainDetail: "Missing entitlement" })), { text: "Missing entitlement", tone: "warn" });
  assert.deepEqual(summarizeAppleSync(sync({ proResolutionEnabled: true, proResolutionStatus: "blocked_no_keychain" })), { text: "Waiting on iCloud Keychain", tone: "warn" });
  assert.equal(summarizeAppleSync(sync({ keychainSyncEnabled: true })).tone, "warn");
});
test("a CLI whose status is unavailable says so and offers no install", () => {
  const html = render(CliUpdatePanel, { updates: [{ providerId: "codex", displayName: "Codex CLI", installedVersion: "1.2.3", latestVersion: null, state: "unavailable", canInstall: false, reason: "No latest-version check for this CLI." }] });
  has(html, 'aria-label="CLI updates"', "Status unavailable");
  assert.doesNotMatch(html, /<button[^>]*>[^<]*install/i);
});
test("the largest GPU memory counts, and unreported memory is unknown", () => {
  assert.equal(largestGpuMemoryMb([{ memoryMb: 8192 }, { memoryMb: null }, { memoryMb: 24576 }]), 24576);
  assert.equal(largestGpuMemoryMb([{ memoryMb: null }]), null);
  assert.equal(largestGpuMemoryMb([]), null);
});
test("a model's VRAM target is the recommended size, else the minimum", () => {
  assert.deepEqual(localModelVram({ recommendedVramMb: 12000, minVramMb: 8000, detectedVramMb: 16000 }), { targetMb: 12000, detectedMb: 16000 });
  assert.deepEqual(localModelVram({ recommendedVramMb: null, minVramMb: 8000, detectedVramMb: null }), { targetMb: 8000, detectedMb: null });
  assert.deepEqual(localModelVram({ recommendedVramMb: null, minVramMb: null, detectedVramMb: 0 }), { targetMb: null, detectedMb: null });
});
test("Telegram without a token is blocked, and bindings follow the store rather than their number", () => {
  const status = { tokenConfigured: false, allowedUserCount: 0, longPollRequested: false, bindingStoreReadable: true, bindingCount: 0, runtime: null };
  const readiness = telegramReadiness(status);
  assert.deepEqual([readiness.bot, readiness.bindings, readiness.activeChats], ["block", "pass", "warn"]);
  assert.equal(telegramReadiness({ ...status, tokenConfigured: true }).bot, "warn");
  assert.equal(telegramReadiness({ ...status, tokenConfigured: true, allowedUserCount: 1 }).bot, "pass");
});
