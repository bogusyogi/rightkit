/** The range of the global reading line height, for its control and for what a stored value is held to. */
export const READING_LINE_HEIGHT = { min: 1.3, max: 2.1, step: 0.05 } as const;

/** The source view's zoom range in px, and the size it resets to. */
export const SOURCE_FONT_ZOOM = { base: 12, min: 10, max: 24 } as const;

/** The source view's text size presets, smallest first. Zooming may go past them. */
export const SOURCE_FONT_SIZES = [
  { id: "small", px: 11 },
  { id: "normal", px: 12 },
  { id: "large", px: 14 },
  { id: "x-large", px: 16 },
] as const;
