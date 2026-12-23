import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { settleShortcutRecordingState, updateShortcutRecordingState } from "../dist/components/settings/keyboard/shortcutRecording.js";
import KeyboardShortcutsSettings, { readShortcutOverrides, SHORTCUT_OVERRIDES_STORAGE_KEY } from "../dist/components/settings/keyboard/KeyboardShortcutsSettings.js";
import DiagnosticsTab from "../dist/components/settings/tabs/DiagnosticsTab.js";
import { diagnosticsCardStatusClass, diagnosticsLabel, diagnosticsStatusClass } from "../dist/components/settings/tabs/shared.js";
import { summarizeAppleSync } from "../dist/hooks/useAppleSync.js";
import ProvidersTab from "../dist/components/settings/tabs/ProvidersTab.js";
import ConductorsTab from "../dist/components/settings/tabs/ConductorsTab.js";
import AnalyticsConsentCard from "../dist/components/settings/analytics/AnalyticsConsentCard.js";
import CliUpdatePanel from "../dist/components/settings/cliUpdate/CliUpdatePanel.js";
import PluginContributionHost from "../dist/components/PluginContributionHost.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};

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

test("the shortcut inventory is grouped and shows an override", () => {
  has(render(KeyboardShortcutsSettings, { initialOverrides: { new_chat: "alt+n" } }), "Keyboard shortcuts", "Session", "New Chat", "Alt + N");
});

test("a malformed stored shortcut file is ignored", () => {
  withStorage({ [SHORTCUT_OVERRIDES_STORAGE_KEY]: "not json" }, () => {
    assert.deepEqual(readShortcutOverrides({ open_settings: "mod+comma" }), { open_settings: "mod+comma" });
  });
});

const diagnostics = (over = {}) => render(DiagnosticsTab, {
  config: null, report: null, supportBundle: null, supportBundlePending: null, instructionStatus: null, loading: false, error: null,
  onRefresh: noop, onCreateBundle: noop, onDownloadBundle: noop, ...over,
});

test("diagnostics says when no support bundle was created", () => {
  has(diagnostics(), "Support bundle", "No bundle created this session", "Create bundle");
});

test("a created support bundle shows its counts and that nothing is uploaded", () => {
  has(diagnostics({ supportBundle: { bundleId: "bundle-1", fileName: "bundle-1.zip", byteLength: 2048, crashReports: 2, nativeArtifacts: 0, logEvents: 7, downloadUrl: "/diagnostics/bundles/bundle-1" } }),
    "bundle-1", "2048 bytes", "Crash reports", "Nothing is uploaded.");
});

test("both bundle buttons are disabled while a bundle is being created", () => {
  const html = diagnostics({ supportBundlePending: "create" });
  has(html, "Creating");
  assert.equal((html.match(/disabled=""/g) ?? []).length, 2);
});

test("a warning diagnostic check is shown as a warning", () => {
  const report = { verdict: "warn", checks: [{ id: "sandbox", label: "Sandbox tier", status: "warn", detail: "Landlock unavailable on this host.", fix: "Install landlock." }] };
  has(diagnostics({ report }), "Warn", "Landlock unavailable on this host.", "border-warning/40 text-warning");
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

const providers = () => render(ProvidersTab, { settings: null, config: { url: "http://127.0.0.1:5057", token: "test" }, onLoginCliProvider: noop });

test("the CLI provider card signs in through the vendor and never asks for a key", () => {
  const html = providers();
  has(html, "Claude Code", "Sign in with Claude");
  const cards = html.slice(html.indexOf('data-testid="provider-card-'));
  assert.doesNotMatch(cards, /\bAPI key\b/);
  lacks(cards, 'type="password"');
});

test("Kiro is never offered as a provider", () => {
  lacks(providers(), "Kiro");
});

const session = (driverKind, over = {}) => ({ id: "s1", title: "Codex driver", model: "", workspaceRoot: "/tmp", createdAt: "2026-07-27T00:00:00Z", updatedAt: "2026-07-27T00:00:00Z", driverKind, ...over });
const conductors = (selectedSession) => render(ConductorsTab, { config: null, selectedSession });

test("one card per external CLI shows install and auth state and no defaults for new sessions", () => {
  const html = conductors(null);
  has(html, "Conductors", ">Codex<", ">Claude<", "Installed", "Authenticated", "Governed tools");
  lacks(html, "Fable mode", "Execution backend", "New execution workspace", "Session defaults");
});

test("without a selected session the tab asks to select one", () => {
  has(conductors(null), "Select a session that runs on Codex or Claude");
});

test("a native session is asked for the same way", () => {
  has(conductors(session("native")), "Select a session that runs on Codex or Claude");
});

test("a Codex session gets its lifecycle controls", () => {
  has(conductors(session("codex")), "Codex driver", "Refresh binary", "Start", "Resume", "Interrupt", "Stop", "Gateway", "Vendor session id");
});

test("a Claude session gets its lifecycle controls", () => {
  has(conductors(session("claude", { id: "s2", title: "Claude driver" })), "Claude driver");
});

test("usage sharing is explained and is off until chosen", () => {
  const html = withStorage({}, () => render(AnalyticsConsentCard, {}));
  has(html, "Share anonymous usage data", "Prompts, project names and paths");
  lacks(html, 'checked=""');
});

test("a CLI whose status is unavailable says so and offers no install", () => {
  const html = render(CliUpdatePanel, { updates: [{ providerId: "codex", displayName: "Codex CLI", installedVersion: "1.2.3", latestVersion: null, state: "unavailable", canInstall: false, reason: "No latest-version check for this CLI." }] });
  has(html, 'aria-label="CLI updates"', "Status unavailable");
  assert.doesNotMatch(html, /<button[^>]*>[^<]*install/i);
});

test("hidden plugin status items are not shown and ungranted permissions are reported", () => {
  const projection = {
    pluginId: "demo.plugin", pluginName: "Demo Plugin", version: "1.0.0", description: "A demo plugin", commands: [], panels: [],
    statusBarItems: [{ id: "demo.status", text: "Ready", alignment: "right", pluginId: "demo.plugin", visible: false }],
    sessionActions: [], settings: {}, permissions: ["sessions.read"], unsupportedPermissions: ["filesystem.write"],
  };
  const html = render(PluginContributionHost, { projection });
  lacks(html, ">Ready<");
  has(html, "Unsupported permissions were not granted: filesystem.write");
});
