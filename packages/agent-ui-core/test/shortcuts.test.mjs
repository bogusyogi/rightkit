import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { createShortcutRegistry } from "@rightkit/react-shell";
import {
  formatShortcutForDisplay,
  getShortcutConflict,
  isMacOS,
  isRiskyBrowserShortcut,
  normalizeCombo,
  parseShortcut,
  toRightKitChord,
  UNASSIGNED_SHORTCUT,
} from "../dist/lib/shortcuts/bindings.js";
import { eventMatchesShortcutPrefix, isShortcutPrefixHeld } from "../dist/lib/shortcuts/prefixChords.js";
import {
  getCustomizableShortcutActions,
  getEffectiveShortcutCombo,
  getShortcutAction,
  getShortcutBindingConflicts,
  SHORTCUT_SCHEMA,
} from "../dist/lib/shortcuts/schema.js";
import { cancelPendingShortcut, registerShortcut, syncShortcutBindings } from "../dist/lib/shortcuts/dispatcher.js";
import { shortcutActionWords } from "../dist/lib/shortcuts/schema.js";

test("an action id reads as its words, as written", () => {
  assert.equal(shortcutActionWords("toggle_side_panel"), "toggle side panel");
});

test("combos are normalized, parsed and formatted up to two chords", () => {
  assert.equal(normalizeCombo(" command + S   P "), "mod+s p");
  assert.equal(parseShortcut("mod+s p").chords.length, 2);
  assert.equal(formatShortcutForDisplay("mod+s p", "Unassigned", "other"), "Ctrl + S, P");
  assert.equal(normalizeCombo("mod+s p q"), "");
  assert.equal(parseShortcut("mod+s p q"), undefined);
  assert.equal(formatShortcutForDisplay(UNASSIGNED_SHORTCUT), "Unassigned");
  assert.equal(toRightKitChord(UNASSIGNED_SHORTCUT), null);
  assert.equal(toRightKitChord("mod+comma"), "mod+,");
  assert.equal(toRightKitChord("mod+k t"), "mod+k t");
  assert.equal(toRightKitChord("mod+alt+arrowleft"), "mod+alt+arrowleft");
  assert.equal(toRightKitChord("ctrl+]"), "ctrl+]");
  assert.equal(formatShortcutForDisplay("mod+ctrl+shift+alt+n", "Unassigned", "macos"), "⌘ + ⌃ + ⇧ + ⌥ + N");
  assert.equal(formatShortcutForDisplay("alt", "Unassigned", "other"), "Alt");
  assert.equal(isRiskyBrowserShortcut("mod+s p"), true);
});

test("exact and prefix conflicts are reported; sibling sequences are allowed", () => {
  assert.equal(getShortcutConflict("mod+s", "mod+s"), "exact");
  assert.equal(getShortcutConflict("mod+s", "mod+s p"), "prefix");
  assert.equal(getShortcutConflict("mod+s p", "mod+s"), "prefix");
  assert.equal(getShortcutConflict("mod+s p", "mod+s q"), undefined);
  assert.equal(getShortcutConflict("mod+alt", "mod+alt+1"), undefined);
});

test("held-modifier prefixes are matched and inspected", () => {
  const press = (held) => ({ key: "1", code: "1", metaKey: held && isMacOS(), ctrlKey: held && !isMacOS(), shiftKey: false, altKey: false });
  const modKey = isMacOS() ? "meta" : "control";
  assert.equal(eventMatchesShortcutPrefix(press(true), "mod"), true);
  assert.equal(eventMatchesShortcutPrefix(press(false), "mod"), false);
  assert.equal(eventMatchesShortcutPrefix(press(true), "mod+p", new Set([modKey, "p"])), true);
  assert.equal(isShortcutPrefixHeld("mod+p", new Set([modKey, "p"])), true);
  assert.equal(isShortcutPrefixHeld(UNASSIGNED_SHORTCUT, new Set([modKey])), false);
});

test("the schema has unique ids, normalized valid defaults and no shared default", () => {
  const ids = SHORTCUT_SCHEMA.map((a) => a.id);
  assert.equal(new Set(ids).size, ids.length);
  for (const action of SHORTCUT_SCHEMA) {
    assert.equal(normalizeCombo(action.defaultBinding), action.defaultBinding, action.id);
    const count = parseShortcut(action.defaultBinding).chords.length;
    assert.ok(count >= 1 && count <= 2, action.id);
  }
  const bindings = SHORTCUT_SCHEMA.map((a) => getEffectiveShortcutCombo(a.id));
  assert.equal(new Set(bindings).size, bindings.length);
  assert.deepEqual([...new Set(SHORTCUT_SCHEMA.map((a) => a.category))], ["session", "models", "panels", "navigation", "application"]);
  const customizable = getCustomizableShortcutActions();
  assert.ok(customizable.length > 0);
  assert.ok(customizable.every((a) => a.settingsLabelKey.endsWith(`${a.id}.label`)));
});

test("leader and held-prefix defaults, overrides and conflicts", () => {
  assert.equal(getShortcutAction("open_draft_project_picker").defaultBinding, "mod+k p");
  assert.equal(getShortcutAction("open_session_list").defaultBinding, "mod+k l");
  assert.equal(getShortcutAction("open_help").defaultBinding, "mod+k h");
  assert.equal(getShortcutAction("switch_session_tab").defaultBinding, "mod");
  assert.equal(getShortcutAction("switch_context_surface").defaultBinding, "mod+alt");
  assert.equal(getEffectiveShortcutCombo("new_chat", { new_chat: "mod+k" }), "mod+k");
  assert.equal(getEffectiveShortcutCombo("new_chat", { new_chat: "mod+k x y" }), "mod+n");
  assert.equal(getEffectiveShortcutCombo("save_file", { save_file: UNASSIGNED_SHORTCUT }), "mod+s");
  assert.equal(getEffectiveShortcutCombo("unknown", { unknown: "mod+z" }), "");
  const kind = (combo, id) => getShortcutBindingConflicts("new_chat", combo).find((c) => c.action.id === id)?.kind;
  assert.equal(kind("mod+p", "open_command_palette"), "exact");
  assert.equal(kind("mod+f", "find_in_file"), "exact");
  assert.equal(kind("mod+s x", "save_file"), "prefix");
  assert.equal(kind("mod+k", "open_session_list"), "prefix");
});

const key = (value, options = {}) => ({
  key: value,
  code: /^[a-z]$/i.test(value) ? `Key${value.toUpperCase()}` : value,
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  repeat: false,
  isComposing: false,
  defaultPrevented: false,
  target: null,
  preventDefault() {},
  ...options,
});
const registryOnWindows = () => createShortcutRegistry({ platform: "windows", sequenceTimeout: 3000 });
function add(registry, calls, def, result) {
  registerShortcut({ label: def.id, run: () => (calls.push(def.id), result), ...def }, registry);
}

test("schema sequences dispatch and re-match after a mismatch", () => {
  const registry = registryOnWindows();
  const calls = [];
  add(registry, calls, { id: "open_help" });
  add(registry, calls, { id: "shell.x", chord: "x" });
  assert.equal(registry.handle(key("k", { ctrlKey: true })), true);
  assert.equal(registry.handle(key("x")), true);
  assert.equal(registry.handle(key("k", { ctrlKey: true })), true);
  assert.equal(registry.handle(key("h")), true);
  assert.deepEqual(calls, ["shell.x", "open_help"]);
});

test("a pending sequence expires after three seconds and clears on cancel", () => {
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: 0 });
  try {
    const registry = registryOnWindows();
    const calls = [];
    add(registry, calls, { id: "open_help" });
    registry.handle(key("k", { ctrlKey: true }));
    mock.timers.tick(2999);
    assert.equal(registry.handle(key("h")), true);
    registry.handle(key("k", { ctrlKey: true }));
    mock.timers.tick(3001);
    assert.equal(registry.handle(key("h")), false);
    registry.handle(key("k", { ctrlKey: true }));
    cancelPendingShortcut(registry);
    assert.equal(registry.handle(key("h")), false);
    assert.deepEqual(calls, ["open_help"]);
  } finally {
    mock.timers.reset();
  }
});

test("bare keys fire while typing; a declining handler does not consume the key", () => {
  const registry = registryOnWindows();
  const calls = [];
  add(registry, calls, { id: "shell.help", chord: "?" });
  add(registry, calls, { id: "shell.x", chord: "x" }, false);
  assert.equal(registry.handle(key("?", { shiftKey: true, target: { closest: () => ({}) } })), true);
  assert.equal(registry.handle(key("x")), false);
});

test("auto-repeat is ignored unless the binding opts in, and a refused repeat is not handled", () => {
  const registry = registryOnWindows();
  const calls = [];
  add(registry, calls, { id: "shell.once", chord: "mod+j" });
  add(registry, calls, { id: "shell.held", chord: "mod+l", repeat: true });
  add(registry, calls, { id: "shell.refuses", chord: "x" }, false);
  assert.equal(registry.handle(key("j", { ctrlKey: true })), true);
  assert.equal(registry.handle(key("j", { ctrlKey: true, repeat: true })), false);
  assert.equal(registry.handle(key("l", { ctrlKey: true })), true);
  assert.equal(registry.handle(key("l", { ctrlKey: true, repeat: true })), true);
  assert.deepEqual(calls, ["shell.once", "shell.held", "shell.held"]);
  let prevented = 0;
  const preventDefault = () => (prevented += 1);
  assert.equal(registry.handle(key("x", { preventDefault })), false);
  assert.equal(registry.handle(key("x", { repeat: true, preventDefault })), false);
  assert.equal(prevented, 0);
});

test("stored overrides, unassigned bindings and conflicts apply to the registry", () => {
  const registry = registryOnWindows();
  const calls = [];
  add(registry, calls, { id: "open_settings" });
  assert.equal(registry.handle(key(",", { ctrlKey: true })), true);
  syncShortcutBindings({ open_settings: "mod+y" }, registry);
  assert.equal(registry.handle(key(",", { ctrlKey: true })), false);
  assert.equal(registry.handle(key("y", { ctrlKey: true })), true);
  syncShortcutBindings({ open_settings: UNASSIGNED_SHORTCUT }, registry);
  assert.equal(registry.list()[0].unassigned, true);
  assert.equal(registry.handle(key("y", { ctrlKey: true })), false);
  syncShortcutBindings({}, registry);
  assert.deepEqual(registry.overrides(), {});
  assert.deepEqual(calls, ["open_settings", "open_settings"]);
  add(registry, calls, { id: "open_help" });
  syncShortcutBindings({ open_help: "mod+k" }, registry);
  assert.deepEqual(registry.conflicts(), []);
  add(registry, calls, { id: "shell.k", chord: "mod+k" });
  assert.deepEqual(registry.conflicts().map((c) => c.kind), ["exact"]);
});

test("a host can join the keys of a shortcut its own way", () => {
  assert.equal(formatShortcutForDisplay("mod+n", "Unassigned", "macos", " "), "⌘ N");
  assert.equal(formatShortcutForDisplay("mod+n", "Unassigned", "other", " "), "Ctrl N");
});
