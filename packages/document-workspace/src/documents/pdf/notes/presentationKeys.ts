// Pure key and page rules for full-screen presentation. The component in PdfPresentation.tsx owns
// the DOM; this module only decides what a key means and where the page index may go.

export type PresentationAction = "next" | "previous" | "first" | "last" | "exit";

/** Maps a KeyboardEvent.key value to a presentation action, or null for keys we do not handle. */
export function presentationActionForKey(key: string): PresentationAction | null {
  switch (key) {
    case "ArrowRight":
    case "ArrowDown":
    case "PageDown":
    case " ":
      return "next";
    case "ArrowLeft":
    case "ArrowUp":
    case "PageUp":
    case "Backspace":
      return "previous";
    case "Home":
      return "first";
    case "End":
      return "last";
    case "Escape":
      return "exit";
    default:
      return null;
  }
}

/** Page number (1-based) after an action; stays within [1, pageCount]. Exit returns the page unchanged. */
export function nextPresentationPage(
  current: number,
  pageCount: number,
  action: PresentationAction,
): number {
  if (pageCount < 1) return 1;
  const last = pageCount;
  switch (action) {
    case "next":
      return Math.min(last, current + 1);
    case "previous":
      return Math.max(1, current - 1);
    case "first":
      return 1;
    case "last":
      return last;
    case "exit":
      return Math.min(Math.max(1, current), last);
  }
}
