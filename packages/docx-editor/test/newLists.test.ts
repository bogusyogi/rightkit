import { createEmptyDoc } from "@eigenpal/docx-editor-core/prosemirror";
import JSZip from "jszip";
import { EditorState } from "prosemirror-state";
import { EditorView } from "prosemirror-view";
import { describe, expect, it } from "vitest";
import { createBlankDocxBuffer } from "../src/documents/docx/blankDocx";
import {
  defineNewLists,
  toggleList,
  type NewLists,
} from "../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/newLists";

const open = () =>
  new EditorView(document.createElement("div"), { state: EditorState.create({ doc: createEmptyDoc() }) });
const numPr = (view: EditorView) => view.state.doc.firstChild?.attrs.numPr;

async function withListParagraph(numId: number): Promise<ArrayBuffer> {
  const zip = await JSZip.loadAsync(createBlankDocxBuffer());
  const xml = await zip.file("word/document.xml")!.async("text");
  const paragraph = `<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="${numId}"/></w:numPr></w:pPr></w:p>`;
  zip.file("word/document.xml", xml.replace("<w:body>", `<w:body>${paragraph}`));
  return zip.generateAsync({ type: "arraybuffer" });
}

describe("lists started from the toolbar", () => {
  it("get a number above every list in the file, and leave it on the second toggle", () => {
    const view = open();
    const lists: NewLists = new Map();
    toggleList(view, false, [1, 7], lists);
    expect(numPr(view)).toEqual({ numId: 8, ilvl: 0 });
    expect([...lists]).toEqual([[8, false]]);
    toggleList(view, false, [1, 7], lists);
    expect(numPr(view)).toBeNull();
    view.destroy();
  });

  it("are defined in the saved file", async () => {
    const saved = await defineNewLists(await withListParagraph(3), new Map([[3, false]]));
    const zip = await JSZip.loadAsync(saved);
    expect(await zip.file("word/numbering.xml")!.async("text")).toContain('<w:num w:numId="3">');
    expect(await zip.file("[Content_Types].xml")!.async("text")).toContain("/word/numbering.xml");
    expect(await zip.file("word/_rels/document.xml.rels")!.async("text")).toContain('Target="numbering.xml"');
  });

  it("leave the file untouched when there is nothing to define", async () => {
    const buffer = await withListParagraph(3);
    expect(await defineNewLists(buffer, new Map())).toBe(buffer);
    expect(await defineNewLists(buffer, new Map([[9, true]]))).toBe(buffer);
  });
});
