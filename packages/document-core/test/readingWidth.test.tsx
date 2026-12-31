// @vitest-environment jsdom
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

const bridge = vi.hoisted(() => ({ values: {} as Record<string, unknown> }));

vi.mock("../src/state/tauriBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/state/tauriBridge")>()),
  nativeSettingsBackend: () => ({
    load: async () => ({ values: bridge.values, revision: 1 }),
    patch: async () => ({ values: bridge.values, revision: 2 }),
  }),
}));

import { SettingsProvider, useSettings } from "../src/settings/settings";

// Node's own `localStorage` hides the page's.
vi.stubGlobal("localStorage", (globalThis as unknown as { jsdom: { window: Window } }).jsdom.window.localStorage);

const wrapper = ({ children }: { children: ReactNode }) => <SettingsProvider>{children}</SettingsProvider>;

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("reading width from a saved document", () => {
  it.each([
    [{ themeId: "obsidian-iris", readingWidthMode: "full" }, "full"],
    [{ themeId: "obsidian-iris", readingWidthMode: "column" }, "column"],
    [{ themeId: "obsidian-iris" }, "full"],
  ])("loads %o as %s", async (values, mode) => {
    bridge.values = { ...values, fontSizePx: 19 };
    const { result } = renderHook(() => useSettings(), { wrapper });
    await waitFor(() => expect(result.current.settings.fontSizePx).toBe(19));
    expect(result.current.settings.readingWidthMode).toBe(mode);
  });
});
