import { useEffect, useMemo, useState } from "react";
import { deriveRoleRuns } from "@rightkit/agent-ui-core/lib/runRoles";
import type { TranscriptGroup } from "@rightkit/agent-ui-core/lib/transcriptGroups";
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

/** Whether this turn is the one still being written, and which of its messages may be edited. */
export function turnGroupState(
  turns: Pick<TurnAnnotations, "lastGroupId">,
  group: TranscriptGroup,
  session: { working: boolean; canEdit: boolean },
) {
  return {
    working: session.working && turns.lastGroupId === group.id,
    editableMessageId: group.kind === "human" && session.canEdit ? group.message.id : null,
  };
}

/** Only the latest run can still be going. */
export function isRunWorking(run: { latest: boolean }, working: boolean): boolean {
  return run.latest && working;
}

/** A verdict offers review and delivery only while no result card under it already does. */
export function verdictLinksShown(turns: Pick<TurnAnnotations, "result">): boolean {
  return !turns.result;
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

/**
 * Whether the away summary is on screen: it shows while there is one, or one can be asked for, until dismissed.
 * A dismissal lasts until the session changes or the summary is asked for again.
 */
export function useAwaySummaryDismissal(sessionId: unknown, hasSummary: boolean) {
  const [dismissed, setDismissed] = useState(false);
  useClearOnKeyChange(sessionId, setDismissed);
  return {
    shown: !dismissed && hasSummary,
    dismiss: () => setDismissed(true),
    refresh: (request: () => void) => {
      setDismissed(false);
      request();
    },
  };
}
