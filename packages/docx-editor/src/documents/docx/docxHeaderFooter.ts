// The engine opens a header or footer for editing when its page area receives a double click. Its
// page click handler reads `detail === 2` on the `.layout-page-header` / `.layout-page-footer` element
// under the click, then calls its open routine with that page's number (eigenpal docx-editor-react
// dist/index.mjs, handlePagesClick, line 13, the `D.detail===2&&s` branch). Every page always has both
// area elements, so the engine also creates a header or footer the first time one is opened.

export type HeaderFooterKind = "header" | "footer";

const AREA_SELECTOR: Record<HeaderFooterKind, string> = {
  header: ".layout-page-header",
  footer: ".layout-page-footer",
};

/** Scroll the page's header or footer area into view and open it, the way a double click does.
 *  Returns false when the page or its area is not rendered. */
export function openHeaderFooterArea(
  pagesRoot: Element,
  kind: HeaderFooterKind,
  pageNumber: number,
): boolean {
  const page = pagesRoot.querySelector<HTMLElement>(`.layout-page[data-page-number="${pageNumber}"]`);
  const area = page?.querySelector<HTMLElement>(AREA_SELECTOR[kind]);
  if (!area) return false;
  area.scrollIntoView({ block: "center" });
  // A click with detail 2 is the engine's own double-click signal. It is dispatched on the area so
  // the engine's handler sees the same target a real double click would produce.
  area.dispatchEvent(
    new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, detail: 2, view: window }),
  );
  return true;
}
