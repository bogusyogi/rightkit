import { useEffect, useMemo } from "react";
import { deriveRoleRuns } from "@rightkit/agent-ui-core/lib/runRoles";
import { annotateTurns, type ResultInfo, type TurnAnnotations } from "@rightkit/agent-ui-core/lib/turnSummary";
import type { ProtocolEvent, TranscriptTurnRollup } from "@rightkit/agent-ui-core/lib/types";

export function useTranscriptTurns(...[messages, events, density]: Parameters<typeof annotateTurns>) {
  return useMemo(() => annotateTurns(messages, events, density), [messages, events, density]);
}

export function useRoleRuns(...[events, artifacts, wording]: Parameters<typeof deriveRoleRuns>) {
  return useMemo(() => deriveRoleRuns(events, artifacts, wording), [events, artifacts, wording]);
}

/** Grows with every tool result, so a view of the changed files reloads after each one. */
export function toolResultCount(events: readonly ProtocolEvent[]): number {
  return events.filter((event) => event.$kind === "toolResultAdded").length;
}

export function latestTurnTests(turns: readonly TranscriptTurnRollup[]): TranscriptTurnRollup["tests"] | null {
  return turns.at(-1)?.tests ?? null;
}

/** The finished turn's result when it belongs under this group; nothing while the agent works. */
export function resultForGroup(turns: TurnAnnotations, groupId: string, working: boolean): ResultInfo | null {
  return !working && turns.resultGroupId === groupId ? turns.result : null;
}

export function isSessionEmpty(session: {
  messages: readonly unknown[];
  streamingText: string;
  pendingApproval: unknown;
  activeGoal: unknown;
}): boolean {
  return session.messages.length === 0 && !session.streamingText && !session.pendingApproval && !session.activeGoal;
}

/** Puts a dismissal flag back to false whenever `key` changes, e.g. on a session switch. */
export function useClearOnKeyChange(key: unknown, setFlag: (value: boolean) => void) {
  useEffect(() => {
    void key;
    setFlag(false);
  }, [key, setFlag]);
}
