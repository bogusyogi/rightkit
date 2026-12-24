import type { SessionRow } from "./types.js";
import { displayPath, foldWindowsPathCase, projectName } from "./utils.js";

export interface SessionGroup {
  key: string;
  name: string;
  path: string;
  rows: Array<{ session: SessionRow; nested: boolean }>;
}

export function isPinnedSession(row: SessionRow): boolean {
  const tags = row.tags ?? [];
  if (tags.includes("pinned") || tags.includes("pin")) return true;
  const title = row.title?.toLowerCase() ?? "";
  return title.startsWith("📌") || title.startsWith("[pin]");
}

function parentOf(row: SessionRow): string | null {
  return row.forkedFromSessionId || row.parentSessionId || null;
}

export function groupSessionsByFolder(
  sessions: readonly SessionRow[],
  noFolderLabel = "Ungrouped",
): SessionGroup[] {
  const stamp = (row: SessionRow) => Date.parse(row.updatedAt || row.createdAt || "") || 0;
  const newestFirst = [...sessions].sort(
    (a, b) => Number(isPinnedSession(b)) - Number(isPinnedSession(a)) || stamp(b) - stamp(a),
  );
  const byId = new Map(newestFirst.map((row) => [row.id, row]));
  const children = new Map<string, SessionRow[]>();
  for (const row of newestFirst) {
    const parent = parentOf(row);
    if (parent && parent !== row.id && byId.has(parent)) {
      children.set(parent, [...(children.get(parent) ?? []), row]);
    }
  }
  const groups = new Map<string, SessionGroup>();
  const placed = new Set<string>();
  const place = (group: SessionGroup, session: SessionRow, nested: boolean) => {
    if (placed.has(session.id)) return;
    placed.add(session.id);
    group.rows.push({ session, nested });
    for (const child of children.get(session.id) ?? []) place(group, child, true);
  };
  const add = (row: SessionRow) => {
    const path = displayPath(row.workspaceRoot);
    const key = foldWindowsPathCase(path);
    let group = groups.get(key);
    if (!group) {
      group = { key, name: projectName(path) || noFolderLabel, path, rows: [] };
      groups.set(key, group);
    }
    place(group, row, false);
  };
  for (const row of newestFirst) {
    if (!byId.has(parentOf(row) ?? "")) add(row);
  }
  for (const row of newestFirst) if (!placed.has(row.id)) add(row);
  return [...groups.values()];
}

/** The open session needs the user and has an approval pending. */
export function isWaitingOnApproval(sessions: SessionRow[], openSessionId: string | null | undefined): boolean {
  const chat = sessions.find((session) => session.id === openSessionId)?.chatState;
  return Boolean(chat?.needsYou && chat.pendingApprovals > 0);
}

/** What the approval queue needs to know about the engine's wait on the open session. */
export function engineApprovalWait(sessions: SessionRow[], openSessionId: string | null | undefined) {
  return {
    engineWaitingOnApproval: isWaitingOnApproval(sessions, openSessionId),
    engineWaitingSince: sessions.find((session) => session.id === openSessionId)?.chatState?.since ?? null,
  };
}
