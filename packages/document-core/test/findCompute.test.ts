import { describe, expect, it } from "vitest";
import {
  computeFindMatches,
  FIND_MAX_MATCHES,
  type FindComputeOptions,
} from "../src/documents/findCompute";

const spans = (text: string, q: string, o: FindComputeOptions = {}) =>
  computeFindMatches(text, q, o).matches.map((m) => text.slice(m.start, m.end));

describe("in-frame find engine", () => {
  it("keeps literal behaviour: case folding and whole word", () => {
    expect(spans("Cat cat concat", "cat")).toEqual(["Cat", "cat", "cat"]);
    expect(spans("Cat cat concat", "cat", { matchCase: true })).toEqual(["cat", "cat"]);
    expect(spans("Cat cat concat", "cat", { wholeWord: true })).toEqual(["Cat", "cat"]);
    expect(spans("a.c abc", "a.c")).toEqual(["a.c"]);
  });

  it("runs the query as a regular expression only when regex is set", () => {
    expect(spans("color colour", "colou?r", { regex: true })).toEqual(["color", "colour"]);
    expect(spans("color colour", "colou?r")).toEqual([]);
    expect(spans("Cat cat", "c.t", { regex: true })).toEqual(["Cat", "cat"]);
    expect(spans("Cat cat", "c.t", { regex: true, matchCase: true })).toEqual(["cat"]);
  });

  it("wraps whole-word regex with the word boundary and cannot be re-balanced by a stray paren", () => {
    expect(spans("cat concat cats", "cat|cats", { regex: true, wholeWord: true })).toEqual([
      "cat",
      "cats",
    ]);
    const bad = computeFindMatches("ab", "a)(b", { regex: true, wholeWord: true });
    expect(bad).toEqual({ matches: [], invalid: true });
  });

  it("flags an invalid pattern and returns no matches", () => {
    expect(computeFindMatches("x (cat", "(cat", { regex: true })).toEqual({
      matches: [],
      invalid: true,
    });
  });

  it("skips zero-length matches and still terminates", () => {
    expect(spans("aaa", "x*", { regex: true })).toEqual([]);
    expect(spans("abxab", "x*", { regex: true })).toEqual(["x"]);
  });

  it("caps the number of matches", () => {
    const text = "a".repeat(FIND_MAX_MATCHES + 50);
    expect(computeFindMatches(text, "a", { regex: true }).matches).toHaveLength(FIND_MAX_MATCHES);
    expect(computeFindMatches(text, "a", {}).matches).toHaveLength(FIND_MAX_MATCHES);
  });
});
