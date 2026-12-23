export function isEditableUserMessage(content: string) {
  const trimmed = content.trim();
  return !trimmed.startsWith("<system-reminder>") && !trimmed.startsWith("[view_image:");
}

export function sessionIdFromDeeplink(url: string, protocol: string) {
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== protocol) return null;
    if (parsed.hostname !== "session") return null;
    const id = decodeURIComponent(parsed.pathname.replace(/^\/+/, ""));
    return id || null;
  } catch {
    return null;
  }
}
