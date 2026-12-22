// Pure model for the document's notes side list: every saved highlight, underline, strikeout,
// ink mark, text note and stamp, with its page and the text it covers. No pdf.js import here, so
// the shapes below are structural and the logic is testable with plain objects. pdfNoteLoader.ts
// reads the real pdf.js annotation and text objects into these shapes.

/** Hard caps for untrusted files: a hostile PDF cannot make the list grow without bound. */
export const MAX_NOTE_ENTRIES = 2000;
export const MAX_NOTE_EXCERPT_CHARS = 300;

export type PdfNoteKind = "highlight" | "underline" | "strikeOut" | "ink" | "text" | "stamp";

/** One annotation as pdf.js reports it from `page.getAnnotations()` (its `data` fields). */
export interface PdfNoteAnnotation {
  subtype: string | null;
  /** [x1, y1, x2, y2] in PDF user space. */
  rect: readonly number[];
  /** Flat list, eight numbers (four x/y corners) per quad, PDF user space. */
  quadPoints?: readonly number[];
  /** Note body typed by the author, when present. */
  contentsObj?: { str: string } | null;
}

/** One positioned text run from `page.getTextContent()`; `transform` is the PDF text matrix. */
export interface PdfNoteTextItem {
  str: string;
  transform: readonly number[];
  width: number;
  height: number;
}

export interface PdfNotePageInput {
  page: number;
  annotations: readonly PdfNoteAnnotation[];
  /** Only needed for markup annotations; may be empty for pages without them. */
  textItems: readonly PdfNoteTextItem[];
}

export interface PdfNoteEntry {
  /** Stable within one listing: page, then index on the page. */
  key: string;
  page: number;
  kind: PdfNoteKind;
  /** Covered text for markup, the note body for text notes, or empty when neither exists. */
  excerpt: string;
  /** Top of the mark in PDF user space; used to order entries and to place the jump. */
  top: number;
}

const KIND_BY_SUBTYPE: Readonly<Record<string, PdfNoteKind>> = {
  Highlight: "highlight",
  Underline: "underline",
  StrikeOut: "strikeOut",
  Ink: "ink",
  FreeText: "text",
  Text: "text",
  Stamp: "stamp",
};

/** Plain-English name for each kind, used as the list row label. Sentence case. */
export const PDF_NOTE_KIND_LABEL: Readonly<Record<PdfNoteKind, string>> = {
  highlight: "Highlight",
  underline: "Underline",
  strikeOut: "Strikeout",
  ink: "Drawing",
  text: "Text note",
  stamp: "Image or signature",
};

export function noteKindForSubtype(subtype: string | null): PdfNoteKind | null {
  if (subtype === null) return null;
  return Object.prototype.hasOwnProperty.call(KIND_BY_SUBTYPE, subtype)
    ? KIND_BY_SUBTYPE[subtype] ?? null
    : null;
}

interface Box {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

/** Reads a number at `index`; a missing or non-numeric entry becomes NaN so callers can reject it. */
function numberAt(values: readonly number[], index: number): number {
  const value = values[index];
  return typeof value === "number" ? value : Number.NaN;
}

/** Bounding box of the quads, or of the rect when there are no quads; null when unusable. */
function boxOfAnnotation(annotation: PdfNoteAnnotation): Box | null {
  const quads = annotation.quadPoints ?? [];
  if (quads.length >= 8 && quads.length % 8 === 0) {
    let x0 = Infinity;
    let y0 = Infinity;
    let x1 = -Infinity;
    let y1 = -Infinity;
    for (let i = 0; i + 1 < quads.length; i += 2) {
      const x = numberAt(quads, i);
      const y = numberAt(quads, i + 1);
      if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
      x0 = Math.min(x0, x);
      x1 = Math.max(x1, x);
      y0 = Math.min(y0, y);
      y1 = Math.max(y1, y);
    }
    return { x0, y0, x1, y1 };
  }
  const rect = annotation.rect;
  if (rect.length !== 4) return null;
  const a = numberAt(rect, 0);
  const b = numberAt(rect, 1);
  const c = numberAt(rect, 2);
  const d = numberAt(rect, 3);
  if (![a, b, c, d].every((value) => Number.isFinite(value))) return null;
  return {
    x0: Math.min(a, c),
    y0: Math.min(b, d),
    x1: Math.max(a, c),
    y1: Math.max(b, d),
  };
}

/** Box of one text run in PDF user space. Height falls back to the text matrix's vertical scale. */
function boxOfTextItem(item: PdfNoteTextItem): Box | null {
  const e = numberAt(item.transform, 4);
  const f = numberAt(item.transform, 5);
  const d = numberAt(item.transform, 3);
  if (![e, f, d, item.width].every((value) => Number.isFinite(value))) return null;
  const height = Number.isFinite(item.height) && item.height > 0 ? item.height : Math.abs(d);
  if (!(height > 0) || !(item.width > 0)) return null;
  return { x0: e, y0: f, x1: e + item.width, y1: f + height };
}

function intersectionArea(a: Box, b: Box): number {
  const w = Math.min(a.x1, b.x1) - Math.max(a.x0, b.x0);
  const h = Math.min(a.y1, b.y1) - Math.max(a.y0, b.y0);
  return w > 0 && h > 0 ? w * h : 0;
}

/**
 * Text covered by a markup annotation. A run counts when at least half of its own box lies inside
 * the annotation's box, so a mark that only grazes a neighbouring word does not pull it in.
 */
export function textUnderAnnotation(
  annotation: PdfNoteAnnotation,
  textItems: readonly PdfNoteTextItem[],
): string {
  const target = boxOfAnnotation(annotation);
  if (target === null) return "";
  const parts: string[] = [];
  for (const item of textItems) {
    const box = boxOfTextItem(item);
    if (box === null) continue;
    const area = (box.x1 - box.x0) * (box.y1 - box.y0);
    if (intersectionArea(box, target) >= area * 0.5 && item.str.trim() !== "") {
      parts.push(item.str);
    }
  }
  return normalizeExcerpt(parts.join(" "));
}

/** Collapses whitespace and bounds the length so a long run cannot flood the list. */
export function normalizeExcerpt(text: string): string {
  const collapsed = text.replace(/\s+/g, " ").trim();
  if (collapsed.length <= MAX_NOTE_EXCERPT_CHARS) return collapsed;
  return `${collapsed.slice(0, MAX_NOTE_EXCERPT_CHARS - 1).trimEnd()}…`;
}

/**
 * Builds the notes list for the given pages. Unknown annotation types (links, widgets, popups) are
 * skipped, not shown. The result is sorted by page, then top to bottom, and stops at
 * MAX_NOTE_ENTRIES; `truncated` tells the caller that more notes exist than were listed.
 */
export function collectPdfNotes(pages: readonly PdfNotePageInput[]): {
  entries: PdfNoteEntry[];
  truncated: boolean;
} {
  const collected: PdfNoteEntry[] = [];
  let truncated = false;
  const ordered = [...pages].sort((a, b) => a.page - b.page);
  for (const pageInput of ordered) {
    const onPage: PdfNoteEntry[] = [];
    pageInput.annotations.forEach((annotation, index) => {
      const kind = noteKindForSubtype(annotation.subtype);
      if (kind === null) return;
      const box = boxOfAnnotation(annotation);
      const top = box?.y1 ?? 0;
      const excerpt =
        kind === "text" || kind === "stamp"
          ? normalizeExcerpt(annotation.contentsObj?.str ?? "")
          : kind === "ink"
            ? ""
            : textUnderAnnotation(annotation, pageInput.textItems);
      onPage.push({
        key: `${pageInput.page}-${index}`,
        page: pageInput.page,
        kind,
        excerpt,
        top,
      });
    });
    onPage.sort((a, b) => b.top - a.top);
    for (const entry of onPage) {
      if (collected.length >= MAX_NOTE_ENTRIES) {
        truncated = true;
        break;
      }
      collected.push(entry);
    }
    if (truncated) break;
  }
  return { entries: collected, truncated };
}
