/**
 * Pure model of the PDF crop tool: the area to keep, how dragging and typing change it, which pages
 * it applies to, and its conversion to the page layout the native `prepare_pdf_page_layout` command
 * reads. No React, no IPC.
 *
 * An area is kept as what it cuts from each side, in fractions of the page as it is shown. One area
 * then fits pages of any size, and zooming changes nothing.
 */
import type { PageCropWire, PageLayoutWire } from "../pages/pageLayoutModel.js";

export interface CropInsets {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

export type CropSide = keyof CropInsets;

/** What a drag holds: an edge or a corner ("n", "se"), or the whole area ("move"). */
export type CropGrip = "n" | "s" | "e" | "w" | "nw" | "ne" | "sw" | "se" | "move";

export const NO_CROP: CropInsets = { left: 0, top: 0, right: 0, bottom: 0 };

/** Smallest share of the page's width or height an area may keep. */
export const MIN_KEPT = 0.02;

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));

export function isCropping(insets: CropInsets): boolean {
  return insets.left > 0 || insets.top > 0 || insets.right > 0 || insets.bottom > 0;
}

/** The area between two corners, each in fractions of the page. `null` when it is too small to mean. */
export function areaFromCorners(
  ax: number,
  ay: number,
  bx: number,
  by: number,
): CropInsets | null {
  const x0 = clamp(Math.min(ax, bx), 0, 1);
  const x1 = clamp(Math.max(ax, bx), 0, 1);
  const y0 = clamp(Math.min(ay, by), 0, 1);
  const y1 = clamp(Math.max(ay, by), 0, 1);
  if (x1 - x0 < MIN_KEPT || y1 - y0 < MIN_KEPT) return null;
  return { left: x0, top: y0, right: 1 - x1, bottom: 1 - y1 };
}

/** The area after a drag of `grip` by (dx, dy), in fractions of the page. It stays on the page. */
export function dragArea(from: CropInsets, grip: CropGrip, dx: number, dy: number): CropInsets {
  if (grip === "move") {
    const x = clamp(dx, -from.left, from.right);
    const y = clamp(dy, -from.top, from.bottom);
    return {
      left: from.left + x,
      right: from.right - x,
      top: from.top + y,
      bottom: from.bottom - y,
    };
  }
  let { left, top, right, bottom } = from;
  if (grip.includes("w")) left = clamp(left + dx, 0, 1 - right - MIN_KEPT);
  if (grip.includes("e")) right = clamp(right - dx, 0, 1 - left - MIN_KEPT);
  if (grip.includes("n")) top = clamp(top + dy, 0, 1 - bottom - MIN_KEPT);
  if (grip.includes("s")) bottom = clamp(bottom - dy, 0, 1 - top - MIN_KEPT);
  return { left, top, right, bottom };
}

/** The area with one side's cut typed in, as a fraction. The opposite side is left alone. */
export function withSide(insets: CropInsets, side: CropSide, value: number): CropInsets {
  const opposite = { left: "right", right: "left", top: "bottom", bottom: "top" } as const;
  const most = 1 - insets[opposite[side]] - MIN_KEPT;
  return { ...insets, [side]: Number.isFinite(value) ? clamp(value, 0, most) : 0 };
}

/**
 * The cut as the native side reads it: the sides of the page before it is turned. `rotation` is how
 * far the page is turned clockwise where the area was drawn.
 */
export function toPageSides(insets: CropInsets, rotation: number): PageCropWire {
  const { left, top, right, bottom } = insets;
  switch (((rotation % 360) + 360) % 360) {
    case 90:
      return { left: top, top: right, right: bottom, bottom: left };
    case 180:
      return { left: right, top: bottom, right: left, bottom: top };
    case 270:
      return { left: bottom, top: left, right: top, bottom: right };
    default:
      return { left, top, right, bottom };
  }
}

/** The pages from `first` to `pageCount`, `step` apart. */
export function everyPage(pageCount: number, first = 1, step = 1): number[] {
  const pages: number[] = [];
  for (let page = first; page <= pageCount; page += step) pages.push(page);
  return pages;
}

/**
 * The selection after a click on `page`. A click adds the page or takes it out. With Shift it adds
 * every page from the last one clicked (`anchor`) to this one.
 */
export function clickPage(
  selected: readonly number[],
  page: number,
  anchor: number | null,
  shift: boolean,
): number[] {
  const next = new Set(selected);
  if (shift && anchor !== null) {
    for (let p = Math.min(anchor, page); p <= Math.max(anchor, page); p += 1) next.add(p);
  } else if (!next.delete(page)) {
    next.add(page);
  }
  return [...next].sort((a, b) => a - b);
}

/** Sorted pages as people write them: "1-3, 5". `parsePageList` reads it back. */
export function formatPageList(pages: readonly number[]): string {
  const parts: string[] = [];
  let start = 0;
  pages.forEach((page, index) => {
    if (pages[index + 1] === page + 1) return;
    const first = pages[start] ?? page;
    parts.push(first === page ? `${page}` : `${first}-${page}`);
    start = index + 1;
  });
  return parts.join(", ");
}

/** Every page kept in its place; `pages` are cropped, or shown in full again when `insets` is `null`. */
export function cropLayout(
  pageCount: number,
  pages: readonly number[],
  insets: CropInsets | null,
  rotationOf: (page: number) => number,
): PageLayoutWire {
  const chosen = new Set(pages);
  return {
    slots: Array.from({ length: pageCount }, (_, index) => {
      const page = index + 1;
      if (!chosen.has(page)) return { page, degrees: 0 };
      return insets === null
        ? { page, degrees: 0, uncrop: true }
        : { page, degrees: 0, crop: toPageSides(insets, rotationOf(page)) };
    }),
    merge: null,
  };
}
