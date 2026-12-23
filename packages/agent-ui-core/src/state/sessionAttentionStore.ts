import { create } from "zustand";
import { writeStored } from "../lib/failures.js";

import type { AwaySummary, SessionRow } from "../lib/types.js";

export type SessionAttentionState =
  | "background"
  | "draft"
  | "failed"
  | "idle"
  | "needs-input"
  | "running"
  | "unread";

const STORAGE_KEY = "cr.session-attention.v1";
const MAX_UNREAD = 2_000;

interface PersistedAttention {
  unreadSessionIds: string[];
}

function readPersistedUnread(): Set<string> {
  if (typeof localStorage === "undefined") return new Set();
  try {
    const parsed = JSON.parse(
      localStorage.getItem(STORAGE_KEY) ?? "null",
    ) as Partial<PersistedAttention> | null;
    if (!parsed || !Array.isArray(parsed.unreadSessionIds)) return new Set();
    return new Set(
      parsed.unreadSessionIds
        .filter((id): id is string => typeof id === "string" && id.length > 0)
        .slice(-MAX_UNREAD),
    );
  } catch {
    return new Set();
  }
}

function persistUnread(ids: ReadonlySet<string>): void {
  if (typeof localStorage === "undefined") return;
  writeStored(STORAGE_KEY, JSON.stringify({ unreadSessionIds: [...ids].slice(-MAX_UNREAD) }));
}

function statusFromRow(status?: string | null): SessionAttentionState {
  const value = (status ?? "").trim().toLowerCase().replaceAll("_", "-");
  if (value.includes("fail") || value.includes("error")) return "failed";
  if (value.includes("needs-input") || value.includes("attention") || value === "blocked")
    return "needs-input";
  if (value === "running" || value === "working" || value === "in-progress" || value === "active")
    return "running";
  if (value === "background" || value === "delegating") return "background";
  return "idle";
}

export function attentionStateForSession(
  sessionId: string | null | undefined,
  rowStatus: string | null | undefined,
  overrides: Readonly<Record<string, SessionAttentionState>> = {},
): SessionAttentionState {
  if (!sessionId) return "draft";
  return overrides[sessionId] ?? statusFromRow(rowStatus);
}

export function isActionableAttention(state: SessionAttentionState): boolean {
  return state === "failed" || state === "needs-input";
}

export type NeedsInputReason = "approval" | "question";

export interface SessionAttentionStoreState {
  bySessionId: Record<string, SessionAttentionState>;
  needsInputReasonBySessionId: Record<string, NeedsInputReason>;
  awaySummaryBySessionId: Record<string, AwaySummary>;
  focusedSessionId: string | null;
  setFocusedSession: (sessionId: string | null) => void;
  syncSessions: (sessions: readonly SessionRow[]) => void;
  setSessionState: (sessionId: string, state: SessionAttentionState) => void;
  markRunning: (sessionId: string) => void;
  markNeedsInput: (sessionId: string, reason?: NeedsInputReason) => void;
  markFailed: (sessionId: string) => void;
  markBackground: (sessionId: string) => void;
  markFinished: (sessionId: string, focusedSessionId?: string | null) => void;
  setAwaySummary: (sessionId: string, summary: AwaySummary | null) => void;
  clearAwaySummary: (sessionId: string) => void;
  markUnread: (sessionId: string) => void;
  markRead: (sessionId: string) => void;
  forgetSession: (sessionId: string) => void;
  reset: () => void;
}

const initialUnread = readPersistedUnread();
const initialBySessionId: Record<string, SessionAttentionState> = Object.fromEntries(
  [...initialUnread].map((id) => [id, "unread"]),
);

export const useSessionAttentionStore = create<SessionAttentionStoreState>((set, get) => ({
  bySessionId: initialBySessionId,
  needsInputReasonBySessionId: {},
  awaySummaryBySessionId: {},
  focusedSessionId: null,

  setFocusedSession(sessionId) {
    set({ focusedSessionId: sessionId });
    if (sessionId) get().markRead(sessionId);
  },

  syncSessions(sessions) {
    const current = get().bySessionId;
    const next = { ...current };
    for (const session of sessions) {
      if (current[session.id] === "unread") continue;
      if (current[session.id] === "needs-input") continue;
      next[session.id] = statusFromRow(session.status);
    }
    set({ bySessionId: next });
  },

  setSessionState(sessionId, state) {
    if (!sessionId) return;
    set((current) => {
      const reasons = { ...current.needsInputReasonBySessionId };
      if (state !== "needs-input") delete reasons[sessionId];
      return {
        bySessionId: { ...current.bySessionId, [sessionId]: state },
        needsInputReasonBySessionId: reasons,
      };
    });
  },

  markRunning(sessionId) {
    get().setSessionState(sessionId, "running");
  },

  markNeedsInput(sessionId, reason) {
    get().setSessionState(sessionId, "needs-input");
    if (!sessionId || !reason) return;
    set((current) => ({
      needsInputReasonBySessionId: { ...current.needsInputReasonBySessionId, [sessionId]: reason },
    }));
  },

  markFailed(sessionId) {
    get().setSessionState(sessionId, "failed");
  },

  markBackground(sessionId) {
    get().setSessionState(sessionId, "background");
  },

  markFinished(sessionId, focusedSessionId = get().focusedSessionId) {
    if (!sessionId) return;
    if (focusedSessionId === sessionId) {
      get().markRead(sessionId);
      return;
    }
    get().markUnread(sessionId);
  },

  setAwaySummary(sessionId, summary) {
    if (!sessionId) return;
    set((current) => {
      const next = { ...current.awaySummaryBySessionId };
      if (summary) next[sessionId] = summary;
      else delete next[sessionId];
      return { awaySummaryBySessionId: next };
    });
  },

  clearAwaySummary(sessionId) {
    get().setAwaySummary(sessionId, null);
  },

  markUnread(sessionId) {
    if (!sessionId) return;
    set((current) => {
      const next = { ...current.bySessionId, [sessionId]: "unread" as const };
      const unread = new Set(
        Object.entries(next)
          .filter(([, state]) => state === "unread")
          .map(([id]) => id),
      );
      persistUnread(unread);
      const { [sessionId]: _reason, ...reasons } = current.needsInputReasonBySessionId;
      return { bySessionId: next, needsInputReasonBySessionId: reasons };
    });
  },

  markRead(sessionId) {
    if (!sessionId) return;
    set((current) => {
      const previous = current.bySessionId[sessionId];
      const next = { ...current.bySessionId };
      if (previous === "unread") next[sessionId] = "idle";
      const unread = new Set(
        Object.entries(next)
          .filter(([, state]) => state === "unread")
          .map(([id]) => id),
      );
      persistUnread(unread);
      return { bySessionId: next };
    });
  },

  forgetSession(sessionId) {
    if (!sessionId) return;
    set((current) => {
      const { [sessionId]: _removed, ...next } = current.bySessionId;
      const { [sessionId]: _reasonRemoved, ...needsInputReasonBySessionId } =
        current.needsInputReasonBySessionId;
      const { [sessionId]: _summaryRemoved, ...awaySummaryBySessionId } =
        current.awaySummaryBySessionId;
      const unread = new Set(
        Object.entries(next)
          .filter(([, state]) => state === "unread")
          .map(([id]) => id),
      );
      persistUnread(unread);
      return { awaySummaryBySessionId, bySessionId: next, needsInputReasonBySessionId };
    });
  },

  reset() {
    persistUnread(new Set());
    set({
      awaySummaryBySessionId: {},
      bySessionId: {},
      needsInputReasonBySessionId: {},
      focusedSessionId: null,
    });
  },
}));

export const sessionAttentionStore = useSessionAttentionStore;
export { statusFromRow };

/** An approval request means the session waits for the user. */
export function noteApprovalEvent(event: { $kind: string; sessionId: string }): void {
  if (event.$kind === "toolApprovalRequested") {
    useSessionAttentionStore.getState().markNeedsInput(event.sessionId, "approval");
  }
}

/** Marks the event's session, or the selected one when the event names none, as running or finished. */
export function noteSessionWorking(
  working: boolean,
  eventSessionId: string | undefined,
  selectedSessionId: string | null,
): void {
  const sessionId = eventSessionId ?? selectedSessionId;
  if (!sessionId) return;
  const attention = useSessionAttentionStore.getState();
  if (working) attention.markRunning(sessionId);
  else attention.markFinished(sessionId, selectedSessionId);
}
