import type { FileEntry } from "../../state/library.js";
import { isMac } from "@rightkit/document-core/platform";

/** Rows the Recent list shows at most. */
const RECENT_LIMIT = 8;

/** The recent rows to list, or null when the list is not shown (no entries, or no way to open them). */
export function recentRowsFor(
  recents: FileEntry[] | undefined,
  canOpen: boolean,
): FileEntry[] | null {
  return recents && recents.length > 0 && canOpen ? recents.slice(0, RECENT_LIMIT) : null;
}

/** Rows the collapsed sidebar's Recent menu shows at most. */
const RECENT_MENU_LIMIT = 12;

/** The recent entries that menu lists. */
export function recentMenuRows(recents: FileEntry[]): FileEntry[] {
  return recents.slice(0, RECENT_MENU_LIMIT);
}

/** What the document plane shows: the open document, the restore indicator (session restore has made
 *  tabs but none is active yet), or the start page. */
export function contentPlaneState(
  active: unknown,
  restoringSession: boolean,
  openDocs: readonly unknown[],
): "document" | "restoring" | "start" {
  if (active) return "document";
  return restoringSession && openDocs.length > 0 ? "restoring" : "start";
}

// aria-keyshortcuts wants UI Events key names — "Ctrl" isn't one, and the actual modifier on
// macOS is Meta (the same mapping shortcutLabel renders as ⌘).
// Hints are authored in Windows vocabulary ("Ctrl+Shift+V"); convert to a canonical chord.
export function shortcutChord(hint: string): string {
  return hint.toLowerCase().replace(/\bctrl\b/g, "mod");
}

export function keyShortcutsAttr(hint: string): string {
  return hint
    .split("+")
    .map((part) => {
      const key = part.trim();
      if (key === "Ctrl" || key === "Control") return isMac() ? "Meta" : "Control";
      return key;
    })
    .join("+");
}

/** Recents row time: the owner's relative text for the first week, then a short date. Returns the
 *  time to show and which form it takes, for the app to word. */
export function recentTimeBasis(
  openedAt: number | undefined,
  now: number = Date.now(),
): { kind: "date" | "relative"; at: number } | null {
  if (!openedAt) return null;
  return { kind: now - openedAt >= 7 * 86_400_000 ? "date" : "relative", at: openedAt };
}
