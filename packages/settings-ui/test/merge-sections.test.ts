import { describe, expect, it } from "vitest";
import { mergeSections } from "../src/SettingsPanel.js";
import type { SettingsSection } from "../src/types.js";

const section = (id: string, label = id): SettingsSection => ({ id, label, render: () => null });

describe("mergeSections", () => {
  it("throws when the standard list repeats an id", () => {
    expect(() => mergeSections([section("updates"), section("updates", "Updates again")])).toThrow(/duplicate ids in standard sections/);
  });

  it("throws when a repeated standard id is also replaced by a custom section", () => {
    expect(() => mergeSections([section("about"), section("about")], [section("about", "App about")])).toThrow(/duplicate ids in standard sections/);
  });

  it("throws when the custom list repeats an id", () => {
    expect(() => mergeSections([section("about")], [section("setup"), section("setup", "Setup again")])).toThrow(/duplicate ids in custom sections/);
  });

  it("keeps the deliberate override: a custom section with a standard id replaces it in place of the standard one", () => {
    const merged = mergeSections([section("about", "Standard about"), section("license")], [section("about", "App about")]);
    expect(merged.map((s) => [s.id, s.label])).toEqual([
      ["license", "license"],
      ["about", "App about"],
    ]);
  });

  it("keeps hide: a hidden standard section is dropped and nothing else changes", () => {
    const merged = mergeSections([section("about"), section("updates")], [section("setup")], { hide: ["about"] });
    expect(merged.map((s) => s.id)).toEqual(["updates", "setup"]);
  });
});
