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

/** Splits incoming deeplinks into recipe links and the last session id they name. */
export function splitDeeplinkUrls(urls: string[], recipePrefix: string, sessionProtocol: string) {
  const recipeUrls = urls.filter((url) => url.startsWith(recipePrefix));
  const sessionIds = urls
    .map((url) => sessionIdFromDeeplink(url, sessionProtocol))
    .filter((id): id is string => Boolean(id));
  return { recipeUrls, sessionId: sessionIds.at(-1) ?? null };
}
