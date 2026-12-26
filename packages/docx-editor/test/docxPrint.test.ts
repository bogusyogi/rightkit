import { renderPages } from "@eigenpal/docx-editor-core/layout-painter";
import { describe, expect, it } from "vitest";
import { docxPrintMarkup } from "../src/documents/docx/docxPrint.js";

describe("docx print of a long document", () => {
  it("holds every page, also those the editor has not painted", () => {
    const block = { kind: "paragraph", id: 1, runs: [{ kind: "text", text: "words" }] };
    const line = { fromRun: 0, fromChar: 0, toRun: 0, toChar: 5, width: 40, ascent: 10, descent: 3, lineHeight: 16 };
    const measure = { kind: "paragraph", lines: [line], totalHeight: 16 };
    const pages = Array.from({ length: 12 }, (_, index) => ({
      number: index + 1,
      size: { w: 816, h: 1056 },
      margins: { top: 96, right: 96, bottom: 96, left: 96 },
      fragments: [{ kind: "paragraph", blockId: 1, x: 96, y: 96, width: 624, height: 16, fromLine: 0, toLine: 1 }],
    }));
    const container = document.createElement("div");
    document.body.appendChild(container);
    // The observer of test/setup.ts never fires: only the pages the engine paints at once have text.
    const options = { blockLookup: new Map([["1", { block, measure }]]) };
    renderPages(pages as never, container, options as never);
    expect(container.textContent?.match(/words/g)?.length ?? 0).toBeLessThan(12);

    expect(docxPrintMarkup(container).match(/words/g)).toHaveLength(12);
    container.remove();
  });
});
