import paletteData from "./palettes.json" with { type: "json" };
import { hostOption } from "../appName.js";
import { createPaletteTheme, type SiblingPaletteData } from "../lib/theme/createPaletteTheme.js";

export type Theme = "dark" | "light";
export type Palette = "coderight" | "heardright" | "viewright" | "scraperight" | "mailright";

const theme = createPaletteTheme<Palette>({
  defaultPalette: { id: "coderight", label: "Default" },
  siblings: paletteData as Record<string, SiblingPaletteData>,
  themeStorageKey: "cr.theme.v1",
  paletteStorageKey: "cr.palette.v1",
});

export const PALETTES: { id: Palette; label: string }[] = theme.palettes;
export const shellThemeStore = theme.shellThemeStore;
export const useThemeStore = theme.useThemeStore;

/**
 * The palette list with the default palette labelled by the host (`HostOptions.defaultPaletteLabel`).
 * `PALETTES` keeps the neutral "Default" label; read this at render time to follow the host's option.
 */
export function listPalettes(): { id: Palette; label: string }[] {
  const defaultPaletteLabel = hostOption("defaultPaletteLabel");
  return PALETTES.map((palette) =>
    palette.id === "coderight" ? { id: palette.id, label: defaultPaletteLabel } : palette,
  );
}
