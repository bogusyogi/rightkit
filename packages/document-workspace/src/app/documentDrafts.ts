import { toast } from "@rightkit/platform-ui/headless";
import { baseName } from "@rightkit/document-core/documents/types";
import { notices } from "../notices.js";

// ── Debounced writers (T2-1) ────────────────────────────────────────────────────────────────────
// writeDraft/writeFileDraft below are synchronous localStorage.setItem calls — JSON.stringify-ing the
// whole document on every keystroke is O(doc) blocking I/O per char. writeDraftDebounced/
// writeFileDraftDebounced (further down) are what onTxtChange calls instead: they coalesce rapid
// keystrokes into one write ~400ms after typing pauses (matches the useViewState house debounce),
// keyed per-path so two files being edited in quick succession never clobber each other's pending
// write. The pending-write maps live up top so clearDraft/clearFileDraft can cancel them.
//
// Data-loss guardrails:
//  - clearDraft/clearFileDraft cancel any pending write for that path before removing the key, so a
//    save/discard can never be undone by a stale debounced write landing afterward.
//  - flushDraft/flushDrafts synchronously commit a pending write immediately; callers invoke these
//    before an operation that may read the draft back or before the process may exit (save, close,
//    beforeunload/visibilitychange-hidden) so no in-flight edit is silently dropped.
const DRAFT_DEBOUNCE_MS = 400;
const untitledPending = new Map<string, { timer: ReturnType<typeof setTimeout>; text: string }>();
const fileDraftPending = new Map<
  string,
  { timer: ReturnType<typeof setTimeout>; draft: FileDraft }
>();

export const draftKey = (path: string) => `vr.draft.${path}`;

// A failed recovery write (storage full, or storage unavailable) is reported once per path until a
// later write for that path succeeds, so a long edit session does not repeat the same toast.
const draftWriteFailed = new Set<string>();
function persistDraft(path: string, write: () => void): void {
  try {
    write();
    draftWriteFailed.delete(path);
  } catch {
    if (draftWriteFailed.has(path)) return;
    draftWriteFailed.add(path);
    toast(
      notices().recoveryCopyFailed(baseName(path)),
      "error",
    );
  }
}

export function readDraft(path: string): string | null {
  return localStorage.getItem(draftKey(path));
}

export function writeDraft(path: string, text: string): void {
  persistDraft(path, () => localStorage.setItem(draftKey(path), text));
}

export function clearDraft(path: string): void {
  const pending = untitledPending.get(path);
  if (pending) {
    clearTimeout(pending.timer);
    untitledPending.delete(path);
  }
  localStorage.removeItem(draftKey(path));
}

// File-backed text draft: persists edit buffer + the disk content it was based on across sessions.
// Stored under a separate key prefix so the untitled-buffer startup restore doesn't touch them.
// On reopen: if `base` still matches disk content, the draft is applied; if the file changed on
// disk between sessions, the user chooses between the draft and the newer file.
export interface FileDraft {
  base: string;
  text: string;
}

export interface StampedFileDraft extends FileDraft {
  updatedAt: number;
}

/** Upper bound on total chars mirrored into SQLite `view_meta` so large logs stay lightweight. */
export const MAX_DURABLE_FILE_DRAFT_CHARS = 512 * 1024;

export interface FileDraftDurability {
  persist: (path: string, draft: StampedFileDraft) => void;
  clear: (path: string, clearedAt: number) => void;
}

let durableSink: FileDraftDurability | null = null;
let lastDraftStamp = 0;

function nextDraftStamp(): number {
  const now = Date.now();
  lastDraftStamp = now > lastDraftStamp ? now : lastDraftStamp + 1;
  return lastDraftStamp;
}

/** Register the host's durable SQLite draft mirror (owned by useViewState). Returns cleanup. */
export function registerFileDraftDurability(sink: FileDraftDurability): () => void {
  durableSink = sink;
  return () => {
    if (durableSink === sink) durableSink = null;
  };
}

function parseStampedDraft(raw: unknown): { base: string; text: string; updatedAt: number | null } | null {
  if (!raw || typeof raw !== "object") return null;
  const d = raw as { base?: unknown; text?: unknown; updatedAt?: unknown };
  if (typeof d.base !== "string" || typeof d.text !== "string") return null;
  const updatedAt = typeof d.updatedAt === "number" && Number.isFinite(d.updatedAt) ? d.updatedAt : null;
  return { base: d.base, text: d.text, updatedAt };
}

function readDurableFileDraft(viewMeta: unknown): { base: string; text: string; updatedAt: number | null } | null {
  if (!viewMeta || typeof viewMeta !== "object") return null;
  return parseStampedDraft((viewMeta as { fileDraft?: unknown }).fileDraft);
}

function readDraftClearedAt(viewMeta: unknown): number | null {
  if (!viewMeta || typeof viewMeta !== "object") return null;
  const v = (viewMeta as { draftClearedAt?: unknown }).draftClearedAt;
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

const fileDraftKey = (path: string) => `vr.filedraft.${path}`;

function readLocalDraftRecord(path: string): { base: string; text: string; updatedAt: number | null } | null {
  try {
    const raw = localStorage.getItem(fileDraftKey(path));
    if (!raw) return null;
    return parseStampedDraft(JSON.parse(raw));
  } catch {
    return null;
  }
}

export function readFileDraft(path: string): FileDraft | null {
  const parsed = readLocalDraftRecord(path);
  return parsed ? { base: parsed.base, text: parsed.text } : null;
}

/** Reconcile localStorage and SQLite `view_meta` copies of a file draft on open. */
export function resolveFileDraft(path: string, viewMeta?: unknown): FileDraft | null {
  const local = readLocalDraftRecord(path);
  const durable = readDurableFileDraft(viewMeta);
  const clearedAt = readDraftClearedAt(viewMeta);

  if (durable && local) {
    const durableAt = durable.updatedAt ?? 0;
    const localAt = local.updatedAt ?? 0;
    const winner = localAt > durableAt ? local : durable;
    return { base: winner.base, text: winner.text };
  }
  if (durable) {
    // WebView2 localStorage lost an unflushed write on hard stop; restore from SQLite & re-mirror.
    const stamped = { base: durable.base, text: durable.text, ...(durable.updatedAt !== null ? { updatedAt: durable.updatedAt } : {}) };
    persistDraft(path, () => localStorage.setItem(fileDraftKey(path), JSON.stringify(stamped)));
    return { base: durable.base, text: durable.text };
  }
  if (local) {
    if (clearedAt !== null && clearedAt >= (local.updatedAt ?? 0)) {
      // Draft was durably cleared in SQLite; scrub the stale unflushed localStorage entry.
      try {
        localStorage.removeItem(fileDraftKey(path));
      } catch {
        /* ignore */
      }
      return null;
    }
    return { base: local.base, text: local.text };
  }
  return null;
}

export function writeFileDraft(path: string, draft: FileDraft): void {
  const stamped: StampedFileDraft = {
    base: draft.base,
    text: draft.text,
    updatedAt: nextDraftStamp(),
  };
  persistDraft(path, () => localStorage.setItem(fileDraftKey(path), JSON.stringify(stamped)));
  if (stamped.base.length + stamped.text.length <= MAX_DURABLE_FILE_DRAFT_CHARS) {
    durableSink?.persist(path, stamped);
  }
}
export function clearFileDraft(path: string): void {
  outdatedDraftBases.delete(path);
  const pending = fileDraftPending.get(path);
  if (pending) {
    clearTimeout(pending.timer);
    fileDraftPending.delete(path);
  }
  try {
    localStorage.removeItem(fileDraftKey(path));
  } catch {
    /* ignore */
  }
  durableSink?.clear(path, nextDraftStamp());
}

export function writeDraftDebounced(path: string, text: string): void {
  const prior = untitledPending.get(path);
  if (prior) clearTimeout(prior.timer);
  const timer = setTimeout(() => {
    untitledPending.delete(path);
    writeDraft(path, text);
  }, DRAFT_DEBOUNCE_MS);
  untitledPending.set(path, { timer, text });
}

// How often each file's edits were replaced by the version on disk. A save that started before a
// reload must not write the replaced content afterwards.
const reloads = new Map<string, number>();
export function noteReload(path: string): void {
  reloads.set(path, reloadCount(path) + 1);
}
export function reloadCount(path: string): number {
  return reloads.get(path) ?? 0;
}

// The disk text an outdated draft was typed over. It stays the draft's base until the user picks a
// version, so an unanswered conflict is asked again at the next launch.
const outdatedDraftBases = new Map<string, string>();
export function keepDraftBase(path: string, base: string): void {
  outdatedDraftBases.set(path, base);
}
export function releaseDraftBase(path: string): void {
  outdatedDraftBases.delete(path);
}

export function writeFileDraftDebounced(path: string, typed: FileDraft): void {
  const draft = { base: outdatedDraftBases.get(path) ?? typed.base, text: typed.text };
  const prior = fileDraftPending.get(path);
  if (prior) clearTimeout(prior.timer);
  const timer = setTimeout(() => {
    fileDraftPending.delete(path);
    writeFileDraft(path, draft);
  }, DRAFT_DEBOUNCE_MS);
  fileDraftPending.set(path, { timer, draft });
}

/** Synchronously commit path's pending debounced write (if any) right now. Idempotent/no-op if nothing pending. */
export function flushDraft(path: string): void {
  const untitled = untitledPending.get(path);
  if (untitled) {
    clearTimeout(untitled.timer);
    untitledPending.delete(path);
    writeDraft(path, untitled.text);
  }
  const file = fileDraftPending.get(path);
  if (file) {
    clearTimeout(file.timer);
    fileDraftPending.delete(path);
    writeFileDraft(path, file.draft);
  }
}

/** Synchronously commit every pending debounced draft write. Call before the process may exit. */
export function flushDrafts(): void {
  for (const path of new Set([...untitledPending.keys(), ...fileDraftPending.keys()]))
    flushDraft(path);
}
