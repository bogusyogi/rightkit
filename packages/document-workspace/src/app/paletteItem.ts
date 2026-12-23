import type { ReactNode } from "react";

/** A palette row as the host words it. */
export interface PaletteItem {
  id: string;
  label: string;
  hint?: string; // right-aligned tag: a shortcut, "open tab", "recent", etc.
  icon?: ReactNode; // optional leading glyph (Phosphor) — decorative; label stays the match target.
  /** The section heading the row is listed under. */
  group: string;
  run: () => void;
}
