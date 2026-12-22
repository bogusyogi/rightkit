// Recently-opened localhost preview URLs. Kept separate from the file recents (which are
// PathBroker-token + on-disk based and don't fit URLs) and shown in the Open-URL dialog so a dev can
// re-pick a server without retyping. localStorage-backed → persists across sessions via WebView2's
// user-data folder. Best-effort: any storage failure degrades to "no history", never throws.

import { hostStorageKey } from "../host.js";

const key = (): string => hostStorageKey("recent-urls");
const MAX = 8;

export function getRecentUrls(): string[] {
  try {
    const raw = localStorage.getItem(key());
    const list = raw ? (JSON.parse(raw) as unknown) : [];
    return Array.isArray(list)
      ? list.filter((u): u is string => typeof u === "string").slice(0, MAX)
      : [];
  } catch {
    return [];
  }
}

/** Throws when storage refuses the removal, so a history purge never reports success with URLs still stored. */
export function clearRecentUrls(): void {
  localStorage.removeItem(key());
}

export function addRecentUrl(url: string): void {
  const u = url.trim();
  if (!u) return;
  try {
    const next = [u, ...getRecentUrls().filter((existing) => existing !== u)].slice(0, MAX);
    localStorage.setItem(key(), JSON.stringify(next));
  } catch {
    /* storage unavailable — recents are a convenience, not load-bearing */
  }
}
