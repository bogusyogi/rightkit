import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { assertDocxWithinBudget, DocxBudgetError } from "../src/documents/docx/docxBudget.js";
import { assertDocxSafeToExpand } from "../src/documents/docx/docxInflation.js";

async function zipped(): Promise<Uint8Array> {
  const zip = new JSZip();
  zip.file("word/document.xml", "a".repeat(100_000));
  return zip.generateAsync({ type: "uint8array", compression: "DEFLATE" });
}

const buffer = (bytes: Uint8Array) => bytes.slice().buffer as ArrayBuffer;
const signature = (view: DataView, value: number) => {
  for (let at = view.byteLength - 4; at >= 0; at -= 1) if (view.getUint32(at, true) === value) return at;
  throw new Error("signature not found");
};

describe("docx budget against what JSZip really reads", () => {
  it("accepts an honest document", async () => {
    await expect(assertDocxSafeToExpand(buffer(await zipped()))).resolves.toBeUndefined();
  });

  it("accepts a document with an empty part, which JSZip keeps in another form", async () => {
    const zip = new JSZip();
    zip.file("word/document.xml", "a");
    zip.file("word/empty.xml", "");
    const bytes = await zip.generateAsync({ type: "uint8array", compression: "DEFLATE" });
    await expect(assertDocxSafeToExpand(buffer(bytes))).resolves.toBeUndefined();
  });

  it("refuses bytes before the archive, which JSZip would skip over", async () => {
    const bytes = await zipped();
    const shifted = new Uint8Array(bytes.length + 1);
    shifted.set(bytes, 1);
    expect(() => assertDocxWithinBudget(buffer(shifted))).toThrow(DocxBudgetError);
  });

  it("refuses an end record that counts fewer parts than the index holds", async () => {
    const data = buffer(await zipped());
    const view = new DataView(data);
    view.setUint16(signature(view, 0x06054b50) + 10, 0, true);
    expect(() => assertDocxWithinBudget(data)).toThrow(DocxBudgetError);
  });

  // JSZip's own read of such a part never settles: it throws past the promise.
  it.each([
    ["more", 10],
    ["less", 200_000],
  ])("refuses a part that holds %s than it declares", async (_, declared) => {
    const data = buffer(await zipped());
    const view = new DataView(data);
    // The declared uncompressed size in the central header of word/document.xml.
    view.setUint32(signature(view, 0x02014b50) + 24, declared, true);
    expect(() => assertDocxWithinBudget(data)).not.toThrow();
    await expect(assertDocxSafeToExpand(data)).rejects.toThrow(DocxBudgetError);
  });
});
