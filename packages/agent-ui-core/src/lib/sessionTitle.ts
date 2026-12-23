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
