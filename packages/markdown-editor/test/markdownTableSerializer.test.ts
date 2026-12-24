import { type Node as ProseMirrorNode, Schema } from "prosemirror-model";
import { describe, expect, it } from "vitest";
import { markdownTableNodeSpecs } from "../src/documents/markdown/tables/markdownTableSchema.js";
import { serializeGfmTable } from "../src/documents/markdown/tables/markdownTableSerializer.js";

const schema = new Schema({
  nodes: {
    doc: { content: "block+" },
    paragraph: { group: "block", content: "inline*" },
    text: { group: "inline" },
    ...markdownTableNodeSpecs,
  },
  marks: { code: {} },
});

function oneCellTable(children: ProseMirrorNode[]): ProseMirrorNode {
  const cell = schema.node("table_cell", null, children);
  return schema.node("table", null, [schema.node("table_row", null, [cell])]);
}

describe("serializeGfmTable text escaping", () => {
  it("escapes Markdown syntax in plain cell text so it is not read back as markup", () => {
    const out = serializeGfmTable(oneCellTable([schema.text("[x](https://evil.example) *y*")]));
    expect(out).toContain("\\[x\\](https://evil.example) \\*y\\*");
    expect(out).not.toContain("| [x]");
  });

  it("keeps code span text literal, without backslashes", () => {
    const code = schema.marks.code!.create();
    const out = serializeGfmTable(oneCellTable([schema.text("a*b", [code])]));
    expect(out).toContain("`a*b`");
    expect(out).not.toContain("\\*");
  });
});
