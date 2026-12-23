import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as headless from "./headless.js";

const here = dirname(fileURLToPath(import.meta.url));

test("chords format without detecting the platform", () => {
  assert.deepEqual(headless.formatChord("mod+shift+p", "macos"), ["⌘", "⇧", "P"]);
  assert.deepEqual(headless.formatChord("mod+shift+p"), ["Mod", "Shift", "P"]);
  assert.deepEqual(headless.formatChord("lalt+ralt+rctrl+lshift", "macos"), ["Left Option", "Right Option", "Right Control", "Left Shift"]);
  assert.deepEqual(headless.formatChord("lalt+ralt+lctrl+rshift", "windows"), ["Left Alt", "Right Alt", "Left Ctrl", "Right Shift"]);
  assert.deepEqual(headless.formatChord("mod+esc", "macos", { labels: { esc: "esc" } }), ["⌘", "esc"]);
  assert.deepEqual(headless.formatChord("mod+space", "unknown", { labels: { mod: "Ctrl" } }), ["Ctrl", "Space"]);
});

test("a floating panel stays inside the viewport", () => {
  const style = headless.floatingPanelStyle({ x: 990, y: 700, width: 200, estimatedHeight: 100, viewportWidth: 1000, viewportHeight: 768 });
  assert.ok(style.left + 200 <= 1000);
  assert.ok(style.top + 100 <= 768);
});

test("nothing reachable from the headless entry imports @tauri-apps/plugin-os", () => {
  const pending = [join(here, "headless.js")];
  const reached = new Set<string>();
  while (pending.length) {
    const file = pending.pop()!;
    if (reached.has(file)) continue;
    reached.add(file);
    const text = readFileSync(file, "utf8");
    assert.doesNotMatch(text, /(?:from\s*|import\s*\(\s*)["']@tauri-apps\/plugin-os["']/, file);
    for (const match of text.matchAll(/(?:from\s*|import\s*\(\s*)["'](\.[^"']+)["']/g)) pending.push(resolve(dirname(file), match[1]));
  }
  assert.ok(reached.size > 1);
});
