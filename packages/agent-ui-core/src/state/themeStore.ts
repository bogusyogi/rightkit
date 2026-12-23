import { create } from "zustand";
import { applyStoredThemeSync, createThemeStore } from "@rightkit/react-shell";
import { applyTokens, presetTokens, type TokenPreset } from "@rightkit/theme";
import paletteData from "./palettes.json" with { type: "json" };
import { hostOption } from "../appName.js";
import { writeStored } from "../lib/failures.js";

export type Theme = "dark" | "light";
export type Palette = "coderight" | "heardright" | "viewright" | "scraperight" | "mailright";

type SiblingPalette = Exclude<Palette, "coderight">;
type PaletteData = Record<SiblingPalette, { label: string; dark: Record<string, string>; light: Record<string, string> }>;
const SIBLINGS = paletteData as PaletteData;

export const PALETTES: { id: Palette; label: string }[] = [
  { id: "coderight", label: "Default" },
  ...(Object.keys(SIBLINGS) as SiblingPalette[]).map((id) => ({ id, label: SIBLINGS[id].label })),
];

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

/**
 * Sibling palettes are RightKit token presets (`@rightkit/theme` `applyTokens` / `presetTokens`), one
 * per palette and mode. the host app is the :root default in index.css (no preset applied). A light preset
 * layers its overrides over the palette's dark tokens, the same cascade the retired CSS blocks had.
 */
const PRESETS: Record<SiblingPalette, Record<Theme, TokenPreset>> = Object.fromEntries(
  (Object.keys(SIBLINGS) as SiblingPalette[]).map((id) => [
    id,
    {
      dark: { id, mode: "dark", tokens: SIBLINGS[id].dark },
      light: { id, mode: "light", tokens: { ...SIBLINGS[id].dark, ...SIBLINGS[id].light } },
    },
  ]),
) as Record<SiblingPalette, Record<Theme, TokenPreset>>;

const THEME_KEY = "cr.theme.v1";
const PALETTE_KEY = "cr.palette.v1";

function hasDom(): boolean {
  return typeof document !== "undefined" && !!document.documentElement;
}

function readStoredPalette(): Palette {
  try {
    const v = localStorage.getItem(PALETTE_KEY);
    return PALETTES.some((p) => p.id === v) ? (v as Palette) : "coderight";
  } catch {
    return "coderight";
  }
}

const THEME_OPTIONS = {
  storageKey: THEME_KEY,
  darkRemovesAttribute: true,
  defaultChoice: "dark" as const,
};

export const shellThemeStore = createThemeStore(THEME_OPTIONS);

function toTheme(choice: "light" | "dark" | "system"): Theme {
  return shellThemeStore.resolved(choice);
}

let undoPalette: (() => void) | null = null;

function applyPalette(palette: Palette, theme: Theme) {
  if (!hasDom()) return;
  undoPalette?.();
  undoPalette = null;
  if (palette === "coderight") return;
  undoPalette = applyTokens(presetTokens(PRESETS[palette][theme]));
}

applyStoredThemeSync(THEME_OPTIONS);
const INITIAL_THEME = toTheme(shellThemeStore.read());
const INITIAL_PALETTE = readStoredPalette();
applyPalette(INITIAL_PALETTE, INITIAL_THEME);
let activePalette: Palette = INITIAL_PALETTE;
shellThemeStore.subscribe((choice) => applyPalette(activePalette, toTheme(choice)));

interface ThemeStoreState {
  palette: Palette;
  setPalette: (palette: Palette) => void;
}

export const useThemeStore = create<ThemeStoreState>((set) => ({
  palette: INITIAL_PALETTE,
  setPalette(palette) {
    activePalette = palette;
    applyPalette(palette, toTheme(shellThemeStore.read()));
    writeStored(PALETTE_KEY, palette);
    set({ palette });
  },
}));
