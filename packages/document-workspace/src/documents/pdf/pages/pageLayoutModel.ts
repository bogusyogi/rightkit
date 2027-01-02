/**
 * Pure model of the PDF page organiser: the draft layout the person edits, its conversion to the
 * wire shape the native `prepare_pdf_page_layout` command reads, page-list parsing for split and
 * merge, and plain-English messages for refusals. No React, no IPC, no file access.
 *
 * Page numbers are 1-based, as shown to the person. Every draft keeps one entry per original page;
 * a page marked not kept is deleted when the layout is saved, and can be restored until then.
 */

/** Longest page list accepted, matching `MAX_PAGE_LIST` in `crates/rightkit-pdf/src/host/pages.rs`. */
export const MAX_PAGE_LIST = 10_000;

export interface DraftPage {
  /** 1-based number of this page in the document as it was opened. */
  readonly page: number;
  /** Clockwise quarter turns added to this page, normalised to 0, 90, 180 or 270. */
  readonly degrees: number;
  readonly kept: boolean;
}

export interface DraftLayout {
  readonly pages: readonly DraftPage[];
}

/** A block of pages from another PDF, inserted after the first `afterKept` kept pages. */
export interface MergeDraft {
  readonly afterKept: number;
  /** 1-based pages of the other document, in order. `null` means all of its pages. */
  readonly pages: readonly number[] | null;
}

/** What a crop cuts from each side of the unturned page, as fractions of what it shows now. */
export interface PageCropWire {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

/** Wire shape read by `prepare_pdf_page_layout` (camelCase, matches `PageLayout` in Rust). */
export interface PageLayoutWire {
  readonly slots: readonly {
    readonly page: number;
    readonly degrees: number;
    readonly crop?: PageCropWire;
    /** Shows the page in full again. */
    readonly uncrop?: boolean;
  }[];
  readonly merge: { readonly at: number; readonly pages: readonly number[] | null } | null;
}

export function initialDraft(pageCount: number): DraftLayout {
  const pages: DraftPage[] = [];
  for (let page = 1; page <= pageCount; page += 1) {
    pages.push({ page, degrees: 0, kept: true });
  }
  return { pages };
}

export function keptCount(draft: DraftLayout): number {
  return draft.pages.filter((entry) => entry.kept).length;
}

/** True once anything differs from the document as opened. */
export function isDraftChanged(draft: DraftLayout): boolean {
  let expected = 1;
  for (const entry of draft.pages) {
    if (!entry.kept || entry.degrees !== 0 || entry.page !== expected) return true;
    expected += 1;
  }
  return false;
}

function replaceAt(
  draft: DraftLayout,
  index: number,
  change: (entry: DraftPage) => DraftPage,
): DraftLayout {
  if (index < 0 || index >= draft.pages.length) return draft;
  const pages = draft.pages.map((entry, i) => (i === index ? change(entry) : entry));
  return { pages };
}

/** Moves the entry at `index` one place up (-1) or down (+1) in the draft order. */
export function moveEntry(draft: DraftLayout, index: number, direction: -1 | 1): DraftLayout {
  const target = index + direction;
  if (index < 0 || index >= draft.pages.length) return draft;
  if (target < 0 || target >= draft.pages.length) return draft;
  const pages = [...draft.pages];
  const [moved] = pages.splice(index, 1);
  if (!moved) return draft;
  pages.splice(target, 0, moved);
  return { pages };
}

/** Turns the entry at `index` by one quarter turn, clockwise (+1) or anticlockwise (-1). */
export function turnEntry(draft: DraftLayout, index: number, quarterTurns: 1 | -1): DraftLayout {
  return replaceAt(draft, index, (entry) => ({
    ...entry,
    degrees: (((entry.degrees + quarterTurns * 90) % 360) + 360) % 360,
  }));
}

/** Marks the entry as deleted, or restores it. Deleting the last kept page is refused by
 * `validateDraft`, not here, so the person can still see and undo the state. */
export function setEntryKept(draft: DraftLayout, index: number, kept: boolean): DraftLayout {
  return replaceAt(draft, index, (entry) => ({ ...entry, kept }));
}

export type DraftProblem =
  | { readonly code: "no_pages_left" }
  | { readonly code: "merge_pages_invalid"; readonly message: string };

/** Problems that stop a save before anything is prepared. */
export function validateDraft(draft: DraftLayout, merge: MergeDraft | null): DraftProblem | null {
  if (keptCount(draft) === 0) return { code: "no_pages_left" };
  if (merge) {
    if (merge.afterKept < 0 || merge.afterKept > keptCount(draft)) {
      return {
        code: "merge_pages_invalid",
        message: "Choose a place to insert the pages that is on this document.",
      };
    }
    if (merge.pages !== null && merge.pages.length === 0) {
      return { code: "merge_pages_invalid", message: "Choose at least one page to merge in." };
    }
  }
  return null;
}

/** Converts a valid draft to the wire layout. Call `validateDraft` first. */
export function toWireLayout(draft: DraftLayout, merge: MergeDraft | null): PageLayoutWire {
  const slots = draft.pages
    .filter((entry) => entry.kept)
    .map((entry) => ({ page: entry.page, degrees: entry.degrees }));
  return {
    slots,
    merge: merge ? { at: merge.afterKept, pages: merge.pages ? [...merge.pages] : null } : null,
  };
}

export type PageListResult =
  | { readonly ok: true; readonly pages: number[] }
  | { readonly ok: false; readonly message: string };

/**
 * Parses a page list such as "1-3, 5, 8" into 1-based page numbers in the order written.
 * `pageCount` bounds the numbers; pass `null` when the count is not known (another document).
 */
export function parsePageList(text: string, pageCount: number | null): PageListResult {
  const trimmed = text.trim();
  if (trimmed === "") {
    return { ok: false, message: "Enter at least one page number, such as 1-3 or 5." };
  }
  const pages: number[] = [];
  const seen = new Set<number>();
  for (const rawPart of trimmed.split(",")) {
    const part = rawPart.trim();
    const match = /^(\d+)(?:\s*-\s*(\d+))?$/.exec(part);
    if (!match) {
      return { ok: false, message: `"${part}" is not a page number or a range such as 2-4.` };
    }
    const first = Number(match[1]);
    const last = match[2] === undefined ? first : Number(match[2]);
    if (last < first) {
      return { ok: false, message: `The range "${part}" goes backwards.` };
    }
    for (let page = first; page <= last; page += 1) {
      if (page < 1 || (pageCount !== null && page > pageCount)) {
        return { ok: false, message: `Page ${page} is not in this document.` };
      }
      if (seen.has(page)) {
        return { ok: false, message: `Page ${page} is listed more than once.` };
      }
      seen.add(page);
      pages.push(page);
      if (pages.length > MAX_PAGE_LIST) {
        return { ok: false, message: "That is too many pages at once." };
      }
    }
  }
  return { ok: true, pages };
}

/** Plain-English message for a refusal code from the native command or the model. */
export function describePageEditFailure(code: string): string {
  switch (code) {
    case "deletes_every_page":
    case "no_pages_left":
      return "Keep at least one page. A PDF cannot be saved with no pages, so nothing was changed.";
    case "too_long":
      return "That is too many pages at once. Choose fewer pages and try again.";
    case "duplicate_page":
      return "A page is listed more than once. Each page can appear once.";
    case "page_out_of_range":
      return "A page number is outside the document. Nothing was changed.";
    case "invalid_rotation":
      return "Pages can only be turned in quarter turns. Nothing was changed.";
    case "invalid_crop":
      return "That area is too small to crop to. Nothing was changed.";
    case "invalid_position":
      return "The pages cannot be inserted at that place. Nothing was changed.";
    case "missing_merge_source":
      return "Choose a PDF to merge in first. Nothing was changed.";
    case "no_pages_selected":
      return "Choose at least one page. Nothing was changed.";
    case "encrypted":
      return "This PDF is password protected, so its pages cannot be changed.";
    case "verification_failed":
      return "The changed file did not pass its check, so nothing was saved.";
    case "write_conflict":
    case "stale_source":
      return "The PDF changed on disk after it was opened. Nothing was saved. Reopen it and try again.";
    case "file_not_found":
      return "The PDF is no longer where it was. Nothing was saved.";
    case "file_not_readable":
      return "The PDF cannot be read. Check that you may open it, then try again. Nothing was saved.";
    default:
      return "The page change could not be made. Nothing was saved.";
  }
}
