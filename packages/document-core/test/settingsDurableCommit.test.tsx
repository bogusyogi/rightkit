// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

interface Snapshot {
  values: Record<string, unknown>;
  revision: number;
}

// The settings bridge (`rightkit_settings_*`): `load` is the document, `save` is a top-level patch.
const bridge = vi.hoisted(() => ({
  load: vi.fn(async (): Promise<Snapshot> => ({ values: {}, revision: 0 })),
  save: vi.fn(
    async (_patch: Record<string, unknown>, _expectedRevision?: number): Promise<Snapshot> => ({
      values: {},
      revision: 0,
    }),
  ),
  toast: vi.fn(),
}));

vi.mock("../src/state/tauriBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/state/tauriBridge")>()),
  nativeSettingsBackend: () => ({ load: bridge.load, patch: bridge.save }),
}));
vi.mock("@rightkit/platform-ui/headless", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@rightkit/platform-ui/headless")>()),
  toast: bridge.toast,
}));

import { SettingsProvider, useSettings } from "../src/settings/settings";

// Node's own `localStorage` hides the page's.
vi.stubGlobal("localStorage", (globalThis as unknown as { jsdom: { window: Window } }).jsdom.window.localStorage);

const wrapper = ({ children }: { children: ReactNode }) => (
  <SettingsProvider>{children}</SettingsProvider>
);

// A neutral preference stands in for any durable change: `updateAsync` keeps its commit-first
// contract for every key, so a non-optimistic write needs no particular setting.
const CHANGE = { fontSizePx: 18 };

/** The calls `updateAsync` makes (no expected revision); the first-load seed patches expect one. */
const mergeCalls = () =>
  bridge.save.mock.calls.filter(([, expectedRevision]) => expectedRevision === undefined);

describe("durable settings commit", () => {
  beforeEach(() => {
    localStorage.clear();
    bridge.load.mockClear();
    bridge.save.mockReset();
    bridge.toast.mockClear();
    bridge.load.mockResolvedValue({ values: {}, revision: 0 });
  });

  afterEach(cleanup);

  it("rejects when the native commit fails and leaves the state untouched", async () => {
    bridge.save.mockImplementation(async () => {
      throw new Error("disk full");
    });
    const { result } = renderHook(() => useSettings(), { wrapper });
    await waitFor(() => expect(bridge.load).toHaveBeenCalled());
    const before = result.current.settings.fontSizePx;
    await act(async () => {
      await expect(result.current.updateAsync(CHANGE)).rejects.toThrow("disk full");
    });
    // Callers derive from this state: it must not have been moved optimistically.
    expect(result.current.settings.fontSizePx).toBe(before);
    expect(result.current.settings.fontSizePx).not.toBe(CHANGE.fontSizePx);
    // One error surface only: the caller's rejection, never the store's toast.
    expect(bridge.toast).not.toHaveBeenCalled();
    expect(mergeCalls()).toHaveLength(1);
  });

  it("rejects when the committed document lacks the key", async () => {
    bridge.save.mockImplementation(async () => ({ values: {}, revision: 1 }));
    const { result } = renderHook(() => useSettings(), { wrapper });
    await waitFor(() => expect(bridge.load).toHaveBeenCalled());
    const before = result.current.settings.fontSizePx;
    await act(async () => {
      await expect(result.current.updateAsync(CHANGE)).rejects.toThrow(/could not be saved/);
    });
    expect(result.current.settings.fontSizePx).toBe(before);
    expect(bridge.toast).not.toHaveBeenCalled();
    expect(mergeCalls()).toHaveLength(1);
  });

  it("resolves and updates state only after the committed document holds every key", async () => {
    bridge.save.mockImplementation(async (patch) => ({ values: patch, revision: 1 }));
    const { result } = renderHook(() => useSettings(), { wrapper });
    await waitFor(() => expect(bridge.load).toHaveBeenCalled());
    await act(async () => {
      await result.current.updateAsync(CHANGE);
    });
    await waitFor(() => expect(result.current.settings.fontSizePx).toBe(CHANGE.fontSizePx));
    // One durable write only: the store reloads instead of writing the same keys again.
    expect(mergeCalls()).toHaveLength(1);
    expect(bridge.toast).not.toHaveBeenCalled();
  });
});
