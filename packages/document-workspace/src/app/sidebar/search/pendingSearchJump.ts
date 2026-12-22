// One pending "open this file at this line" request from folder search. A single slot: a new
// request replaces an unconsumed one. An editor takes the request once, when it has a view for
// the path, either on mount or when the request arrives while it is already open. Markdown, HTML
// and MDX results also need Source shown first; `view: "source"` asks the app to switch.

import { normalizeDropPath } from "@rightkit/document-core/app/dropCoordination";
import type { FolderSearchOptions } from "./folderSearchModel.js";

export interface PendingSearchJump {
  /** Display path of the file, exactly as the search reported it. */
  path: string;
  /** 1-based line to show. */
  line: number;
  /** The search text that produced the match, for opening find with it. */
  query: string;
  options: FolderSearchOptions;
  /** "source": switch the document to Source before the jump. "keep": leave the view alone. */
  view: "source" | "keep";
  /** Set once the app has switched the view, so the switch happens once. */
  sourceRequested: boolean;
}

let pending: PendingSearchJump | null = null;
const listeners = new Set<() => void>();

/**
 * Same file? Paths compare after the shared normaliser (backslashes to slashes, lowercase for
 * Windows drive and UNC paths), so a search result and an open tab that spell one path two ways
 * still match.
 */
export function sameDisplayPath(a: string, b: string): boolean {
  return normalizeDropPath(a) === normalizeDropPath(b);
}

/** Queue a jump and tell every subscribed editor and the view switch to check for it. */
export function setPendingSearchJump(jump: Omit<PendingSearchJump, "sourceRequested">): void {
  pending = { ...jump, sourceRequested: false };
  for (const listener of [...listeners]) listener();
}

/** Take the pending jump if it is for `path`. Taking clears it, so it is consumed once. */
export function takePendingSearchJump(path: string): PendingSearchJump | null {
  if (pending === null || !sameDisplayPath(pending.path, path)) return null;
  const jump = pending;
  pending = null;
  return jump;
}

/** Peek without consuming. Used by the view switch, which must not take the jump. */
export function peekPendingSearchJump(): PendingSearchJump | null {
  return pending;
}

/** Record that the app has switched to Source for the pending jump. */
export function markPendingSearchJumpSourceRequested(): void {
  if (pending) pending = { ...pending, sourceRequested: true };
}

/** Be told when a jump is queued. Returns the unsubscribe function. */
export function subscribePendingSearchJump(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
