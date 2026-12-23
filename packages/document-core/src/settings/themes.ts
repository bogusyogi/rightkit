import type { TokenPreset } from "@rightkit/theme";
import { accentPresets, documentThemes } from "./appearance.js";

export type ThemeMode = "light" | "dark";

export interface ThemeTokens {
  ink: string; // app background (canvas)
  panel: string; // sidebar / bars
  panel2: string; // elevated surfaces (menu, modal)
  paper: string; // primary text
  muted: string; // secondary text
  muted2: string; // metadata / disabled
  line: string; // borders
  primary: string; // main accent — ribbon, buttons, active states
  primaryHi: string; // accent hover
  secondary: string; // sparing accent — inline code, links, wordmark dot
  chrome: string; // window chrome: titlebar / sidebar / document bars
  chrome2: string; // elevated chrome: popovers / hover panels
  chromePaper: string; // primary text on chrome
  chromeMuted: string; // secondary text on chrome
  chromeMuted2: string; // disabled / metadata on chrome
  chromeLine: string; // chrome borders
  chromeHover: string; // chrome row hover / active wash
  danger: string; // destructive-action colour
  dangerHi: string; // destructive hover
}

export interface ThemePreset {
  id: string;
  name: string;
  mode: ThemeMode;
  tokens: ThemeTokens;
}

export interface AccentPreset {
  id: string;
  name: string;
  dark: string;
  light: string;
}

export function themeById(id: string): ThemePreset {
  const themes = documentThemes();
  return themes.find((t) => t.id === id) ?? themes[0];
}

/** A theme as a published `TokenPreset`: the host app flat token names (`--ink`, `--copper`, ...) as the
 *  base palette. `presetTokens(preset)` returns the record `applyTokens` writes; accents are merged
 *  per mode by `accentPreset`. */
export function tokenPreset(theme: ThemePreset): TokenPreset {
  const t = theme.tokens;
  return {
    id: theme.id,
    mode: theme.mode,
    tokens: {
      "--ink": t.ink,
      "--reader-surface": t.ink,
      "--reader-text": t.paper,
      "--reader-line": t.line,
      "--panel": t.panel,
      "--panel-2": t.panel2,
      "--paper": t.paper,
      "--muted": t.muted,
      "--muted-2": t.muted2,
      "--line": t.line,
      "--copper": t.primary,
      "--copper-hi": t.primaryHi,
      "--accent-2": t.secondary,
      "--danger": t.danger,
      "--danger-hi": t.dangerHi,
      "--chrome": t.chrome,
      "--chrome-2": t.chrome2,
      "--chrome-paper": t.chromePaper,
      "--chrome-muted": t.chromeMuted,
      "--chrome-muted-2": t.chromeMuted2,
      "--chrome-line": t.chromeLine,
      "--chrome-hover": t.chromeHover,
    },
  };
}

/** Accent choices for one theme mode, keyed by accent id, writing `variable` (`--copper` or `--accent-2`). */
export function accentPreset(
  theme: ThemePreset,
  variable: "--copper" | "--accent-2",
): TokenPreset {
  return {
    ...tokenPreset(theme),
    accents: Object.fromEntries(
      accentPresets().map((accent) => [accent.id, { [variable]: accent[theme.mode] }]),
    ),
  };
}
