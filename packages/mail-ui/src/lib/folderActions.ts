// Per-folder action visibility + routing. Single source of truth for "which
// Gmail actions make sense in which folder" — mirrors Gmail web's toolbar so
// the host app doesn't surface buttons that silently no-op (the 2026-07-03 bug
// class: bulk_action assumed INBOX semantics and dropped a label the thread
// didn't carry).
//
// Every toolbar / reader / more-menu that renders a button reads from here.
// If Gmail ships a new action, add it here once. If the action needs a
// folder-specific IPC (drafts.delete instead of bulk_action trash), the
// `handler` field on the action object points at the right call.

import type { Folder } from "./mail.js";

/** The verbs the host app UI exposes for thread manipulation. Each maps to
 *  exactly one BE handler. `kind: "bulk"` runs through `bulk_action`;
 *  `kind: "delete_drafts"` runs through `delete_drafts` (Gmail drafts.delete
 *  + local DRAFT label drop); `kind: "untrash"` / `kind: "unspam"` /
 *  `kind: "unsnooze"` / `kind: "unarchive"` are bulk_action variants. */
export type ThreadAction =
  | "archive"
  | "unarchive"
  | "trash"
  | "untrash"
  | "spam"
  | "unspam"
  | "snooze"
  | "unsnooze"
  | "mute"
  | "unmute"
  | "mark_read"
  | "mark_unread"
  | "star"
  | "unstar"
  | "delete_drafts"
  | "block_sender"
  | "filter_like_this"
  | "translate"
  | "summarize"
  | "important";

/** A folder, or "search": rows from anywhere but Spam and Trash. */
export type ActionScope = Folder | "search";

/** Whose actions fit the rows on screen. A label view takes the inbox actions, not those of the
 *  folder visited before it. While searching it is the query's `in:`, else the folder only when
 *  the search is narrowed to it. */
export function actionScope(folder: Folder, query: string, here: boolean, activeLabel: string | null): ActionScope {
  if (!query.trim()) return activeLabel ? "all" : folder;
  // Quoted text is searched for, not obeyed; `-in:` excludes. The last `in:` wins, as in the engine.
  const named = [...query.replace(/"[^"]*"/g, " ").matchAll(/(?:^|[\s({])in:([a-z]+)/gi)].pop()?.[1].toLowerCase();
  if (named === "trash" || named === "spam" || named === "sent" || named === "inbox") return named;
  if (named === "draft" || named === "drafts") return "drafts";
  return here && !activeLabel && !named ? folder : "search";
}

/** Which toolbar buttons to render for the thread list at the top of the
 *  inbox view, per Gmail folder. The order here is the render order. */
export function getListToolbarActions(folder: ActionScope): ThreadAction[] {
  switch (folder) {
    case "search":
      // No drafts delete: the rows are not known to be drafts.
      return ["archive", "unarchive", "trash", "mark_read", "mark_unread", "star"];
    case "drafts":
      // Gmail Drafts: only Discard. No archive, no spam, no mute — drafts
      // have no INBOX to drop and Gmail doesn't expose those verbs.
      return ["delete_drafts", "mark_unread", "snooze", "star"];
    case "sent":
      // Gmail Sent: only Delete (moves to Trash; SENT label preserved).
      // No archive, no spam, no mute.
      return ["trash", "mark_unread", "star"];
    case "trash":
      // Gmail Trash: Move to Inbox + Delete forever (disabled in MR).
      return ["untrash", "mark_unread", "star"];
    case "spam":
      // Gmail Spam: Not spam + Delete forever (disabled in MR).
      return ["unspam", "mark_unread", "star"];
    case "snoozed":
      // Gmail Snoozed: Move to Inbox only.
      return ["unsnooze", "mark_unread", "star"];
    case "allmail":
      // Gmail All Mail: no Archive (everything here is already archived),
      // no Spam. Move to Inbox is "unarchive".
      return ["unarchive", "trash", "mark_read", "mark_unread", "star"];
    case "inbox":
    case "starred":
    case "all":
    default:
      return [
        "archive",
        "spam",
        "trash",
        "mark_read",
        "mark_unread",
        "star",
        "snooze",
        "mute",
      ];
  }
}

/** Which reader-toolbar buttons to render when viewing a single open
 *  thread, per Gmail folder. */
export function getReaderActions(folder: ActionScope): ThreadAction[] {
  switch (folder) {
    case "search":
      return ["archive", "unarchive", "trash", "important"];
    case "drafts":
      return ["delete_drafts", "important"]; // + Edit draft (rendered separately as banner button)
    case "sent":
      return ["trash", "important"];
    case "trash":
      return ["untrash", "important"];
    case "spam":
      return ["unspam", "important"];
    case "snoozed":
      return ["unsnooze", "important"];
    case "allmail":
      return ["unarchive", "trash", "important"];
    case "inbox":
    case "starred":
    case "all":
    default:
      return ["archive", "spam", "trash", "mark_unread", "mute", "important"];
  }
}

/** Map an action to the BE handler it should invoke. Keeps the call sites
 *  declarative — `<button onClick={() => invokeAction("trash", refs)}>` reads
 *  like Gmail. */
export function invokeAction(
  action: ThreadAction,
  _refs: { account_id: string; thread_id: string }[],
  _opts?: { onDrafts?: () => void; onDraftsCheck?: (openLabels: string[]) => boolean }
): { kind: "bulk"; action: string } | { kind: "delete_drafts" } | { kind: "noop" } {
  switch (action) {
    case "delete_drafts":
      return { kind: "delete_drafts" };
    case "archive":
      return { kind: "bulk", action: "archive" };
    case "unarchive":
      return { kind: "bulk", action: "unarchive" };
    case "trash":
      return { kind: "bulk", action: "trash" };
    case "untrash":
      return { kind: "bulk", action: "untrash" };
    case "spam":
      return { kind: "bulk", action: "spam" };
    case "unspam":
      return { kind: "bulk", action: "unspam" };
    case "mute":
      return { kind: "bulk", action: "mute" };
    case "mark_read":
      return { kind: "bulk", action: "read" };
    case "mark_unread":
      return { kind: "bulk", action: "unread" };
    case "star":
      return { kind: "bulk", action: "star" };
    case "unstar":
      return { kind: "bulk", action: "unstar" };
    default:
      // read-toolbar verbs handled outside this helper: snooze, unsnooze,
      // block_sender, filter_like_this, translate, summarize, important,
      // edit, reply. They have their own paths and aren't routed through
      // `bulk_action`/`delete_drafts`.
      return { kind: "noop" };
  }
}

/** Whether a toolbar button destroys work and is drawn as a danger action. */
export function isDangerAction(action: ThreadAction): boolean {
  return action === "delete_drafts";
}

/** Whether a bulk action takes a thread out of the list scoped to `scope` (a Gmail label id,
 *  ALL_MAIL or SNOOZED). Every other row stays and only changes. */
export function bulkLeavesScope(action: string, scope: string): boolean {
  switch (action) {
    case "archive":
    case "mute":
      return scope === "INBOX";
    case "trash":
      return scope !== "TRASH";
    case "spam":
      return scope !== "SPAM";
    case "untrash":
      return scope === "TRASH";
    case "unspam":
      return scope === "SPAM";
    case "unstar":
      return scope === "STARRED";
    case "snooze":
      return scope !== "SNOOZED";
    case "unsnooze":
      return scope === "SNOOZED";
    default:
      return false;
  }
}

// Epoch-ms factories, evaluated at click time.
const morningIn = (days: number) => () => {
  const d = new Date();
  d.setDate(d.getDate() + days);
  d.setHours(8, 0, 0, 0);
  return d.getTime();
};
export type SnoozePreset = "hour" | "tomorrow" | "next-week";
export const SNOOZE_PRESETS: { key: string; preset: SnoozePreset; at: () => number }[] = [
  { key: "snooze-1 hour", preset: "hour", at: () => Date.now() + 3600_000 },
  { key: "snooze-tomorrow", preset: "tomorrow", at: morningIn(1) },
  { key: "snooze-next week", preset: "next-week", at: morningIn(7) },
];

/** The time of a datetime-local value, or why it cannot be used. */
export function parseSnoozeTime(value: string): { at: number } | { problem: "missing" | "invalid" | "past" } {
  if (!value) return { problem: "missing" };
  const at = new Date(value).getTime();
  if (Number.isNaN(at)) return { problem: "invalid" };
  return at <= Date.now() ? { problem: "past" } : { at };
}

/** Convenience: is a thread a draft? */
export function isDraftThread(openLabels: readonly string[]): boolean {
  return openLabels.includes("DRAFT");
}