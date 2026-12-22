// App-level actions that need no component state: undo, mailto links, a saved view, and the
// start-up wiring of the store.
import { useAppStore } from "../store/index.js";
import type { AppState } from "../store/types.js";
import { bulkAction, relabel } from "../lib/ipc.js";
import { onPreferenceWriteError } from "../lib/preferences.js";
import { trace } from "../lib/telemetry.js";

/** Reverse the action the undo toast is offering, then reload. */
export async function undoLastAction(): Promise<void> {
  const { undo, clearUndo, setErr, refresh, setReloadKey } = useAppStore.getState();
  if (!undo?.action) return; // a plain notice, with nothing to reverse
  const u = undo;
  clearUndo();
  try {
    // A label added by a drop is undone by removing it; the backend has no bulk action for that.
    if (u.action.startsWith("unlabel:")) await relabel(u.refs, [], [u.action.slice("unlabel:".length)]);
    else await bulkAction(u.refs, u.action);
  } catch (e) {
    setErr(String(e));
  }
  await refresh();
  setReloadKey((k) => k + 1);
  useAppStore.getState().setSearchRun((n) => n + 1);
}

/** The recipient, subject and body of a mailto: URL. Throws on a malformed percent escape. */
export function parseMailto(url: string): { to: string; subject: string; body: string } {
  const m = url.replace(/^mailto:/i, "");
  const [addrPart, queryPart] = m.split("?");
  const to = decodeURIComponent(addrPart || "");
  const params = new URLSearchParams(queryPart || "");
  return { to, subject: params.get("subject") || "", body: params.get("body") || "" };
}

/** Open compose from a mailto: URL; one that cannot be read opens an empty message. */
export function openMailto(url: string): void {
  const { openComposeTo, openCompose } = useAppStore.getState();
  try {
    const { to, subject, body } = parseMailto(url);
    openComposeTo(to, subject, body);
  } catch {
    openCompose();
  }
}

/** Apply a saved or preset view by driving the search query. */
export function applyMailView(query: string): void {
  const { setView, setActiveLabel, setOpenThread, setQuery } = useAppStore.getState();
  setView("inbox");
  setActiveLabel(null);
  setOpenThread(null);
  useAppStore.getState().setSearchHere(false);
  setQuery(query);
}

/** A preference the host refused has already been taken back; say so where errors are shown. */
export function showPreferenceWriteErrors(): () => void {
  return onPreferenceWriteError((message) => useAppStore.getState().setErr(message));
}

// Sampled by field name, never by value. Typed against AppState, so a renamed store field fails the
// build instead of dropping out of the trace.
const TRACED: readonly (keyof AppState)[] = [
  "folder",
  "view",
  "openThread",
  "openReply",
  "openCompose",
  "unreadOnly",
  "sortMode",
  "selected",
  "labelPickerOpen",
  "movePickerOpen",
  "showImages",
  "moreOpenIdx",
  "activeAccount",
  "readingPane",
];

/** Only the kind of a value ("on", "number", "null", ...), never the value. */
function kindOf(value: unknown): string {
  if (typeof value === "boolean") return value ? "on" : "off";
  if (typeof value === "number") return "number";
  if (typeof value === "string") return "string";
  if (value === null || value === undefined) return "null";
  return Array.isArray(value) ? "array" : "object";
}

/** Trace store changes, so a freeze can be reconstructed. Call once, after the host is configured. */
export function startMailStoreTrace(): () => void {
  const snap = useAppStore.getState();
  const last: Record<string, unknown> = Object.fromEntries(TRACED.map((k) => [k, snap[k]]));
  return useAppStore.subscribe((state) => {
    for (const k of TRACED) {
      const next: unknown = state[k];
      if (last[k] !== next) {
        trace("store", `store.${k}`, { kind: kindOf(next) });
        last[k] = next;
      }
    }
  });
}
