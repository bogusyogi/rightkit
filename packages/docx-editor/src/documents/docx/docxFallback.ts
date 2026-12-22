import { hostId } from "@rightkit/document-core/host";

/**
 * Decides whether the painted DOCX pages show no readable text although the parsed document has
 * some. `textContent` alone cannot tell, because a span can exist yet have no box, be clipped away,
 * or be painted in the page colour; so each painted text node is checked for a real box inside its
 * page and a colour that is not transparent or the page white. Returns the source text to show as a
 * read-only overlay, or null when text is visible (or the pages have not painted yet, or the pane is
 * not the active one: a hidden pane has no boxes and would read as blank).
 */
export function detectBlankDocxRender(root: HTMLElement | null, sourceText: string): string | null {
  const text = sourceText.trim();
  if (!text) return null;
  const stateAttr = "data-vr-pane-state";
  const pane = root?.closest(`[${stateAttr}]`);
  if (pane && pane.getAttribute(stateAttr) !== "active") return null;
  const pages = root?.querySelectorAll<HTMLElement>(".layout-page");
  if (!pages || pages.length === 0) return containsCjk(text) ? text : null;
  for (const page of Array.from(pages)) {
    if (pageHasVisibleText(page)) return null;
  }
  return text;
}

export function pageHasVisibleText(page: HTMLElement): boolean {
  const pageRect = page.getBoundingClientRect();
  const walker = page.ownerDocument.createTreeWalker(page, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!(node.textContent ?? "").trim()) continue;
    const element = node.parentElement;
    if (element && elementShowsInk(element, page, pageRect)) return true;
  }
  return false;
}

function elementShowsInk(element: HTMLElement, page: HTMLElement, pageRect: DOMRect): boolean {
  const rect = element.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  if (pageRect.width > 0 && pageRect.height > 0) {
    const outside =
      rect.right <= pageRect.left ||
      rect.left >= pageRect.right ||
      rect.bottom <= pageRect.top ||
      rect.top >= pageRect.bottom;
    if (outside) return false;
  }
  const view = element.ownerDocument.defaultView;
  if (!view) return true;
  const style = view.getComputedStyle(element);
  if (style.visibility === "hidden" || style.display === "none") return false;
  if (Number.parseFloat(style.opacity) === 0) return false;
  const ink = parseColor(style.color);
  // An unparseable colour (not rgb/rgba) is not evidence of invisible text.
  if (ink && ink.a === 0) return false;
  if (!ink || !isNearWhite(ink)) return true;
  // Near-white text reads only on a darker fill; look for one between the text and the page.
  for (let node: HTMLElement | null = element; node; node = node.parentElement) {
    const fill = parseColor(view.getComputedStyle(node).backgroundColor);
    if (fill && fill.a > 0 && !isNearWhite(fill)) return true;
    if (node === page) break;
  }
  return false;
}

interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

function parseColor(value: string): Rgba | null {
  const match = /^rgba?\(\s*(\d+)[,\s]+(\d+)[,\s]+(\d+)(?:[,\s/]+([\d.]+))?\s*\)$/.exec(
    value.trim(),
  );
  if (!match) return null;
  return {
    r: Number(match[1]),
    g: Number(match[2]),
    b: Number(match[3]),
    a: match[4] === undefined ? 1 : Number(match[4]),
  };
}

function isNearWhite(color: Rgba): boolean {
  return color.r >= 245 && color.g >= 245 && color.b >= 245;
}

function containsCjk(text: string): boolean {
  return /[\u3400-\u9FFF\uF900-\uFAFF]/u.test(text);
}
