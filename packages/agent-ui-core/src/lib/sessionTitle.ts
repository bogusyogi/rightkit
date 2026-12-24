const PLACEHOLDER_TITLES = new Set(["", "cli session", "new session", "default session", "untitled session"]);

export function isPlaceholderSessionTitle(title: string | null | undefined): boolean {
  return PLACEHOLDER_TITLES.has((title ?? "").trim().toLowerCase());
}

export function sessionDisplayTitle(session: { title?: string | null; preview?: string | null }): string {
  const title = (session.title ?? "").trim();
  if (!isPlaceholderSessionTitle(title)) return title;
  const preview = (session.preview ?? "").trim();
  if (preview) return preview;
  return title || "Untitled session";
}

/** The delete-confirmation target for a session id: its display title, or `fallbackTitle` when the row is gone. */
export function pendingDeleteTarget(
  rows: readonly { id: string; title?: string | null; preview?: string | null }[],
  id: string,
  fallbackTitle: string,
): { id: string; title: string } {
  const row = rows.find((session) => session.id === id);
  return { id, title: row ? sessionDisplayTitle(row) : fallbackTitle };
}

/** Return the rows with the matching session's title replaced; other rows are returned unchanged. */
export function withSessionTitle<T extends { id: string; title?: string | null }>(
  rows: readonly T[],
  sessionId: string,
  title: string,
): T[] {
  return rows.map((row) => (row.id === sessionId ? { ...row, title } : row));
}

/** A session cannot be renamed to a blank title. */
export function isSessionTitleAccepted(title: string): boolean {
  return title.trim().length > 0;
}
