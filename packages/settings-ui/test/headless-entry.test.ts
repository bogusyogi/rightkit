// The /headless entry is the search hooks for hosts that own their markup: it exports the hooks and the no-DOM scopes, and no
// styled component.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const root = process.cwd();

describe("@rightkit/settings-ui/headless exports", () => {
  it("the headless entry exports the hooks and the no-DOM scopes, and no styled component", async () => {
    const mod = await import("../src/headless.js");
    for (const name of ["useSettingsRow", "useSettingsItem", "useSettingsHit", "useSettingsGroup", "useSettingsSection", "useSettingsSearchField", "useSettingsSearchStatus", "useSettingsSearch", "SettingsSearchProvider", "SettingsGroupScope", "SettingsSectionScope", "useSearchKeys", "highlightText", "parseSearchTerms", "defaultAnnouncement"]) {
      expect(mod).toHaveProperty(name);
    }
    for (const styled of ["SettingsSearchSection", "SettingsResultsAnnouncer", "SettingsItem", "SettingsGroup", "SettingRow", "HighlightedText", "SettingsPanel"]) {
      expect(mod).not.toHaveProperty(styled);
    }
  });
});

describe("package.json headless export", () => {
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as { exports: Record<string, { types: string; import: string }> };
  it("exposes ./headless with types and the built file", () => {
    expect(pkg.exports["./headless"]).toEqual({ types: "./dist/headless.d.ts", import: "./dist/headless.js" });
  });
});
