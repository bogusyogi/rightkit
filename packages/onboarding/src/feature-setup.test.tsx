// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { loadSetupProgress, useFeatureSetup, writeSetupSetting, type SetupSettingsHost } from "./feature-setup.js";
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

function setup(host: SetupSettingsHost, stored: Record<string, unknown>) {
  const progress = memory();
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
  const set = vi.fn(async (key: string) => ({ status: key === "edge" ? "rejected" : "committed", reason: "no" }));
  const stored = { scan: false, edge: "left" };
  const { view, progress } = setup({ read: async () => stored, set }, stored);
  await waitFor(() => expect(view.result.current.progress?.first).toBe(true));
  expect(view.result.current.missing.map((p) => p.id)).toEqual(["disk"]);
  act(() => view.result.current.set("edge", "right"));
  await act(async () => { await expect(view.result.current.commit()).rejects.toThrow("1 not saved"); });
  expect(set.mock.calls.map(([key]) => key)).toEqual(["scan", "edge"]);
  expect(view.result.current.progress?.commit).toEqual({ status: "partial", failed: { edge: "no" } });
  act(() => view.result.current.set("edge", "left"));
  await act(() => view.result.current.commit());
  expect(set).toHaveBeenLastCalledWith("done", true);
  await waitFor(() => expect((progress.values[KEY] as { commit: { status: string } }).commit.status).toBe("done"));
});
