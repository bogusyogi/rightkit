import { describe, expect, it } from "vitest";
import { findLiteralMatches } from "../src/index.js";

const slice = (text: string, query: string, options?: Parameters<typeof findLiteralMatches>[2]) =>
  findLiteralMatches(text, query, options).map((m) => text.slice(m.start, m.end));

// Escapes below name the special characters: U+0130 capital dotted I, U+00DF sharp s, U+FB01 fi ligature,
// U+03C2 final sigma, U+00A0 no-break space.
describe("findLiteralMatches offsets", () => {
  it("keeps offsets in the original text after a length-changing case fold", () => {
    // U+0130 folds to a shorter or longer unit; the match after it must still land on "b".
    const text = "a\u0130b";
    expect(findLiteralMatches(text, "b")).toEqual([{ start: 2, end: 3 }]);
    expect(findLiteralMatches("\u0130\u0130 one \u0130 One", "one")).toEqual([
      { start: 3, end: 6 },
      { start: 9, end: 12 },
    ]);
  });

  it("reads whole-word neighbours from the original text after such a character", () => {
    const text = "\u0130\u0130\u0130 cat catalog";
    expect(slice(text, "cat", { wholeWord: true })).toEqual(["cat"]);
    expect(findLiteralMatches(text, "cat", { wholeWord: true })).toEqual([{ start: 4, end: 7 }]);
  });

  it("matches a dotted capital I as one character", () => {
    expect(findLiteralMatches("\u0130", "\u0130")).toEqual([{ start: 0, end: 1 }]);
    // A plain `i` finds it too, as in other apps.
    expect(findLiteralMatches("\u0130", "i")).toEqual([{ start: 0, end: 1 }]);
  });

  it("folds Greek capital sigma and final sigma together", () => {
    expect(slice("\u039f\u0394\u039f\u03a3 x", "\u03bf\u03b4\u03bf\u03c2")).toEqual(["\u039f\u0394\u039f\u03a3"]);
    expect(slice("\u03bf\u03b4\u03bf\u03c2", "\u039f\u0394\u039f\u03a3")).toEqual(["\u03bf\u03b4\u03bf\u03c2"]);
  });

  it("honours match-case without folding", () => {
    expect(slice("One one", "one", { matchCase: true })).toEqual(["one"]);
    expect(slice("One one", "one")).toEqual(["One", "one"]);
  });

  it("handles characters outside the BMP when checking word boundaries", () => {
    const text = "\u{1d400}cat cat";
    expect(findLiteralMatches(text, "cat", { wholeWord: true })).toEqual([{ start: 6, end: 9 }]);
  });
});

describe("findLiteralMatches whitespace", () => {
  it("finds a one-space phrase in text with a longer run, and covers the whole run", () => {
    const text = "red  \t\n  apple";
    expect(findLiteralMatches(text, "red apple")).toEqual([{ start: 0, end: text.length }]);
  });

  it("collapses whitespace in the query and ignores its ends", () => {
    expect(slice("a b c", "  a \t b ")).toEqual(["a b"]);
    expect(findLiteralMatches("a b", "   ")).toEqual([]);
    expect(findLiteralMatches("a b", "")).toEqual([]);
  });

  it("treats a no-break space as whitespace", () => {
    expect(slice("one\u00a0two", "one two")).toEqual(["one\u00a0two"]);
  });

  it("stops a match before the next word", () => {
    expect(findLiteralMatches("one  two", "one")).toEqual([{ start: 0, end: 3 }]);
  });
});

describe("findLiteralMatches optional hyphen joining", () => {
  it("is off by default", () => {
    expect(findLiteralMatches("inter- national", "international")).toEqual([]);
  });

  it("joins an end-of-line hyphen between letters when asked", () => {
    const text = "the inter- national law";
    expect(slice(text, "international", { joinHyphenated: true })).toEqual(["inter- national"]);
    expect(findLiteralMatches(text, "international", { joinHyphenated: true })).toEqual([
      { start: 4, end: 19 },
    ]);
  });

  it("keeps a hyphen that is not followed by whitespace and a letter", () => {
    expect(findLiteralMatches("well-known", "wellknown", { joinHyphenated: true })).toEqual([]);
    expect(findLiteralMatches("end - 5", "end5", { joinHyphenated: true })).toEqual([]);
  });
});

describe("findLiteralMatches special folds", () => {
  it("matches sharp s only against sharp s: lower case has no full case fold to SS", () => {
    expect(findLiteralMatches("Stra\u00dfe", "stra\u00dfe")).toEqual([{ start: 0, end: 6 }]);
    expect(findLiteralMatches("STRASSE", "stra\u00dfe")).toEqual([]);
    expect(findLiteralMatches("Stra\u00dfe x", "x")).toEqual([{ start: 7, end: 8 }]);
  });

  it("keeps offsets exact after a ligature, which lower-cases to itself", () => {
    expect(findLiteralMatches("\ufb01x", "x")).toEqual([{ start: 1, end: 2 }]);
    expect(findLiteralMatches("\ufb01 \ufb01x", "\ufb01x")).toEqual([{ start: 2, end: 4 }]);
    expect(findLiteralMatches("\ufb01 fi", "fi")).toEqual([{ start: 2, end: 4 }]);
  });

  it("collapses whitespace runs around a sharp s or dotted I match", () => {
    expect(slice("Stra\u00dfe  \u0130st", "stra\u00dfe \u0130st")).toEqual(["Stra\u00dfe  \u0130st"]);
    expect(slice("\u0130  \u00df  x", "\u0130 \u00df")).toEqual(["\u0130  \u00df"]);
  });
});
