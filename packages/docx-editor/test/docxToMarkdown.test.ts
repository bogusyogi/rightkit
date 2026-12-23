import type { Document } from "@eigenpal/docx-editor-core";
import { describe, expect, it } from "vitest";
import { docxModelToMarkdown } from "../src/documents/docx/docxToMarkdown";

const run = (text: string, formatting?: Record<string, unknown>) => ({
  type: "run",
  formatting,
  content: [{ type: "text", text }],
});
const para = (content: unknown[], extra: Record<string, unknown> = {}) => ({ type: "paragraph", content, ...extra });

function model(content: unknown[]): Document {
  return { package: { document: { content } } } as unknown as Document;
}

describe("docxModelToMarkdown", () => {
  const sample = model([
    para([run("Title here")], { formatting: { styleId: "Heading1" } }),
    para([run("plain "), run("bold", { bold: true }), run(" and "), run("it", { italic: true })]),
    para([run("one")], { listRendering: { isBullet: true, level: 0 } }),
    para([run("two")], { listRendering: { isBullet: true, level: 0 } }),
    para([{ type: "hyperlink", href: "https://example.com", children: [run("site")] }]),
    {
      type: "table",
      rows: [
        { cells: [{ content: [para([run("A")])] }, { content: [para([run("B")])] }] },
        { cells: [{ content: [para([run("1")])] }, { content: [para([run("2")])] }] },
      ],
    },
  ]);

  it("converts heading, emphasis, list, link and table", () => {
    const md = docxModelToMarkdown(sample);
    expect(md).toContain("# Title here");
    expect(md).toContain("plain **bold** and *it*");
    expect(md).toContain("- one\n- two");
    expect(md).toContain("[site](https://example.com)");
    expect(md).toContain("| A | B |\n| --- | --- |\n| 1 | 2 |");
  });

  it("returns a single newline for an empty document", () => {
    expect(docxModelToMarkdown(model([]))).toBe("\n");
  });
});
