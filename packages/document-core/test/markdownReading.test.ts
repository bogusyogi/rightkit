// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
  MARKDOWN_READING_DEFAULTS,
  applyMarkdownReadingVars,
  clampReadingValue,
  effectiveMarkdownReading,
  markdownReadingVars,
  normalizeMarkdownReading,
} from "../src/settings/markdownReading";

describe("markdown reading settings", () => {
  it("follows the global typography when nothing is stored", () => {
    expect(normalizeMarkdownReading({})).toEqual(MARKDOWN_READING_DEFAULTS);
    expect(Object.values(markdownReadingVars(MARKDOWN_READING_DEFAULTS))).toEqual([
      null,
      null,
      null,
    ]);
  });

  it("clamps out-of-range and rejects non-numbers", () => {
    const limits = { min: 480, max: 1400 };
    expect(clampReadingValue(100, limits)).toBe(480);
    expect(clampReadingValue(5000, limits)).toBe(1400);
    expect(clampReadingValue("720", limits)).toBe(720);
    expect(clampReadingValue("wide", limits)).toBeNull();
    expect(clampReadingValue(Number.NaN, limits)).toBeNull();
    expect(clampReadingValue(true, limits)).toBeNull();
    expect(clampReadingValue(null, limits)).toBeNull();
  });

  it("rounds size to whole pixels and spacing to hundredths", () => {
    const out = normalizeMarkdownReading({
      markdownReadingWidthPx: 900,
      markdownFontSizePx: 17.6,
      markdownLineHeight: 1.8333,
    });
    expect(out).toEqual({
      markdownReadingWidthPx: 900,
      markdownFontSizePx: 18,
      markdownLineHeight: 1.83,
    });
  });

  it("maps values to CSS variables", () => {
    expect(
      markdownReadingVars({
        markdownReadingWidthPx: 820,
        markdownFontSizePx: 18,
        markdownLineHeight: 1.9,
      }),
    ).toEqual({ "--md-measure": "820px", "--md-size": "18px", "--md-leading": "1.9" });
  });

  it("sets and removes the variables on a root", () => {
    const root = document.createElement("div");
    applyMarkdownReadingVars(
      { markdownReadingWidthPx: 820, markdownFontSizePx: 18, markdownLineHeight: 1.9 },
      root,
    );
    expect(root.style.getPropertyValue("--md-size")).toBe("18px");
    applyMarkdownReadingVars(MARKDOWN_READING_DEFAULTS, root);
    expect(root.style.getPropertyValue("--md-size")).toBe("");
    expect(root.style.getPropertyValue("--md-measure")).toBe("");
  });
});

describe("effective markdown reading", () => {
  const global = { readingWidthMode: "column", readingWidthPx: 700, fontSizePx: 16, lineHeight: 1.6 };

  it("follows the global values while unset, and full width outside column mode", () => {
    expect(effectiveMarkdownReading({ ...MARKDOWN_READING_DEFAULTS, ...global })).toEqual({
      markdownReadingWidthPx: 700,
      markdownFontSizePx: 16,
      markdownLineHeight: 1.6,
    });
    const full = { ...MARKDOWN_READING_DEFAULTS, ...global, readingWidthMode: "full" };
    expect(effectiveMarkdownReading(full).markdownReadingWidthPx).toBeNull();
  });

  it("keeps each override", () => {
    const set = { markdownReadingWidthPx: 900, markdownFontSizePx: 20, markdownLineHeight: 1.8 };
    expect(effectiveMarkdownReading({ ...global, ...set })).toEqual(set);
  });
});
