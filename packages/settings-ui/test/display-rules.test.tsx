// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { deviceSyncRows, type SyncRowsWords } from "../src/device-sync.js";
import { licensePlanSlot } from "../src/sections.js";
import { createStoredPrefs, useStoredPrefs } from "../src/stored-prefs.js";

// Node 26 has its own `localStorage` global, undefined without --localstorage-file, and it hides jsdom's.
const stored = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", {
  configurable: true,
  value: {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => void stored.set(key, String(value)),
    removeItem: (key: string) => void stored.delete(key),
    clear: () => stored.clear(),
  },
});

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("licensePlanSlot", () => {
  it.each([
    { loaded: false, pro: false, shown: "checking" },
    { loaded: false, pro: true, shown: "checking" },
    { loaded: true, pro: false, shown: "upgrade" },
    { loaded: true, pro: true, shown: undefined },
  ])("loaded $loaded, pro $pro", ({ loaded, pro, shown }) => {
    expect(licensePlanSlot({ loaded, pro }, { checking: "checking", upgrade: "upgrade" })).toBe(shown);
  });
});

const words: SyncRowsWords = { supported: "S", unsupported: "U", otherPlatform: "O", ready: "R", syncing: "Y", bridge: "B", bridgeBlocked: "X" };
const rows = (input: Partial<Parameters<typeof deviceSyncRows>[0]>) => deviceSyncRows({ status: null, bridge: null, syncPlatform: true, ...input }, words);

describe("deviceSyncRows", () => {
  it("before the first status shows only the switch, off and unusable", () => {
    expect(rows({})).toEqual({ toggle: { description: "U", checked: false, disabled: true }, consent: false, activity: null, bridge: null });
    expect(rows({ syncPlatform: false }).toggle.description).toBe("O");
  });

  it.each([
    { supported: false, enabled: false, disabled: true },
    { supported: false, enabled: true, disabled: false },
    { supported: true, enabled: false, disabled: false },
    { supported: true, enabled: true, disabled: false },
  ])("supported $supported, enabled $enabled", ({ supported, enabled, disabled }) => {
    const out = rows({ status: { supported, enabled, state: "consent_needed" } });
    expect(out.toggle).toEqual({ description: supported ? "S" : "U", checked: enabled, disabled });
    expect(out.consent).toBe(enabled);
    expect(out.activity !== null).toBe(enabled);
    expect(out.bridge !== null).toBe(supported);
  });

  it.each([
    { state: "off", description: undefined },
    { state: "ready", description: "R" },
    { state: "syncing", description: "Y" },
    { state: "unavailable", description: undefined },
    { state: "consent_needed", description: undefined },
  ])("status line for $state: error, then detail, then the state's word", ({ state, description }) => {
    const status = { supported: true, enabled: true, state };
    expect(rows({ status, error: null }).activity).toEqual({ description });
    expect(rows({ status: { ...status, detail: "D" } }).activity).toEqual({ description: "D" });
    expect(rows({ status: { ...status, detail: "D" }, error: "E" }).activity).toEqual({ description: "E" });
    expect(rows({ status: { ...status, detail: "D" }, error: "" }).activity).toEqual({ description: "" });
    expect(rows({ status, error: null }).consent).toBe(state === "consent_needed");
  });

  it("the Pro row says blocked, else the channel's detail, else the standing line", () => {
    const status = { supported: true, enabled: false };
    const says = (bridge: { proResolutionStatus?: string; keychainDetail?: string | null } | null) => rows({ status, bridge }).bridge?.description;
    expect(says(null)).toBe("B");
    expect(says({ proResolutionStatus: "ok", keychainDetail: null })).toBe("B");
    expect(says({ proResolutionStatus: "off", keychainDetail: "K" })).toBe("K");
    expect(says({ proResolutionStatus: "ok", keychainDetail: "" })).toBe("");
    expect(says({ proResolutionStatus: "blocked_no_keychain", keychainDetail: "K" })).toBe("X");
  });
});

describe("useStoredPrefs", () => {
  const defaults = { output: "text", stamps: true };

  it("reads what an earlier release stored, then follows saves", () => {
    localStorage.setItem("k", '{"output":"audio","stamps":false,"gone":1}');
    const store = createStoredPrefs({ key: "k", defaults });
    const { result } = renderHook(() => useStoredPrefs(store));
    expect(result.current).toEqual({ output: "audio", stamps: false });
    act(() => store.save({ output: "video", stamps: true }));
    expect(result.current).toEqual({ output: "video", stamps: true });
  });
});
