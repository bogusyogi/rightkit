import { useSessionAttentionStore } from "../state/sessionAttentionStore.js";
import type { SessionRow } from "../lib/types.js";

/** Sessions waiting on the user, most recently updated first. */
export function useWaitingSessionIds(sessions: readonly SessionRow[]): string[] {
  const bySessionId = useSessionAttentionStore((store) => store.bySessionId);
  const updatedAt = new Map(sessions.map((session) => [session.id, Date.parse(session.updatedAt)]));
  const waitingIds = new Set<string>();
  const decidedByEngine = new Set<string>();
  for (const session of sessions) {
    const chat = session.chatState;
    if (!chat) continue;
    decidedByEngine.add(session.id);
    if (chat.state === "needs_approval" || chat.state === "asked_question") {
      waitingIds.add(session.id);
    }
  }
  for (const [id, state] of Object.entries(bySessionId)) {
    if (state === "needs-input" && !decidedByEngine.has(id)) waitingIds.add(id);
  }
  return [...waitingIds]
    .map((id) => ({ id, at: updatedAt.get(id) ?? Number.POSITIVE_INFINITY }))
    .sort((a, b) => b.at - a.at)
    .map((entry) => entry.id);
}
