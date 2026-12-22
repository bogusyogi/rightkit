// Shared viewer primitives: zoom bounds, find-highlight colors, DPR bounding, rotation math, the
// text-layer highlighter, and the thumbnail width.
import { findLiteralMatches, findRegexMatches } from "./searchUtils.js";

export const ZOOM_MIN = 0.25;
export const ZOOM_MAX = 5;

// Translucent so the canvas-rendered glyph shows through the (invisible) text layer.
export const MARK_BG = "rgba(255,200,0,.40)";
export const MARK_ACTIVE_BG = "rgba(255,140,0,.65)";

export const THUMB_W = 130;
export const MAX_PDF_CANVAS_PIXELS = 16_000_000;

export function boundedCanvasDpr(
  viewport: { width: number; height: number },
  desiredDpr: number,
): number {
  const dpr = Number.isFinite(desiredDpr) && desiredDpr > 0 ? desiredDpr : 1;
  const cssPixels = Math.max(1, viewport.width * viewport.height);
  const maxDpr = Math.sqrt(MAX_PDF_CANVAS_PIXELS / cssPixels);
  return Math.min(Math.max(0.1, dpr), maxDpr);
}

export function viewportRotation(pageRotation: number | undefined, userRotation: number): number {
  const page = Number.isFinite(pageRotation) ? (pageRotation ?? 0) : 0;
  const user = Number.isFinite(userRotation) ? userRotation : 0;
  return (((page + user) % 360) + 360) % 360;
}

/** How many pages (from page 1) may render: all of them unless `max` is a finite number, in which
 *  case it is floored and bounded to `0..numPages`. Absent/NaN means unlimited. */
export function renderPageLimit(numPages: number, max?: number): number {
  const total = Math.max(0, Math.floor(numPages) || 0);
  if (max === undefined || max === null || typeof max !== "number" || Number.isNaN(max)) return total;
  return Math.max(0, Math.min(total, Math.floor(max)));
}

export function clampScale(scale: number): number {
  return Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, scale));
}

/** Race `promise` against a timeout so a stuck pdf.js call rejects instead of hanging. */
export async function withTimeout<T>(promise: Promise<T>, ms: number, message: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(message)), ms);
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

export interface HighlightSpanOptions {
  matchCase?: boolean;
  wholeWord?: boolean;
  /** Read the query as a regular expression (see `findRegexMatches`). Default false: literal. */
  regex?: boolean;
  /** Background for matches. Default `MARK_BG`. */
  markBg?: string;
  /** Background for the match at `activeOccurrence`. Default `MARK_ACTIVE_BG`. */
  markActiveBg?: string;
  /** 0-based index, among this span's matches in text order, drawn with `markActiveBg`. Absent: no
   *  active match in this span (every match uses `markBg`). */
  activeOccurrence?: number;
}

/** Wrap every occurrence of `q` inside a rendered text-layer span with <mark>. Reads the span's
 *  clean textContent each call, so re-running with a new query/options is idempotent; a span with
 *  no match is flattened back to plain text. Without the colour options the output is unchanged. */
export function highlightSpan(
  span: HTMLElement,
  q: string,
  options?: HighlightSpanOptions,
): void {
  const text = span.textContent ?? "";
  const matches = options?.regex ? findRegexMatches(text, q, options) : findLiteralMatches(text, q, options);
  if (matches.length === 0) {
    if (span.childElementCount > 0) span.replaceChildren(document.createTextNode(text));
    return;
  }
  // The colour goes into a style string: a value that could add a declaration or fetch a resource is ignored.
  const safeColor = (value: string | undefined, fallback: string) =>
    value && !/[;{}<>\\]|url\(|image\(|expression\(/i.test(value) ? value : fallback;
  const markBg = safeColor(options?.markBg, MARK_BG);
  const markActiveBg = safeColor(options?.markActiveBg, MARK_ACTIVE_BG);
  const frag = document.createDocumentFragment();
  let pos = 0;
  matches.forEach((m, index) => {
    if (m.start > pos) frag.appendChild(document.createTextNode(text.slice(pos, m.start)));
    const mark = document.createElement("mark");
    const background = index === options?.activeOccurrence ? markActiveBg : markBg;
    mark.style.cssText = `background:${background};color:inherit;border-radius:2px`;
    mark.textContent = text.slice(m.start, m.end);
    frag.appendChild(mark);
    pos = m.end;
  });
  if (pos < text.length) frag.appendChild(document.createTextNode(text.slice(pos)));
  span.replaceChildren(frag);
}

/** Wrap every occurrence of `q` inside a rendered pdf.js text layer with <mark>, matching over the
 *  text of the whole page, as `readPdfPageText` joins it, so a match may cross spans. Every <mark>
 *  carries `data-pdf-match` with the 0-based index of its match; a match that crosses spans has one
 *  <mark> in each. An empty `q` removes the marks. Safe to call again with another query. */
export function highlightTextLayer(
  layer: HTMLElement,
  q: string,
  options?: Pick<HighlightSpanOptions, "matchCase" | "wholeWord" | "regex" | "markBg">,
): void {
  let text = "";
  const spans: { span: HTMLElement; start: number; end: number }[] = [];
  layer.querySelectorAll<HTMLElement>("span, br").forEach((element) => {
    if (element.tagName === "BR") {
      text += "\n";
      return;
    }
    if (element.querySelector("span")) return;
    const start = text.length;
    text += element.textContent ?? "";
    spans.push({ span: element, start, end: text.length });
  });
  const matches = !q ? [] : options?.regex ? findRegexMatches(text, q, options) : findLiteralMatches(text, q, options);
  const markBg = options?.markBg && !/[;{}<>\\]|url\(|image\(|expression\(/i.test(options.markBg) ? options.markBg : MARK_BG;
  let first = 0;
  for (const { span, start, end } of spans) {
    while (first < matches.length && matches[first].end <= start) first += 1;
    const frag = document.createDocumentFragment();
    let pos = start;
    for (let index = first; index < matches.length && matches[index].start < end; index += 1) {
      const from = Math.max(matches[index].start, start);
      const to = Math.min(matches[index].end, end);
      if (from > pos) frag.append(text.slice(pos, from));
      const mark = document.createElement("mark");
      mark.style.cssText = `background:${markBg};color:inherit;border-radius:2px`;
      mark.dataset.pdfMatch = String(index);
      mark.textContent = text.slice(from, to);
      frag.append(mark);
      pos = to;
    }
    if (pos === start) {
      if (span.childElementCount > 0) span.textContent = text.slice(start, end);
      continue;
    }
    if (pos < end) frag.append(text.slice(pos, end));
    span.replaceChildren(frag);
  }
}
