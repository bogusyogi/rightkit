import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { dirname, join, resolve } from "node:path";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createFullscreenControls, createWindowControlLabels, formatChord, getPlatform, normalizePlatform, platformCapabilities } from "./index.js";
import * as ordinaryEntry from "./index.js";
import { bootstrapQaPlatform, resolveQaPlatform, getPlatform as getQaPlatform } from "./qa.js";

const here = dirname(fileURLToPath(import.meta.url));
const override = (): string | undefined => globalThis.__RIGHTKIT_QA_PLATFORM__;

describe("platform primitives and the QA gate", () => {
  it("the ordinary entry omits the QA query/env implementation", () => {
    assert.equal("resolveQaPlatform" in ordinaryEntry, false);
    assert.equal("bootstrapQaPlatform" in ordinaryEntry, false);
  });

  it("the ordinary compiled output carries no QA control", () => {
    const qaControl = /RIGHTKIT_QA_PLATFORM|bootstrapQaPlatform|resolveQaPlatform|configureQaPlatform|@rightkit\/platform-ui\/qa/;
    const pending = [join(here, "index.js"), join(here, "headless.js")];
    const reachable = new Set<string>();
    while (pending.length) {
      const file = pending.pop()!;
      if (reachable.has(file)) continue;
      reachable.add(file);
      const text = readFileSync(file, "utf8");
      for (const match of text.matchAll(/(?:from\s*|import\s*\()\s*["'](\.[^"']+)["']/g)) pending.push(resolve(dirname(file), match[1]));
    }
    assert.ok(reachable.size >= 2);
    assert.match(readFileSync(join(here, "qa.js"), "utf8"), qaControl, "the QA entry itself carries what this looks for");
    assert.deepEqual([...reachable].filter((file) => qaControl.test(readFileSync(file, "utf8"))), []);
  });

  it("normalizes platform names", () => {
    const cases = [["macos", "macos"], ["ios", "ios"], ["windows", "windows"], ["linux", "linux"], ["Win32", "windows"], ["win32", "windows"], ["win", "windows"], ["mac", "macos"], ["darwin", "macos"], ["android", "unknown"], ["made-up", "unknown"]];
    for (const [raw, platform] of cases) assert.equal(normalizePlatform(raw), platform, raw);
  });

  it("resolves a query or environment override only behind the QA gate", () => {
    assert.equal(resolveQaPlatform({ query: "?qa=1&qaPlatform=Win32" }), "windows");
    assert.equal(resolveQaPlatform({ query: "?qa=0&qaPlatform=macos" }), undefined);
    assert.equal(resolveQaPlatform({ query: "?qaPlatform=macos" }), undefined);
    assert.equal(resolveQaPlatform({ env: { RIGHTKIT_QA: "1", RIGHTKIT_QA_PLATFORM: "macos" } }), "macos");
    assert.equal(resolveQaPlatform({ env: { RIGHTKIT_QA: "0", RIGHTKIT_QA_PLATFORM: "windows" } }), undefined);
  });

  it("bootstraps the global override from gated input and clears a stale one", () => {
    assert.equal(bootstrapQaPlatform({ query: "?qa=1&qaPlatform=android" }), "unknown");
    assert.equal(override(), "unknown");
    globalThis.__RIGHTKIT_QA_PLATFORM__ = "windows";
    assert.equal(bootstrapQaPlatform({ query: "?qa=0&qaPlatform=macos" }), undefined);
    assert.equal(override(), undefined);
  });

  it("the QA entry honours a later override; ordinary detection never does", () => {
    const platform = getPlatform();
    for (const forced of ["windows", "macos"]) {
      globalThis.__RIGHTKIT_QA_PLATFORM__ = forced;
      assert.equal(getQaPlatform(), forced);
      assert.equal(getPlatform(), platform);
    }
    delete globalThis.__RIGHTKIT_QA_PLATFORM__;
  });

  it("formats a chord per OS, side modifiers and ctrlormeta included", () => {
    assert.deepEqual(formatChord("mod+alt+shift+space", "macos"), ["⌘", "⌥", "⇧", "Space"]);
    assert.deepEqual(formatChord("mod+alt+shift+space", "windows"), ["Ctrl", "Alt", "Shift", "Space"]);
    assert.deepEqual(formatChord("record", "ios"), ["Record"]);
    assert.deepEqual(formatChord("rctrl+alt+k", "windows"), ["Right Ctrl", "Alt", "K"]);
    for (const [platform, key] of [["macos", "⌘/⌃"], ["windows", "Ctrl/Win"], ["linux", "Ctrl/Win"], ["ios", "Touch"], ["unknown", "Ctrl/Meta"]] as const) {
      assert.deepEqual(formatChord("ctrlormeta+k", platform), [key, "K"]);
    }
  });

  it("states capabilities per platform", () => {
    assert.equal(platformCapabilities("macos").nativeTrafficLights, true);
    assert.equal(platformCapabilities("windows").customCaptionButtons, true);
    assert.equal(platformCapabilities("ios").desktopWindowControls, false);
  });

  it("enter and exit fullscreen ask the host for opposite states; labels can be overridden", async () => {
    const asked: boolean[] = [];
    const controls = createFullscreenControls({ setFullscreen: async (value) => void asked.push(value) });
    await controls.enterFullscreen();
    await controls.exitFullscreen();
    assert.deepEqual(asked, [true, false]);
    const labels = createWindowControlLabels({ close: "Close inspector" });
    assert.deepEqual([labels.close, labels.minimize], ["Close inspector", "Minimize window"]);
  });
});
