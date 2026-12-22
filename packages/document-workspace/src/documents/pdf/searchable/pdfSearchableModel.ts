// Turns the recognised lines of each page into the payload `host/searchable_layer.rs` takes. The
// rectangles stay normalised (0..1 of the rendered page, origin top-left), which is what the OCR
// backend reports, so nothing is converted here except dropping lines that hold no text.

import type { OcrLine } from "../pdfOcr.js";

/** Same limits as `MAX_PAGES`, `MAX_LINES_PER_PAGE` and `MAX_LINE_CHARS` in the host module. */
export const MAX_SEARCHABLE_PAGES = 2_000;
export const MAX_SEARCHABLE_LINES_PER_PAGE = 5_000;
export const MAX_SEARCHABLE_LINE_CHARS = 2_000;

export interface SearchableLineInput {
  text: string;
  rect: { x: number; y: number; width: number; height: number };
}

export interface SearchablePageInput {
  page: number;
  lines: SearchableLineInput[];
}

/** Keeps the lines that have text, in order. Throws when a limit would be exceeded, so the save
 *  never sends a partial page. */
export function searchablePageInput(page: number, lines: readonly OcrLine[]): SearchablePageInput {
  const kept: SearchableLineInput[] = [];
  for (const line of lines) {
    const text = line.text.trim();
    if (text === "") continue;
    if (text.length > MAX_SEARCHABLE_LINE_CHARS) {
      throw new Error(`Page ${page} has a line longer than ${MAX_SEARCHABLE_LINE_CHARS} characters.`);
    }
    kept.push({
      text,
      rect: {
        x: line.rect.x,
        y: line.rect.y,
        width: line.rect.width,
        height: line.rect.height,
      },
    });
  }
  if (kept.length > MAX_SEARCHABLE_LINES_PER_PAGE) {
    throw new Error(`Page ${page} has more than ${MAX_SEARCHABLE_LINES_PER_PAGE} lines of text.`);
  }
  return { page, lines: kept };
}

/** Builds the payload for every page that has recognised lines, in page order. */
export function searchablePagesInput(
  linesByPage: ReadonlyMap<number, readonly OcrLine[]>,
): SearchablePageInput[] {
  const pages = [...linesByPage.entries()]
    .filter(([, lines]) => lines.some((line) => line.text.trim() !== ""))
    .sort(([a], [b]) => a - b)
    .map(([page, lines]) => searchablePageInput(page, lines));
  if (pages.length > MAX_SEARCHABLE_PAGES) {
    throw new Error(`More than ${MAX_SEARCHABLE_PAGES} pages have recognised text.`);
  }
  return pages;
}
