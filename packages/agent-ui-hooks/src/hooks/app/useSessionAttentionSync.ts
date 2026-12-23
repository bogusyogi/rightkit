import { useEffect, useRef } from "react";
import { markSessionSeen } from "@rightkit/agent-ui-core/lib/daemon";
import { reportFailure } from "@rightkit/agent-ui-core/lib/failures";
import { DaemonApiError } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";
import type { AwaySummary, DaemonConfig, SessionRow } from "@rightkit/agent-ui-core/lib/types";
import { useSessionAttentionStore } from "@rightkit/agent-ui-core/state/sessionAttentionStore";

/** Keeps the attention store and the engine's seen state in step with the session list and the open session. */
export function useSessionAttentionSync({
  config,
  sessions,
  selectedId,
  awaySummary,
}: {
  config: DaemonConfig | null;
  sessions: SessionRow[];
  /** Id of the session that is open, null when none is. */
  selectedId: string | null;
  awaySummary: AwaySummary | null;
}) {
  const syncAttentionSessions = useSessionAttentionStore((state) => state.syncSessions);
  const setFocusedAttentionSession = useSessionAttentionStore((state) => state.setFocusedSession);
  useEffect(() => {
    syncAttentionSessions(sessions);
  }, [sessions, syncAttentionSessions]);
  useEffect(() => {
    setFocusedAttentionSession(selectedId);
  }, [selectedId, setFocusedAttentionSession]);
  const selectedUnreadOnEngine =
    sessions.find((session) => session.id === selectedId)?.chatState?.state === "finished_unread";
  const seenSessionRef = useRef<string | null>(null);
  useEffect(() => {
    if (!config || !selectedId) return;
    if (seenSessionRef.current === selectedId && !selectedUnreadOnEngine) return;
    seenSessionRef.current = selectedId;
    void markSessionSeen(config, selectedId).catch((error: unknown) => {
      if (error instanceof DaemonApiError && error.status === 404) return;
      reportFailure("mark_session_seen");
    });
  }, [config, selectedId, selectedUnreadOnEngine]);

  const attentionSessionRef = useRef<string | null>(null);
  useEffect(() => {
    const attention = useSessionAttentionStore.getState();
    if (selectedId !== attentionSessionRef.current) {
      if (selectedId) attention.clearAwaySummary(selectedId);
      attentionSessionRef.current = selectedId;
    }
    if (selectedId) {
      if (awaySummary) attention.setAwaySummary(selectedId, awaySummary);
      else attention.clearAwaySummary(selectedId);
    }
  }, [awaySummary, selectedId]);
}
