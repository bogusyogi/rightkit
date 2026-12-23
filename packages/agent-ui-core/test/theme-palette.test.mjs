import { test, after } from "node:test";
import assert from "node:assert/strict";

const values = new Map([["cr.palette.v1", "not-a-palette"]]);
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
};
const { PALETTES, useThemeStore } = await import("@rightkit/agent-ui-core/state/themeStore");
after(() => {
  delete globalThis.localStorage;
});

test("an unknown stored palette falls back to the default one", () => {
  assert.equal(useThemeStore.getState().palette, PALETTES[0].id);
});

test("the chosen palette is stored", () => {
  const sibling = PALETTES[1].id;
  useThemeStore.getState().setPalette(sibling);
  assert.equal(values.get("cr.palette.v1"), sibling);
  useThemeStore.getState().setPalette(PALETTES[0].id);
  assert.equal(values.get("cr.palette.v1"), PALETTES[0].id);
});
