import { formatChord, getPlatform } from "@rightkit/platform-ui";

/** True when the app is running on macOS (native traffic lights + overlay title bar). */
export function isMac(): boolean {
  return getPlatform() === "macos";
}

/** True in Windows desktop builds (borderless window with custom caption buttons). */
export function isWindows(): boolean {
  return getPlatform() === "windows";
}

/** Render a canonical chord ("mod+shift+s") as "Ctrl+Shift+S" on Windows, "⌘+⇧+S" on macOS. */
export function shortcutLabel(chord: string): string {
  return shortcutTokens(chord).join("+");
}

/** Display tokens for a canonical chord, one per key (for `<kbd>` rendering). */
export function shortcutTokens(chord: string): string[] {
  const platform = getPlatform();
  return formatChord(chord, platform, platform === "macos" ? { labels: { esc: "esc" } } : undefined);
}
