import { describe, expect, it, vi } from "vitest";

vi.mock("pdfjs-dist", () => ({ getDocument: vi.fn() }));

import { pageItemsToParagraphs } from "../src/documents/pdf/pdfToMarkdown";

const item = (str: string, y: number, extra: Record<string, unknown> = {}) => ({
  str,
  height: 10,
  transform: [1, 0, 0, 1, 0, y],
  ...extra,
});

describe("pageItemsToParagraphs", () => {
  it("joins lines on the same paragraph and splits on a large vertical gap", () => {
    const paras = pageItemsToParagraphs([
      item("Hello", 700),
      item("world", 688),
      item("Second paragraph", 640),
    ]);
    expect(paras).toEqual(["Hello world", "Second paragraph"]);
  });

  it("keeps items on one baseline in a single line", () => {
    expect(pageItemsToParagraphs([item("a ", 700), item("b", 700)])).toEqual(["a b"]);
  });

  it("returns nothing for empty input", () => {
    expect(pageItemsToParagraphs([])).toEqual([]);
  });
});
