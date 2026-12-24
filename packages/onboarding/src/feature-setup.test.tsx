// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { loadSetupProgress, useFeatureSetup, withStandardNeeds, writeSetupSetting, type SetupFeature, type SetupSettingsHost } from "./feature-setup.js";
import type { SettingsBackend } from "./types.js";

afterEach(cleanup);

const KEY = "setup";
const words = { saveFailed: "save", notRunning: "not running", noConfirm: "no confirm", notSaved: (n: number) => `${n} not saved`, markFailed: (why: string) => why };

function memory(values: Record<string, unknown> = {}): SettingsBackend & { values: Record<string, unknown> } {
  return {
    values,
    load: async () => ({ values: { ...values }, revision: 1 }),
    patch: async (patch) => {
      Object.assign(values, patch);
      return { values: { ...values }, revision: 2 };
    },
  };
}

function setup(host: SetupSettingsHost, stored: Record<string, unknown>, progress = memory()) {
  const view = renderHook(() => useFeatureSetup({
    progress, progressKey: KEY, host, stored, settled: true, doneKey: "done",
    features: [{ key: "scan", needs: ["disk"] }, { key: "absent" }], choices: [{ key: "edge" }],
    permissions: [{ id: "disk", title: "Disk", status: "off" }], explains: () => true, request: async () => undefined, reload: () => undefined, words,
  }));
  return { progress, view };
}

it("reads only progress of its own version", async () => {
  expect(await loadSetupProgress(memory({ [KEY]: { version: 2, first: true } }), KEY)).toBeNull();
  const saved = await loadSetupProgress(memory({ [KEY]: { version: 1, first: false, deferred: ["a", 1], commit: { status: "writing" } } }), KEY);
  expect(saved).toEqual({ version: 1, first: false, draft: {}, deferred: ["a"], commit: { status: "idle", failed: {} } });
});

it("says why a setting was not saved", async () => {
  const host = (answer: () => Promise<{ status?: string; reason?: string } | null>): SetupSettingsHost => ({ read: async () => ({ a: true }), set: answer });
  expect(await writeSetupSetting(host(async () => ({ status: "rejected", reason: "locked" })), "a", true, "none")).toBe("locked");
  expect(await writeSetupSetting(host(async () => ({ status: "not_saved" })), "a", true, "none")).toBe("not_saved");
  expect(await writeSetupSetting(host(async () => ({ status: "pending" })), "a", true, "none")).toBeNull();
});

it("writes the picks that differ, and marks setup finished only when all were saved", async () => {
  const writes: [string, unknown][] = [];
  const set = async (key: string, value: unknown) => {
    writes.push([key, value]);
    return { status: key === "edge" ? "rejected" : "committed", reason: "no" };
  };
  const stored = { scan: false, edge: "left" };
  const { view, progress } = setup({ read: async () => stored, set }, stored);
  await waitFor(() => expect(view.result.current.progress?.first).toBe(true));
  expect(view.result.current.missing.map((p) => p.id)).toEqual(["disk"]);
  act(() => view.result.current.set("edge", "right"));
  await act(async () => { await expect(view.result.current.commit()).rejects.toThrow("1 not saved"); });
  expect(writes.map(([key]) => key)).toEqual(["scan", "edge"]);
  expect(view.result.current.progress?.commit).toEqual({ status: "partial", failed: { edge: "no" } });
  act(() => view.result.current.set("edge", "left"));
  await act(() => view.result.current.commit());
  expect(writes.at(-1)).toEqual(["done", true]);
  await waitFor(() => expect((progress.values[KEY] as { commit: { status: string } }).commit.status).toBe("done"));
});

it("saves no progress over one that could not be read", async () => {
  const progress = memory();
  const load = progress.load;
  progress.load = async () => { throw new Error("locked"); };
  const stored = { scan: false, edge: "left" };
  const { view } = setup({ read: async () => stored, set: async () => null }, stored, progress);
  await waitFor(() => expect(view.result.current.saveError).not.toBeNull());
  expect(view.result.current.progress).toBeNull();
  expect(progress.values[KEY]).toBeUndefined();
  progress.load = load;
});

it("starts a finished setup from the stored settings, not from what was picked then", async () => {
  const progress = memory({ [KEY]: { version: 1, first: true, draft: { scan: true }, deferred: [], commit: { status: "done", failed: {} } } });
  const stored = { scan: false, edge: "left", done: true };
  const { view } = setup({ read: async () => stored, set: async () => null }, stored, progress);
  await waitFor(() => expect(view.result.current.progress?.first).toBe(false));
  expect(view.result.current.on("scan")).toBe(false);
});

it("does not replay progress kept from before setup was finished", async () => {
  const progress = memory({ [KEY]: { version: 1, first: true, draft: { scan: true }, deferred: [], commit: { status: "idle", failed: {} } } });
  const stored = { scan: false, edge: "left", done: true };
  const { view } = setup({ read: async () => stored, set: async () => null }, stored, progress);
  await waitFor(() => expect(view.result.current.progress?.first).toBe(false));
  expect(view.result.current.on("scan")).toBe(false);
});

it("reads the progress again after a failed read", async () => {
  const progress = memory();
  const load = progress.load;
  let failures = 1;
  progress.load = async () => {
    if (failures-- > 0) throw new Error("locked");
    return load();
  };
  const stored = { scan: false, edge: "left" };
  const { view } = setup({ read: async () => stored, set: async () => null }, stored, progress);
  await waitFor(() => expect(view.result.current.progress?.first).toBe(true), { timeout: 5000 });
  expect(view.result.current.saveError).toBeNull();
});

it("keeps the draft across a restart and writes no setting before the commit", async () => {
  const writes: string[] = [];
  const stored = { scan: true, edge: "left", done: true };
  const host: SetupSettingsHost = { read: async () => stored, set: async (key) => { writes.push(key); return null; } };
  const before = setup(host, stored);
  await waitFor(() => expect(before.view.result.current.progress?.first).toBe(false));
  act(() => before.view.result.current.set("scan", false));
  await waitFor(() => expect((before.progress.values[KEY] as { draft: unknown }).draft).toEqual({ scan: false }));
  before.view.unmount();
  const after = setup(host, stored, before.progress);
  await waitFor(() => expect(after.view.result.current.progress).not.toBeNull());
  expect(after.view.result.current.on("scan")).toBe(false);
  expect(after.view.result.current.pick("edge")).toBe("left");
  expect(writes).toEqual([]);
});

it("gives each standard feature its permissions and leaves another as it was", () => {
  const features: SetupFeature[] = [{ key: "hubAutoScan" }, { key: "windowManagementEnabled" }, { key: "nearbyEnabled" }, { key: "own", needs: ["x"] }, { key: "launchAtLogin" }];
  expect(withStandardNeeds(features).map((f) => f.needs)).toEqual([["fullDiskAccess"], ["accessibility"], ["localNetwork"], ["x"], undefined]);
});
