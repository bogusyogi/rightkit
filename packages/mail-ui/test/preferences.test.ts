import test from "node:test";
import assert from "node:assert/strict";
import type { SettingsBackend, SettingsSnapshot } from "@rightkit/settings-ui/core";
import {
  clearPref,
  createPanelBackend,
  flushPreferences,
  getPref,
  initPreferences,
  onPreferenceWriteError,
  setPref,
} from "../src/lib/preferences";

// A host with the owner's semantics (rightkit_settings_*): revision per commit, null removes a key,
// expectedRevision is compare-and-set and a stale one rejects with code "revision_conflict".
function fakeHost(initial: Record<string, unknown> = {}) {
  const host: {
    values: Record<string, unknown>;
    revision: number;
    patches: Record<string, unknown>[];
    failWith: unknown;
    snapshot(): SettingsSnapshot;
    backend: SettingsBackend;
  } = {
    values: { ...initial } as Record<string, unknown>,
    revision: initial && Object.keys(initial).length ? 1 : 0,
    patches: [] as Record<string, unknown>[],
    failWith: null as unknown,
    snapshot(): SettingsSnapshot {
      return { values: { ...host.values }, revision: host.revision };
    },
    backend: {
      async load(): Promise<SettingsSnapshot> {
        return host.snapshot();
      },
      async patch(patch: Record<string, unknown>, expectedRevision?: number): Promise<SettingsSnapshot> {
        if (host.failWith) throw host.failWith;
        if (expectedRevision !== undefined && expectedRevision !== host.revision) {
          throw Object.assign(new Error("settings changed"), { code: "revision_conflict" });
        }
        for (const [k, v] of Object.entries(patch)) {
          if (v === null) delete host.values[k];
          else host.values[k] = v;
        }
        host.patches.push(patch);
        host.revision += 1;
        return host.snapshot();
      },
    } satisfies SettingsBackend,
  };
  return host;
}

test("a read before initPreferences throws instead of answering defaults", () => {
  assert.throws(() => getPref("density"), /not loaded/);
});

test("stored values are read, missing keys answer their default, a wrong shape answers the default", async () => {
  const host = fakeHost({ density: "compact", undoDelay: 12, notify: "on", hiddenLabels: ["a", "b"] });
  await initPreferences(host.backend);
  assert.equal(getPref("density"), "compact");
  assert.equal(getPref("undoDelay"), 12);
  assert.equal(getPref("notify"), true, "a string where a boolean belongs falls to the default (true)");
  assert.deepEqual(getPref("hiddenLabels"), ["a", "b"]);
  assert.equal(getPref("sort"), "newest");
  assert.deepEqual(getPref("savedSearches"), []);
});

test("setPref is readable at once and reaches the host as one single-key compare-and-set patch", async () => {
  const host = fakeHost();
  await initPreferences(host.backend);
  setPref("sound", true);
  assert.equal(getPref("sound"), true);
  await flushPreferences();
  assert.deepEqual(host.values, { sound: true });
  assert.deepEqual(host.patches, [{ sound: true }]);
  assert.equal(host.revision, 1);
});

test("several writes are saved in order and the last value wins", async () => {
  const host = fakeHost();
  await initPreferences(host.backend);
  setPref("shownCals", ["a"]);
  setPref("shownCals", ["a", "b"]);
  setPref("calView", "week");
  await flushPreferences();
  assert.deepEqual(host.values, { shownCals: ["a", "b"], calView: "week" });
  assert.deepEqual(getPref("shownCals"), ["a", "b"]);
});

test("clearPref removes the key and the default answers again", async () => {
  const host = fakeHost({ density: "compact" });
  await initPreferences(host.backend);
  clearPref("density");
  assert.equal(getPref("density"), "comfortable");
  await flushPreferences();
  assert.deepEqual(host.values, {});
});

test("a revision conflict reloads the document and retries the write", async () => {
  const host = fakeHost({ density: "compact" });
  await initPreferences(host.backend);
  host.values.sort = "oldest"; // another writer committed in between
  host.revision += 1;
  setPref("sound", true);
  await flushPreferences();
  assert.deepEqual(host.values, { density: "compact", sort: "oldest", sound: true });
  assert.equal(getPref("sort"), "oldest", "the reload adopted the other writer's value");
  assert.equal(getPref("sound"), true);
});

test("a write the host refuses is taken back and reported", async () => {
  const host = fakeHost({ density: "compact" });
  await initPreferences(host.backend);
  const messages: string[] = [];
  const off = onPreferenceWriteError((m) => messages.push(m));
  host.failWith = { code: "storage", message: "the settings storage failed" };
  setPref("density", "comfortable");
  assert.equal(getPref("density"), "comfortable");
  await flushPreferences();
  await new Promise((r) => setImmediate(r));
  off();
  assert.equal(getPref("density"), "compact", "the confirmed document is readable again");
  assert.equal(messages.length, 1);
  assert.match(messages[0], /the settings storage failed/);
});

test("setPref rejects a value of the wrong shape before it is cached or sent", async () => {
  const host = fakeHost();
  await initPreferences(host.backend);
  assert.throws(() => setPref("density", "huge" as never), TypeError);
  assert.throws(() => setPref("undoDelay", -1), TypeError);
  assert.equal(host.patches.length, 0);
});

test("a confirmed settings-panel write is readable through the preferences", async () => {
  const host = fakeHost();
  await initPreferences(host.backend);
  const panel = createPanelBackend();
  const loaded = await panel.load();
  const next = await panel.patch({ "diagnostics.verbose": true }, loaded.revision);
  assert.equal(next.values["diagnostics.verbose"], true);
  assert.equal(getPref("diagnostics.verbose"), true);
  setPref("sound", true); // the app write continues from the revision the panel write produced
  await flushPreferences();
  assert.deepEqual(host.values, { "diagnostics.verbose": true, sound: true });
});
