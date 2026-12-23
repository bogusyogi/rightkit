import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { fitToViewport, floatingPanelStyle } from "./geometry.js";
import { matchScore, rankCommands, rankItems } from "./rank.js";

describe("fitToViewport", () => {
  const viewport = { width: 1000, height: 768 };

  it("matches floatingPanelStyle for the same width and height", () => {
    for (const [x, y] of [[0, 0], [990, 700], [500, 400], [-20, 2000], [999, 1]] as const) {
      const a = fitToViewport({ x, y, estimatedSize: { width: 200, height: 260 }, viewport });
      const b = floatingPanelStyle({ x, y, width: 200, estimatedHeight: 260, viewportWidth: 1000, viewportHeight: 768 });
      assert.deepEqual({ left: a.left, top: a.top, width: a.width, maxWidth: a.maxWidth, maxHeight: a.maxHeight }, b);
      assert.equal(a.height, Math.min(260, b.maxHeight));
    }
  });

  it("measured size wins over the estimate", () => {
    const r = fitToViewport({ x: 900, y: 700, size: { width: 100, height: 50 }, estimatedSize: { width: 300, height: 400 }, viewport });
    assert.deepEqual([r.left, r.top, r.width, r.height], [892, 700, 100, 50]);
  });

  it("keeps the margin, shrinks an oversize surface, and defaults the margin to 8", () => {
    const r = fitToViewport({ x: 0, y: 0, size: { width: 5000, height: 5000 }, viewport });
    assert.deepEqual([r.left, r.top, r.width, r.height, r.maxWidth, r.maxHeight], [8, 8, 984, 752, 984, 752]);
    const inset = fitToViewport({ x: 0, y: 0, size: { width: 10, height: 10 }, viewport, margin: 20 });
    assert.deepEqual([inset.left, inset.top], [20, 20]);
  });

  it("throws without any size", () => {
    assert.throws(() => fitToViewport({ x: 0, y: 0, viewport }), TypeError);
  });
});

describe("ranking", () => {
  const items = [
    { label: "Open file", keywords: ["load"] },
    { label: "Save", hint: "disk" },
    { label: "Save As…" },
    { label: "Print" },
  ];

  it("empty query keeps input order", () => {
    assert.deepEqual(rankCommands(items, "").map((i) => i.label), items.map((i) => i.label));
  });

  it("exact, prefix, keyword, hint and subsequence tiers", () => {
    assert.equal(matchScore("save", "Save"), 200);
    assert.equal(matchScore("sa", "Save As…"), 160 - 6);
    assert.equal(matchScore("load", "Open file", ["load"]), 70);
    assert.equal(matchScore("disk", "Save", [], "disk"), 60);
    assert.notEqual(matchScore("opf", "Open file"), null);
    assert.equal(matchScore("zzz", "Open file"), null);
  });

  it("sorts by score, ties by input order, and applies the limit", () => {
    assert.deepEqual(rankItems(items, "save").map((i) => i.label), ["Save", "Save As…"]);
    assert.equal(rankItems(items, "", 2).length, 2);
  });

  it("sub-label and alias tiers are opt-in", () => {
    const extended = [
      { label: "Zeta Save" },
      { label: "Alpha", sub: "save file", aliases: ["persist"] },
      { label: "Beta", aliases: ["save"] },
    ];
    const labels = (query: string, options?: { subLabel?: boolean; aliasTiers?: boolean }) => rankItems(extended, query, 50, options).map((i) => i.label);
    assert.deepEqual(labels("persist"), []);
    assert.deepEqual(labels("save"), ["Zeta Save"]);
    assert.deepEqual(labels("save", { subLabel: true, aliasTiers: true }), ["Beta", "Zeta Save", "Alpha"]);
    assert.deepEqual(labels("per", { aliasTiers: true }), ["Alpha"]);
  });

  it("label tie-break is opt-in; the default keeps input order", () => {
    const equal = [
      { label: "Zulu", keywords: ["go"] },
      { label: "Alpha", keywords: ["go"] },
    ];
    assert.deepEqual(rankItems(equal, "go").map((i) => i.label), ["Zulu", "Alpha"]);
    assert.deepEqual(rankItems(equal, "go", 50, { tieBreak: "label" }).map((i) => i.label), ["Alpha", "Zulu"]);
  });
});
