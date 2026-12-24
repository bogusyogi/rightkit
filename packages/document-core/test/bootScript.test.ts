import { describe, expect, it } from "vitest";
import { LAST_INK_KEY, bootScript } from "../src/settings/bootScript";

function run(stored: string | null, internals: unknown) {
  const set: [string, string][] = [];
  const document = { documentElement: { style: { setProperty: (n: string, v: string) => set.push([n, v]) } } };
  const localStorage = { getItem: (key: string) => (key === LAST_INK_KEY ? stored : null) };
  new Function("document", "localStorage", "window", "requestAnimationFrame", bootScript({ backgroundVar: "--boot-bg" }))(
    document,
    localStorage,
    { __TAURI_INTERNALS__: internals },
    (frame: () => void) => frame(),
  );
  return set;
}

describe("boot script", () => {
  it("paints the stored ink and shows the main window", () => {
    const calls: unknown[] = [];
    const invoke = (command: string, args: unknown) => {
      calls.push([command, args]);
      return Promise.resolve();
    };
    expect(run("#101010", { invoke })).toEqual([["--boot-bg", "#101010"]]);
    expect(calls).toEqual([["plugin:window|show", { label: "main" }]]);
  });

  it("does nothing without a stored ink or a native bridge", () => {
    expect(run(null, undefined)).toEqual([]);
  });
});
