import { describe, expect, it } from "vitest";
import { findLiteralMatches, isValidSearchRegex } from "../src/documents/searchUtils";

describe("regex find helpers", () => {
  it("matches a valid pattern and ignores case by default", () => {
    const m = findLiteralMatches("Color colour COLOR", "colou?r", { regex: true });
    expect(m.map((x) => x.start)).toEqual([0, 6, 13]);
  });

  it("honours matchCase", () => {
    const m = findLiteralMatches("Color colour COLOR", "colou?r", { regex: true, matchCase: true });
    expect(m).toHaveLength(1);
  });

  it("honours whole word", () => {
    const m = findLiteralMatches("cat concat cat", "cat", { regex: true, wholeWord: true });
    expect(m).toHaveLength(2);
  });

  it("returns no matches, without throwing, for an invalid pattern", () => {
    expect(isValidSearchRegex("(cat")).toBe(false);
    expect(findLiteralMatches("cat", "(cat", { regex: true })).toEqual([]);
  });

  it("skips zero-length matches", () => {
    expect(findLiteralMatches("abc", "x*", { regex: true })).toEqual([]);
  });

  it("treats the query literally when regex is off", () => {
    expect(findLiteralMatches("a.c abc", "a.c")).toHaveLength(1);
  });
});
