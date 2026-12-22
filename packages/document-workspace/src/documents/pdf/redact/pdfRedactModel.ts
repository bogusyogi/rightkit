// Pure geometry for redaction areas. An area is a page and a rectangle in PDF user space (before
// /Rotate), which is what `host/redact_apply.rs` takes. Screen drags are converted by the viewer
// (the page viewport maps CSS pixels to user space); this module only normalises and checks them.

export interface PdfUserRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PdfUserPoint {
  x: number;
  y: number;
}

/** A marked area. `id` is local to the editing session and is never sent to the host. */
export interface RedactArea {
  id: string;
  page: number;
  rect: PdfUserRect;
}

/** Mirrors `RedactAreaInput` in `host/redact_apply.rs`. */
export interface RedactAreaInput {
  page: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Same limit as `MAX_AREAS` in `host/redact_apply.rs`. */
export const MAX_REDACT_AREAS = 500;

/** A drag smaller than this (in PDF points, each side) is a stray click, not an area. */
export const MIN_AREA_POINTS = 2;

/** Normalises two opposite corners of a drag into a rectangle with positive size. */
export function rectFromCorners(a: PdfUserPoint, b: PdfUserPoint): PdfUserRect {
  const x = Math.min(a.x, b.x);
  const y = Math.min(a.y, b.y);
  return {
    x,
    y,
    width: Math.abs(a.x - b.x),
    height: Math.abs(a.y - b.y),
  };
}

/** True when every value is finite and the rectangle is big enough to be a deliberate mark. */
export function isUsableRect(rect: PdfUserRect): boolean {
  const finite = [rect.x, rect.y, rect.width, rect.height].every((v) => Number.isFinite(v));
  return (
    finite && rect.width >= MIN_AREA_POINTS && rect.height >= MIN_AREA_POINTS
  );
}

export function toRedactAreaInputs(areas: readonly RedactArea[]): RedactAreaInput[] {
  return areas.map((area) => ({
    page: area.page,
    x: area.rect.x,
    y: area.rect.y,
    width: area.rect.width,
    height: area.rect.height,
  }));
}

/** Plain words for how many areas are marked, for the confirm step. */
export function describeAreaCount(count: number): string {
  if (count === 0) return "No areas marked.";
  if (count === 1) return "1 area marked.";
  return `${count} areas marked.`;
}
