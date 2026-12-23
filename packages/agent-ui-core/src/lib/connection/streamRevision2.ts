export const STREAM_REVISION_2_ENABLED = false;

export const HISTORY_POLL_INTERVAL_MS = 1000;

export const STREAM_DEAD_BOUND_MS = 45_000;

export function shouldCatchUpOnStreamState(state: string): boolean {
  return state === "reconnecting" || state === "failed";
}

export interface NonLiveStreamBody {
  error: "session_not_live";
  sessionId: string;
  resumable: boolean;
}

export function parseNonLiveStreamBody(raw: string): NonLiveStreamBody | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const body = parsed as Record<string, unknown>;
  if (body.error !== "session_not_live") return null;
  if (typeof body.sessionId !== "string" || typeof body.resumable !== "boolean") return null;
  return { error: "session_not_live", sessionId: body.sessionId, resumable: body.resumable };
}
