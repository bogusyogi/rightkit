// Pinned open tabs: the set of document paths the user pinned in the tab menu. Kept in one small
// module store (read through useSyncExternalStore) so the tab strip and the document lifecycle read the
// same list without prop threading. Persisted to localStorage so pinned tabs come back after a restart,
// alongside the rest of the saved session.
import { useSyncExternalStore } from "react";

const STORAGE_KEY = "vr.tabs.pinned";
/** Upper bound on stored pins, so a corrupted or hostile storage value cannot grow without limit. */
export const TAB_PIN_LIMIT = 64;
const MAX_PINS = TAB_PIN_LIMIT;
/** Longest path accepted from storage; longer values are treated as corrupt and dropped. */
const MAX_PATH_LENGTH = 4096;

function readStored(): readonly string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    const paths = parsed.filter(
      (value): value is string =>
        typeof value === "string" && value.length > 0 && value.length <= MAX_PATH_LENGTH,
    );
    return [...new Set(paths)].slice(0, MAX_PINS);
  } catch {
    // Unreadable storage means no saved pins; the session restore reports its own failures.
    return [];
  }
}

let pinnedList: readonly string[] = readStored();
const listeners = new Set<() => void>();

function commit(next: readonly string[]): void {
  pinnedList = next;
  localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Current pinned paths in the order they were pinned. Read-only snapshot. */
export function getTabPins(): readonly string[] {
  return pinnedList;
}

/** Pin or unpin one document path. Pinning beyond MAX_PINS is refused by the caller's `false` result. */
export function setTabPinned(path: string, pinned: boolean): boolean {
  const has = pinnedList.includes(path);
  if (has === pinned) return true;
  if (pinned) {
    if (pinnedList.length >= MAX_PINS) return false;
    commit([...pinnedList, path]);
  } else {
    commit(pinnedList.filter((p) => p !== path));
  }
  return true;
}

/** Live pinned-path list for components; re-renders only when the list changes. */
export function useTabPins(): readonly string[] {
  return useSyncExternalStore(subscribe, getTabPins, getTabPins);
}
