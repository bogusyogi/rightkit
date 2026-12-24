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
  marks: {},
});

function oneCellTable(children: ProseMirrorNode[]): ProseMirrorNode {
  const cell = schema.node("table_cell", null, children);
  return schema.node("table", null, [schema.node("table_row", null, [cell])]);
}

describe("serializeGfmTable plain cell text", () => {
  // Added backslashes would end up inside an autolinked URL and its link text.
  it("writes plain text as typed, apart from pipes", () => {
    const text = "http://auth_service:8080/x a|b";
    const out = serializeGfmTable(oneCellTable([schema.text(text)]));
    expect(out).toContain("http://auth_service:8080/x a\\|b");
  });
});
