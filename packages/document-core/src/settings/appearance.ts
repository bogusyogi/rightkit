// The host's themes, accent choices and fonts. This package carries only a neutral set, so that an
// unconfigured host still renders. Read through the getters where a value is used, never at module load.
import type { BundledFont, FontSize } from "./fonts.js";
import type { AccentPreset, ThemeMode, ThemePreset } from "./themes.js";

export interface DocumentAppearance {
  themes: ThemePreset[];
  accents: AccentPreset[];
  fonts: BundledFont[];
  fontSizes: readonly FontSize[];
  /** Ids in `themes`: what "auto" resolves to; the light one also replaces an unknown stored id. */
  defaultDark: string;
  defaultLight: string;
}

const NEUTRAL: DocumentAppearance = {
  themes: [
    {
      id: "suite-light",
      name: "Light",
      mode: "light",
      tokens: {
        ink: "#FFFFFF",
        panel: "#FFFFFF",
        panel2: "#F2F2F2",
        paper: "#222222",
        muted: "#555555",
        muted2: "#555555",
        line: "#DDDDDD",
        primary: "#444444",
        primaryHi: "#222222",
        secondary: "#444444",
        chrome: "#F2F2F2",
        chrome2: "#FFFFFF",
        chromePaper: "#222222",
        chromeMuted: "#555555",
        chromeMuted2: "#555555",
        chromeLine: "#CCCCCC",
        chromeHover: "#E5E5E5",
        danger: "#A33333",
        dangerHi: "#882222",
      },
    },
    {
      id: "suite-dark",
      name: "Dark",
      mode: "dark",
      tokens: {
        ink: "#181818",
        panel: "#1F1F1F",
        panel2: "#262626",
        paper: "#F2F2F2",
        muted: "#CCCCCC",
        muted2: "#BBBBBB",
        line: "#333333",
        primary: "#CCCCCC",
        primaryHi: "#EEEEEE",
        secondary: "#CCCCCC",
        chrome: "#1F1F1F",
        chrome2: "#181818",
        chromePaper: "#F2F2F2",
        chromeMuted: "#CCCCCC",
        chromeMuted2: "#BBBBBB",
        chromeLine: "#3A3A3A",
        chromeHover: "#2C2C2C",
        danger: "#FFB3B3",
        dangerHi: "#FFCCCC",
      },
    },
  ],
  accents: [{ id: "grey", name: "Grey", dark: "#CCCCCC", light: "#444444" }],
  fonts: [
    { id: "system-sans", name: "Sans", stack: "system-ui, sans-serif", kind: "sans" },
    { id: "system-serif", name: "Serif", stack: "ui-serif, serif", kind: "serif" },
    { id: "system-mono", name: "Mono", stack: "ui-monospace, monospace", kind: "mono" },
  ],
  fontSizes: [
    { id: "s", label: "S", px: 14 },
    { id: "m", label: "M", px: 16 },
    { id: "l", label: "L", px: 18 },
    { id: "xl", label: "XL", px: 20 },
  ],
  defaultDark: "suite-dark",
  defaultLight: "suite-light",
};

let current: DocumentAppearance = NEUTRAL;

/** Set the host's appearance once at startup, before the first render. */
export function configureDocumentAppearance(appearance: DocumentAppearance): void {
  for (const id of [appearance.defaultDark, appearance.defaultLight]) {
    if (!appearance.themes.some((theme) => theme.id === id)) {
      throw new Error(`configureDocumentAppearance: no theme ${JSON.stringify(id)}`);
    }
  }
  current = appearance;
}

export function documentThemes(): ThemePreset[] {
  return current.themes;
}

export function accentPresets(): AccentPreset[] {
  return current.accents;
}

export function bundledFonts(): BundledFont[] {
  return current.fonts;
}

export function fontSizes(): readonly FontSize[] {
  return current.fontSizes;
}

export function defaultThemeId(mode: ThemeMode): string {
  return mode === "dark" ? current.defaultDark : current.defaultLight;
}
