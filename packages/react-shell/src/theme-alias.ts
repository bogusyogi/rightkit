// An app's own stored theme names mapped onto the shell's light, dark and system choices, the root's mode
// attributes, and a font picked by id. The names, the palette and the font stacks belong to the host.
import { applyBodyFont, resolveTheme, type ResolvedTheme, type ThemeChoice } from "./theme.js";

export interface ThemeAliases<N extends string> {
  light: N;
  dark: N;
  system: N;
}

export function createThemeAliases<N extends string>(names: ThemeAliases<N>, fallback: ThemeChoice = "dark") {
  /** A stored app name to the shell choice. Anything else, `undefined` included, is `fallback`. */
  const toShell = (stored: string | undefined): ThemeChoice =>
    stored === names.light ? "light" : stored === names.system ? "system" : fallback;
  const fromShell = (choice: ThemeChoice): N =>
    choice === "light" ? names.light : choice === "system" ? names.system : names.dark;
  /** The mode to paint for an app name or a shell name. */
  const resolve = (value: string, systemPrefersDark: boolean): ResolvedTheme =>
    resolveTheme(value === "light" || value === "system" ? value : toShell(value), systemPrefersDark);
  return { toShell, fromShell, resolve };
}

/** Writes `data-theme` and `data-theme-mode` on the root. */
export function markThemeMode(
  mode: ResolvedTheme,
  root: { dataset: Record<string, string | undefined> } = document.documentElement,
): void {
  root.dataset.theme = mode;
  root.dataset.themeMode = mode;
}

/** Applies the stack of the font with `id` as the body font; an unknown id takes the first entry. */
export function applyFontChoice(fonts: ReadonlyArray<{ id: string; stack: string }>, id: string): void {
  const font = fonts.find((f) => f.id === id) ?? fonts[0];
  applyBodyFont(font.stack);
}
