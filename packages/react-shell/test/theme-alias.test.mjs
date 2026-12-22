import { test } from "node:test";
import assert from "node:assert/strict";
import { createThemeAliases } from "../dist/theme-alias.js";

test("app theme names map to shell choices and back", () => {
  const aliases = createThemeAliases({ light: "paper", dark: "coal", system: "auto" });
  assert.equal(aliases.toShell("paper"), "light");
  assert.equal(aliases.toShell("auto"), "system");
  assert.equal(aliases.toShell("coal"), "dark");
  assert.equal(aliases.toShell(undefined), "dark");
  assert.equal(aliases.fromShell("system"), "auto");
  assert.equal(aliases.fromShell("dark"), "coal");
  assert.equal(aliases.resolve("light", true), "light");
  assert.equal(aliases.resolve("system", true), "dark");
  assert.equal(aliases.resolve("auto", false), "light");
});
