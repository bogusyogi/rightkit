import { describe, expect, it } from "vitest";
import { BOOT_SHOW_FALLBACK_MS, LAST_INK_KEY, bootScript } from "../src/settings/bootScript";

function run(stored: string | null, internals: unknown, timers: [() => void, number][] = []) {
  const set: [string, string][] = [];
  const document = { documentElement: { style: { setProperty: (n: string, v: string) => set.push([n, v]) } } };
  const localStorage = { getItem: (key: string) => (key === LAST_INK_KEY ? stored : null) };
  new Function("document", "localStorage", "window", "setTimeout", bootScript({ backgroundVar: "--boot-bg" }))(
    document,
    localStorage,
    { __TAURI_INTERNALS__: internals },
    (callback: () => void, ms: number) => timers.push([callback, ms]),
  );
  return set;
}

describe("boot script", () => {
  // The window must not appear before the app has sized it (`useReadyShow`'s `beforeShow`).
  it("paints the stored ink at once and shows the main window only after the fallback wait", () => {
    const calls: unknown[] = [];
    const invoke = (command: string, args: unknown) => {
      calls.push([command, args]);
      return Promise.resolve();
    };
    const timers: [() => void, number][] = [];
    expect(run("#101010", { invoke }, timers)).toEqual([["--boot-bg", "#101010"]]);
    expect(calls).toEqual([]);
    expect(timers.map(([, ms]) => ms)).toEqual([BOOT_SHOW_FALLBACK_MS]);
    timers[0]?.[0]();
    expect(calls).toEqual([["plugin:window|show", { label: "main" }]]);
  });

  it("does nothing without a stored ink or a native bridge", () => {
    expect(run(null, undefined)).toEqual([]);
  });
});
