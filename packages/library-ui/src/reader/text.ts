// The text rules of a transcript reader: which text a view shows, word count, reading time and
// the text of each carousel slide.
import type { LibraryDetail, LibraryDetailView } from "../contract.js";

export type DetailTab = LibraryDetailView;

// Text shown for a given tab — kept in one place so copy, word count, and
// find-in-transcript all operate on exactly what the reader renders.
export function textForTab(detail: LibraryDetail, tab: DetailTab): string {
  switch (tab) {
    case "txt":
      return detail.text;
    case "txtTime":
      return detail.timedText ?? detail.text;
    case "md":
      return detail.markdown ?? detail.text;
    case "mdTime":
      return detail.timedMarkdown ?? detail.markdown ?? detail.text;
    case "srt":
      return detail.srt ?? detail.text;
  }
}

/** Whitespace-delimited word count. */
export function countWords(text: string | null | undefined): number {
  if (!text) return 0;
  return text.trim().split(/\s+/).filter(Boolean).length;
}

// ~200 wpm average reading speed; rounded up so very short transcripts read "1 min".
export function readingMinutes(words: number): number {
  return Math.max(1, Math.round(words / 200));
}

/** The text of each slide of a carousel, from the engine's `[caption]` and `[slide N]` blocks. */
export function splitSlideText(fullText: string, count: number): string[] {
  if (count === 0) return [];
  // The engine writes the carousel text as `[caption]` and `[slide N]`
  // marker blocks — map on the markers, not on blank lines, so a slide
  // whose OCR contains empty lines can't shift text onto the wrong slide
  // (and the caption can't land on slide 1 as if it were OCR).
  const result = Array.from({ length: count }, () => "");
  const markers = [...fullText.matchAll(/^\[(caption|slide)(?:\s+(\d+))?\]\s*$/gm)];
  let caption = "";
  for (let i = 0; i < markers.length; i++) {
    const m = markers[i];
    const start = (m.index ?? 0) + m[0].length;
    const end =
      i + 1 < markers.length ? (markers[i + 1].index ?? fullText.length) : fullText.length;
    const body = fullText.slice(start, end).trim();
    if (m[1] === "caption") {
      caption = body;
      continue;
    }
    const n = m[2] ? Number.parseInt(m[2], 10) : 0;
    if (n >= 1 && n <= count) {
      result[n - 1] = body;
    }
  }
  // The caption belongs to the post rather than any slide; prepend it to
  // the first pane so the reader doesn't lose it entirely.
  if (caption) result[0] = result[0] ? `${caption}

${result[0]}` : caption;
  return result;
}

/** The views a detail has content for; plain text is always present. */
export function availableViews(detail: LibraryDetail): LibraryDetailView[] {
  const views: LibraryDetailView[] = ["txt"];
  if (detail.timedText?.trim()) views.push("txtTime");
  if (detail.markdown?.trim()) views.push("md");
  if (detail.timedMarkdown?.trim()) views.push("mdTime");
  if (detail.srt?.trim()) views.push("srt");
  return views;
}
