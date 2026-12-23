import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { repairDocxSectionGeometry, repairSectionGeometryXml } from "../src/documents/docx/docxSectionRepair";

const body = (sect: string) => `<w:body><w:p><w:r><w:t>装箱单</w:t></w:r></w:p>${sect}</w:body>`;

describe("repairSectionGeometryXml", () => {
  it("leaves a well-formed section untouched", () => {
    const xml = body(
      '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800"/></w:sectPr>',
    );
    expect(repairSectionGeometryXml(xml)).toEqual({ xml, changed: false });
  });

  it("replaces a zero or missing page size with the default", () => {
    const { xml, changed } = repairSectionGeometryXml(
      body('<w:sectPr><w:pgSz w:w="0" w:h="0"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>'),
    );
    expect(changed).toBe(true);
    expect(xml).toContain('<w:pgSz w:w="12240" w:h="15840"/>');
  });

  it("adds a missing dimension attribute", () => {
    const { xml } = repairSectionGeometryXml(body('<w:sectPr><w:pgSz w:h="16838"/></w:sectPr>'));
    expect(xml).toContain('w:w="12240"');
    expect(xml).toContain('w:h="16838"');
  });

  it("resets margins that leave no content width or height", () => {
    const { xml, changed } = repairSectionGeometryXml(
      body('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="9000" w:right="6000" w:bottom="9000" w:left="6000"/></w:sectPr>'),
    );
    expect(changed).toBe(true);
    expect(xml).toMatch(/w:left="1440"/);
    expect(xml).toMatch(/w:right="1440"/);
    expect(xml).toMatch(/w:top="1440"/);
    expect(xml).toMatch(/w:bottom="1440"/);
  });

  it("repairs every section in the document", () => {
    const sect = '<w:sectPr><w:pgSz w:w="0" w:h="0"/></w:sectPr>';
    const { xml } = repairSectionGeometryXml(body(sect + sect));
    expect(xml.match(/w:w="12240"/g)).toHaveLength(2);
  });
});

describe("repairDocxSectionGeometry", () => {
  async function pack(documentXml: string): Promise<ArrayBuffer> {
    const zip = new JSZip();
    zip.file("word/document.xml", documentXml);
    return zip.generateAsync({ type: "arraybuffer" });
  }

  it("rewrites word/document.xml only when the geometry is degenerate", async () => {
    const broken = await pack(body('<w:sectPr><w:pgSz w:w="0" w:h="0"/></w:sectPr>'));
    const fixed = await repairDocxSectionGeometry(broken);
    expect(fixed).not.toBe(broken);
    const xml = await (await JSZip.loadAsync(fixed)).file("word/document.xml")!.async("string");
    expect(xml).toContain('w:w="12240"');

    const healthy = await pack(body('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>'));
    expect(await repairDocxSectionGeometry(healthy)).toBe(healthy);
  });

  it("returns the input when it is not a readable package", async () => {
    const junk = new TextEncoder().encode("not a zip").buffer as ArrayBuffer;
    expect(await repairDocxSectionGeometry(junk)).toBe(junk);
  });
});
