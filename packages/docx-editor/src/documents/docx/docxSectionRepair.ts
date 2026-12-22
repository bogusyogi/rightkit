// Pre-parse repair for degenerate DOCX section geometry. The EigenPal parser keeps any
// numeric `w:pgSz`/`w:pgMar` value, including 0 and margins that leave no content width, and the
// layout engine then paints no line boxes: the page frame appears and the text does not. This
// only rewrites section geometry that cannot hold text; well-formed documents are returned as-is.

const DEFAULT_PAGE_W = 12240;
const DEFAULT_PAGE_H = 15840;
const DEFAULT_MARGIN = 1440;
/** Narrowest content box (twips, half an inch) a section may keep before its margins are reset. */
const MIN_CONTENT = 720;

function numericAttr(tag: string, name: string): number | null {
  const match = new RegExp(String.raw`\sw:${name}="(-?\d+)"`).exec(tag);
  return match ? Number.parseInt(match[1], 10) : null;
}

function setAttr(tag: string, name: string, value: number): string {
  const pattern = new RegExp(String.raw`(\sw:${name}=")[^"]*(")`);
  return pattern.test(tag)
    ? tag.replace(pattern, `$1${value}$2`)
    : tag.replace(/\s*\/?>$/, (end) => ` w:${name}="${value}"${end.trim()}`);
}

function repairSection(section: string): string {
  const pgSz = /<w:pgSz\b[^>]*>/.exec(section)?.[0];
  if (!pgSz) return section;
  const rawW = numericAttr(pgSz, "w");
  const rawH = numericAttr(pgSz, "h");
  const width = rawW !== null && rawW > 0 ? rawW : DEFAULT_PAGE_W;
  const height = rawH !== null && rawH > 0 ? rawH : DEFAULT_PAGE_H;
  let next = section;
  if (width !== rawW || height !== rawH) {
    let fixed = pgSz;
    if (width !== rawW) fixed = setAttr(fixed, "w", width);
    if (height !== rawH) fixed = setAttr(fixed, "h", height);
    next = next.replace(pgSz, fixed);
  }
  const pgMar = /<w:pgMar\b[^>]*>/.exec(next)?.[0];
  if (!pgMar) return next;
  let fixedMar = pgMar;
  const left = numericAttr(pgMar, "left") ?? DEFAULT_MARGIN;
  const right = numericAttr(pgMar, "right") ?? DEFAULT_MARGIN;
  const top = numericAttr(pgMar, "top") ?? DEFAULT_MARGIN;
  const bottom = numericAttr(pgMar, "bottom") ?? DEFAULT_MARGIN;
  if (width - left - right < MIN_CONTENT) {
    const margin = Math.min(DEFAULT_MARGIN, Math.floor((width - MIN_CONTENT) / 2));
    fixedMar = setAttr(setAttr(fixedMar, "left", Math.max(0, margin)), "right", Math.max(0, margin));
  }
  if (height - top - bottom < MIN_CONTENT) {
    const margin = Math.min(DEFAULT_MARGIN, Math.floor((height - MIN_CONTENT) / 2));
    fixedMar = setAttr(setAttr(fixedMar, "top", Math.max(0, margin)), "bottom", Math.max(0, margin));
  }
  return fixedMar === pgMar ? next : next.replace(pgMar, fixedMar);
}

/** Repairs every `w:sectPr` in a document.xml string; `changed` is false when nothing was touched. */
export function repairSectionGeometryXml(xml: string): { xml: string; changed: boolean } {
  const repaired = xml.replace(/<w:sectPr\b[\s\S]*?<\/w:sectPr>/g, repairSection);
  return { xml: repaired, changed: repaired !== xml };
}

/**
 * Returns the package with repaired section geometry, or the same buffer when nothing needed
 * repair or the package cannot be read (the editor then reports its own error as before).
 */
export async function repairDocxSectionGeometry(buffer: ArrayBuffer): Promise<ArrayBuffer> {
  try {
    const { default: JSZip } = await import("jszip");
    const zip = await JSZip.loadAsync(buffer);
    const part = zip.file("word/document.xml");
    if (!part) return buffer;
    const { xml, changed } = repairSectionGeometryXml(await part.async("string"));
    if (!changed) return buffer;
    zip.file("word/document.xml", xml);
    return await zip.generateAsync({ type: "arraybuffer", compression: "DEFLATE" });
  } catch {
    return buffer;
  }
}
