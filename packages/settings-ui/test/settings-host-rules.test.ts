import { expect, it } from "vitest";
import { providerShortName } from "../src/account-logins-logic.js";
import { numberBounds, offeredWhenPublished, onWindowsHost, subSettingsShown } from "../src/rows-logic.js";
import { shortcutsReset, windowManagementView } from "../src/window-shortcuts-logic.js";

it("offers an item that needs a setting only once it is published", () => {
  const items = [{ id: "a" }, { id: "b" }];
  expect(offeredWhenPublished(items, {}, { b: "key" })).toEqual([{ id: "a" }]);
  expect(offeredWhenPublished(items, { key: false }, { b: "key" })).toEqual(items);
});

it("shows sub-settings while the parent is on or a search runs", () => {
  expect(subSettingsShown(true, false)).toBe(true);
  expect(subSettingsShown(undefined, false)).toBe(false);
  expect(subSettingsShown(false, true)).toBe(true);
  expect(windowManagementView(false, true, true).shown).toBe(true);
});

it("takes Windows from the page or the host", () => {
  expect(onWindowsHost(true, undefined)).toBe(true);
  expect(onWindowsHost(false, "windows")).toBe(true);
  expect(onWindowsHost(false, "mac")).toBe(false);
});

it("bounds a number by its own limit, then the declared one", () => {
  expect(numberBounds({ min: 2 }, { min: 1, max: 9 })).toEqual({ min: 2, max: 9 });
  expect(numberBounds({ min: 0, max: 0 }, { min: 1, max: 9 })).toEqual({ min: 0, max: 0 });
  expect(numberBounds({}, undefined)).toEqual({ min: Number.MIN_SAFE_INTEGER, max: Number.MAX_SAFE_INTEGER });
});

it("resets shortcuts in the shape the host keeps", () => {
  expect(shortcutsReset(true)).toEqual([]);
  expect(shortcutsReset(false)).toEqual({});
});

it("names a provider by its first word", () => {
  expect(providerShortName("Claude Code")).toBe("Claude");
  expect(providerShortName("Codex")).toBe("Codex");
});
