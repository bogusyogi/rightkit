/** How a printed image is sized on the page. */
export type ImagePrintMode = "fit" | "actual";

/**
 * Inline CSS for the printed `<img>`. "fit" scales the picture down to the page, never up, so a
 * large photo lands on one sheet. "actual" prints at the picture's own pixel size (one CSS pixel per
 * 1/96 inch) and lets the page clip anything larger, which is what "actual size" means.
 */
export function imagePrintCss(mode: ImagePrintMode, size: { width: number; height: number } | null): string {
  if (mode === "actual" && size && size.width > 0 && size.height > 0) {
    return `display:block;width:${Math.round(size.width)}px;height:${Math.round(size.height)}px;`;
  }
  return "display:block;max-width:100%;max-height:100vh;width:auto;height:auto;margin:0 auto;object-fit:contain;";
}

/** The print mode a print request asks for. A request without a mode prints to fit. */
export function imagePrintModeFromEvent(event: Event): ImagePrintMode {
  const detail = (event as CustomEvent<{ mode?: unknown } | null>).detail;
  return detail && detail.mode === "actual" ? "actual" : "fit";
}
