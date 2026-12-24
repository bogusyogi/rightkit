import { SOURCE_FONT_ZOOM } from "@rightkit/document-core/settings/readingLimits";
import type { KeyboardEvent } from "react";
import type { LoadedDocument, ViewMode } from "@rightkit/document-core/documents/types";
import { bundledFonts } from "@rightkit/document-core/settings/appearance";
import { isMarkdownFormat } from "../../documents/capabilities.js";

// Formats whose reading/source text the shell's zoom settings actually size. HTML's interactive
// preview owns its own iframe zoom (Ctrl+wheel in-page), so its popover stepper follows the source
// drawer's zoom setting — see the comment in AppearancePopover.
const AA_FORMATS = new Set<LoadedDocument["format"]>(["md", "mdx", "txt", "html"]);

/** Whether the bottom bar offers the text-size popover for this format. */
export function hasTextAppearance(format: LoadedDocument["format"]): boolean {
  return AA_FORMATS.has(format);
}

/** Reading fonts offered for Markdown and text (monospace faces stay for code and source). Read
 *  at use time so the host's appearance configuration, applied before the first render, is seen. */
export function readingFonts() {
  return bundledFonts().filter((f) => f.kind !== "mono");
}

/** Column-width slider bounds and the default that Reset returns to, in px. */
export const READING_WIDTH = { min: 560, max: 960, step: 20, reset: 700 } as const;

/** The width modes the Content width control offers, in order. */
export const READING_WIDTH_MODES = ["full", "column"] as const;

/** Which zoom setting and bounds the popover steps. Same key/base/min/max the Ctrl/Cmd+wheel
 *  zoom in useDocumentZoom uses: reading surfaces take fontSizePx (base 16, 12–28), source
 *  surfaces take sourceFontSizePx (base 12, 10–24). HTML's preview zoom lives inside its
 *  opaque-origin iframe, so its shell-owned text size is the source drawer's. */
export function appearanceSurface(
  doc: Pick<LoadedDocument, "format">,
  view: ViewMode,
): {
  sourceSurface: boolean;
  zoomKey: "sourceFontSizePx" | "fontSizePx";
  base: number;
  min: number;
  max: number;
} {
  const sourceSurface =
    doc.format === "html" || (isMarkdownFormat(doc.format) && view === "source");
  if (sourceSurface) return { sourceSurface, zoomKey: "sourceFontSizePx", ...SOURCE_FONT_ZOOM };
  return { sourceSurface, zoomKey: "fontSizePx", base: 16, min: 12, max: 28 };
}

/** The zoom level as a percentage of its base. */
export function zoomPercent(current: number, base: number): number {
  return Math.round((current / base) * 100);
}

/** Radio-group keys: arrows move and select within the group; the group is one Tab stop. */
export function moveRadioFocus(e: KeyboardEvent<HTMLElement>): void {
  const step =
    e.key === "ArrowDown" || e.key === "ArrowRight"
      ? 1
      : e.key === "ArrowUp" || e.key === "ArrowLeft"
        ? -1
        : 0;
  if (!step) return;
  const radios = Array.from(e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]'));
  const at = radios.indexOf(e.target as HTMLElement);
  if (at < 0) return;
  e.preventDefault();
  const next = radios[(at + step + radios.length) % radios.length];
  next.focus();
  next.click();
}
