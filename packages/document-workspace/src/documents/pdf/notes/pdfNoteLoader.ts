// Reads the saved notes of an open pdf.js document into the pure shapes that pdfNoteList.ts
// lists. Read-only: it calls getAnnotations() and getTextContent() and never edits the document.
// Notes still being drawn in this session live in pdf.js's annotation storage and appear here
// after the next save, because getAnnotations() reports what is in the file.

import type { PDFDocumentProxy } from "pdfjs-dist";
import {
  collectPdfNotes,
  type PdfNoteAnnotation,
  type PdfNoteEntry,
  type PdfNotePageInput,
  type PdfNoteTextItem,
} from "./pdfNoteList.js";

/** Per-page cap on annotations read from an untrusted file. */
const MAX_ANNOTATIONS_PER_PAGE = 2000;
/** Per-page cap on text runs read for excerpts. */
const MAX_TEXT_ITEMS_PER_PAGE = 20000;
const TEXT_EXCERPT_SUBTYPES: ReadonlySet<string> = new Set(["Highlight", "Underline", "StrikeOut"]);

export interface PdfNoteListing {
  entries: PdfNoteEntry[];
  truncated: boolean;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function numberList(value: unknown): number[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is number => typeof item === "number");
}

function parseAnnotations(raw: unknown): PdfNoteAnnotation[] {
  if (!Array.isArray(raw)) return [];
  const out: PdfNoteAnnotation[] = [];
  for (const item of raw.slice(0, MAX_ANNOTATIONS_PER_PAGE)) {
    if (!isRecord(item)) continue;
    const contents = item.contentsObj;
    out.push({
      subtype: typeof item.subtype === "string" ? item.subtype : null,
      rect: numberList(item.rect),
      quadPoints: numberList(item.quadPoints),
      contentsObj:
        isRecord(contents) && typeof contents.str === "string" ? { str: contents.str } : null,
    });
  }
  return out;
}

function parseTextItems(raw: unknown): PdfNoteTextItem[] {
  if (!Array.isArray(raw)) return [];
  const out: PdfNoteTextItem[] = [];
  for (const item of raw.slice(0, MAX_TEXT_ITEMS_PER_PAGE)) {
    // Marked-content entries carry no `str`; only text runs are kept.
    if (!isRecord(item) || typeof item.str !== "string") continue;
    out.push({
      str: item.str,
      transform: numberList(item.transform),
      width: typeof item.width === "number" ? item.width : 0,
      height: typeof item.height === "number" ? item.height : 0,
    });
  }
  return out;
}

/**
 * Lists every saved note in the document. `isCurrent` is checked before each page so a closed or
 * replaced document stops the walk; a stopped walk returns null instead of a partial list.
 */
export async function loadPdfNotes(
  pdf: PDFDocumentProxy,
  isCurrent: () => boolean,
): Promise<PdfNoteListing | null> {
  const inputs: PdfNotePageInput[] = [];
  for (let pageNumber = 1; pageNumber <= pdf.numPages; pageNumber += 1) {
    if (!isCurrent()) return null;
    const page = await pdf.getPage(pageNumber);
    try {
      const annotations = parseAnnotations(await page.getAnnotations({ intent: "display" }));
      if (annotations.length === 0) continue;
      const needsText = annotations.some(
        (annotation) => annotation.subtype !== null && TEXT_EXCERPT_SUBTYPES.has(annotation.subtype),
      );
      const textItems = needsText
        ? parseTextItems((await page.getTextContent()).items)
        : [];
      inputs.push({ page: pageNumber, annotations, textItems });
    } finally {
      page.cleanup();
    }
  }
  if (!isCurrent()) return null;
  return collectPdfNotes(inputs);
}
