/** Markdown reading controls: max reading width, font size and line
 *  spacing for the Markdown editor and preview. Each setting is `null` while it follows the global
 *  Typography settings (`--doc-*`), so existing installs look exactly as before. The values only
 *  become CSS variables on the document root; saved Markdown is never touched. */

export interface MarkdownReadingSettings {
  markdownReadingWidthPx: number | null;
  markdownFontSizePx: number | null;
  markdownLineHeight: number | null;
}

export const MARKDOWN_READING_LIMITS = {
  widthPx: { min: 480, max: 1400, step: 20 },
  fontSizePx: { min: 12, max: 28, step: 1 },
  lineHeight: { min: 1.2, max: 2.4, step: 0.05 },
} as const;

export const MARKDOWN_READING_DEFAULTS: MarkdownReadingSettings = {
  markdownReadingWidthPx: null,
  markdownFontSizePx: null,
  markdownLineHeight: null,
};

/** The global Typography values a null Markdown setting follows. */
export interface GlobalReadingSettings {
  readingWidthMode: string;
  readingWidthPx: number;
  fontSizePx: number;
  lineHeight: number;
}

/** The global reading column in pixels; null means full width. */
export function globalReadingWidthPx(
  settings: Pick<GlobalReadingSettings, "readingWidthMode" | "readingWidthPx">,
): number | null {
  return settings.readingWidthMode === "column" ? settings.readingWidthPx : null;
}

/** What Markdown currently reads with: each override, or the global value it follows while null.
 *  A null width means full width. */
export function effectiveMarkdownReading(
  settings: MarkdownReadingSettings & GlobalReadingSettings,
): {
  markdownReadingWidthPx: number | null;
  markdownFontSizePx: number;
  markdownLineHeight: number;
} {
  return {
    markdownReadingWidthPx: settings.markdownReadingWidthPx ?? globalReadingWidthPx(settings),
    markdownFontSizePx: settings.markdownFontSizePx ?? settings.fontSizePx,
    markdownLineHeight: settings.markdownLineHeight ?? settings.lineHeight,
  };
}

/** A persisted value as a number inside [min, max], or null (follow the global setting) when it is
 *  absent, null or not a finite number. Out-of-range values clamp rather than reset. */
export function clampReadingValue(
  value: unknown,
  limits: { min: number; max: number },
): number | null {
  if (value === null || value === undefined || value === "" || typeof value === "boolean") {
    return null;
  }
  const n = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(n)) return null;
  return Math.min(limits.max, Math.max(limits.min, n));
}

export function normalizeMarkdownReading(
  stored: Partial<Record<keyof MarkdownReadingSettings, unknown>>,
): MarkdownReadingSettings {
  const font = clampReadingValue(stored.markdownFontSizePx, MARKDOWN_READING_LIMITS.fontSizePx);
  const leading = clampReadingValue(stored.markdownLineHeight, MARKDOWN_READING_LIMITS.lineHeight);
  return {
    markdownReadingWidthPx: clampReadingValue(
      stored.markdownReadingWidthPx,
      MARKDOWN_READING_LIMITS.widthPx,
    ),
    markdownFontSizePx: font === null ? null : Math.round(font),
    markdownLineHeight: leading === null ? null : Math.round(leading * 100) / 100,
  };
}

/** The CSS variables the Markdown surfaces read (`var(--md-x, var(--doc-x))`). A null value means
 *  the variable must be removed so the global Typography value shows through. */
export function markdownReadingVars(
  settings: MarkdownReadingSettings,
): Record<"--md-measure" | "--md-size" | "--md-leading", string | null> {
  return {
    "--md-measure":
      settings.markdownReadingWidthPx === null ? null : `${settings.markdownReadingWidthPx}px`,
    "--md-size": settings.markdownFontSizePx === null ? null : `${settings.markdownFontSizePx}px`,
    "--md-leading": settings.markdownLineHeight === null ? null : String(settings.markdownLineHeight),
  };
}

/** Write the variables onto `root`, removing the ones that are null. */
export function applyMarkdownReadingVars(
  settings: MarkdownReadingSettings,
  root: HTMLElement = document.documentElement,
): void {
  for (const [name, value] of Object.entries(markdownReadingVars(settings))) {
    if (value === null) root.style.removeProperty(name);
    else if (root.style.getPropertyValue(name) !== value) root.style.setProperty(name, value);
  }
}
