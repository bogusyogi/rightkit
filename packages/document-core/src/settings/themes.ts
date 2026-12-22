import type { TokenPreset } from "@rightkit/theme";
import { hostAppName } from "../host.js";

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

export const THEMES: ThemePreset[] = [
  {
    id: "suite-light",
    name: "Light",
    mode: "light",
    tokens: {
      ink: "#FFFEFA",
      panel: "#FFFFFF",
      panel2: "#F2F1ED",
      paper: "#242421",
      muted: "#5B5D58",
      muted2: "#545651",
      line: "#DFDED9",
      primary: "#246F60",
      primaryHi: "#1B584C",
      secondary: "#246F60",
      chrome: "#F2F1ED",
      chrome2: "#FFFEFA",
      chromePaper: "#242421",
      chromeMuted: "#5B5D58",
      chromeMuted2: "#5B5D58",
      chromeLine: "#CFCEC8",
      chromeHover: "#E6E5E1",
      danger: "#A8433B",
      dangerHi: "#8F352E",
    },
  },
  {
    id: "suite-dark",
    name: "Dark",
    mode: "dark",
    tokens: {
      ink: "#3C3E3E",
      panel: "#4A4C4C",
      panel2: "#454747",
      paper: "#F5F4EF",
      muted: "#D3D4D0",
      muted2: "#C4C7C2",
      line: "#5C5E5E",
      primary: "#AEE8D9",
      primaryHi: "#C9F2E7",
      secondary: "#AEE8D9",
      chrome: "#2A2B2B",
      chrome2: "#3C3E3E",
      chromePaper: "#F5F4EF",
      chromeMuted: "#D3D4D0",
      chromeMuted2: "#BCC0BB",
      chromeLine: "#515353",
      chromeHover: "#3E4040",
      danger: "#FFC6C0",
      dangerHi: "#FFD9D5",
    },
  },
];

/** The shipped themes: one look, light or dark grey (Settings, Aa popover, palette, appearance menu). */
export const BASE_THEME_IDS = ["suite-light", "suite-dark"] as const;

/** Each choice owns a dark- and light-body value so the same intent remains readable. */
export const ACCENT_PRESETS: AccentPreset[] = [
  { id: "green", name: "Green", dark: "#AEE8D9", light: "#246F60" },
  // A getter: the name reads hostAppName() when displayed, not at import, so setHostAppName() at host startup takes effect.
  {
    id: "blue",
    get name() {
      return `${hostAppName()} blue`;
    },
    dark: "#3FA3DE",
    light: "#0C6AA5",
  },
  { id: "copper", name: "Copper", dark: "#C46A3D", light: "#9D5530" },
  { id: "iris", name: "Iris", dark: "#A78BFA", light: "#6D4BC3" },
  { id: "amber", name: "Amber", dark: "#E0A458", light: "#87570E" },
  { id: "sienna", name: "Sienna", dark: "#D47A4A", light: "#A5552B" },
  { id: "grey", name: "Grey", dark: "#C7CBD2", light: "#535A65" },
  { id: "teal", name: "Teal", dark: "#5EC8C8", light: "#217A7A" },
  { id: "sage", name: "Sage", dark: "#9DB4A0", light: "#4F6B5B" },
];

export const DEFAULT_DARK = "suite-dark";
export const DEFAULT_LIGHT = "suite-light";

export function themeById(id: string): ThemePreset {
  return THEMES.find((t) => t.id === id) ?? THEMES[0];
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
      ACCENT_PRESETS.map((accent) => [accent.id, { [variable]: accent[theme.mode] }]),
    ),
  };
}
