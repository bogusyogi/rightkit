import { useCallback, useEffect, useRef, useState } from "react";
import { getSessionPending, resolveToolApproval, stageDiffHunk } from "@rightkit/agent-ui-core/lib/daemon";
import { DaemonApiError } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";
import {
  buildStageDiffHunkPayload,
  type DiffHunk,
  type DiffHunkDecision,
} from "../components/workbench/diffModel.js";
import type {
  ApprovalCardDetails,
  ApprovalEffects,
  ApprovalRememberScope,
  DaemonConfig,
  MiddlewareDecisionEvidence,
  ProtocolEvent,
} from "@rightkit/agent-ui-core/lib/types";

export interface PendingApproval {
  id: string;
  name: string;
  detail: string;
  policySource?: string;
  riskLabel?: string;
  middlewareDecisions: MiddlewareDecisionEvidence[];
  effects?: ApprovalEffects;
  details?: ApprovalCardDetails | null;
}

interface UseApprovalsOptions {
  config: DaemonConfig | null;
  sessionId: string | null;
  engineWaitingOnApproval?: boolean;
  engineWaitingSince?: string | null;
  formatError: (error: unknown, fallback: string) => string;
  onStatus: (status: string) => void;
  onWorking: (working: boolean) => void;
}

export function useApprovals({
  config,
  sessionId,
  engineWaitingOnApproval = false,
  engineWaitingSince = null,
  formatError,
  onStatus,
  onWorking,
}: UseApprovalsOptions) {
  const [pendingApproval, setPendingApproval] = useState<PendingApproval | null>(null);

  const pendingIdRef = useRef<string | null>(null);
  pendingIdRef.current = pendingApproval?.id ?? null;

  const resetApproval = useCallback(() => {
    setPendingApproval(null);
  }, []);

  const fetchedWaitRef = useRef<string | null>(null);
  const fetchedSessionRef = useRef(sessionId);
  useEffect(() => {
    if (fetchedSessionRef.current === sessionId) return;
    fetchedSessionRef.current = sessionId;
    fetchedWaitRef.current = null;
  }, [sessionId]);
  useEffect(() => {
    if (!config || !sessionId || !engineWaitingOnApproval || pendingApproval) return;
    const key = `${sessionId}:${engineWaitingSince ?? ""}`;
    if (fetchedWaitRef.current === key) return;
    fetchedWaitRef.current = key;
    let cancelled = false;
    let settled = false;
    void getSessionPending(config, sessionId)
      .then((pending) => {
        settled = true;
        const first = pending.approvals[0];
        if (cancelled || !first) return;
        setPendingApproval(
          (current) =>
            current ?? {
              id: first.toolCallId,
              name: first.toolName,
              detail: first.proposedChange ?? JSON.stringify(first.arguments ?? {}),
              policySource: first.policySource ?? undefined,
              riskLabel: first.reason ?? undefined,
              middlewareDecisions: [],
              effects: first.effects ?? undefined,
            },
        );
      })
      .catch(() => {
        settled = true;
      });
    return () => {
      cancelled = true;
      if (!settled) fetchedWaitRef.current = null;
    };
  }, [config, sessionId, engineWaitingOnApproval, engineWaitingSince, pendingApproval]);

  const applyApprovalEvent = useCallback(
    (event: ProtocolEvent) => {
      if (event.$kind === "toolApprovalResolved") {
        if (event.reason !== "cancelled" || pendingIdRef.current !== event.toolCallId) return;
        pendingIdRef.current = null;
        setPendingApproval((current) => (current?.id === event.toolCallId ? null : current));
        onStatus("The approval request was withdrawn");
        return;
      }
      if (event.$kind !== "toolApprovalRequested") return;
      pendingIdRef.current = event.call.id;
      setPendingApproval({
        id: event.call.id,
        name: event.call.name,
        detail: event.proposedChange ?? event.call.argumentsJson,
        policySource: event.policySource,
        riskLabel: event.riskLabel,
        middlewareDecisions: event.middlewareDecisions,
        effects: event.effects,
        details: event.details,
      });
      onStatus(`Approval needed: ${event.call.name}`);
      onWorking(false);
    },
    [onStatus, onWorking],
  );

  const decideApproval = useCallback(
    async (approved: boolean, remember?: ApprovalRememberScope) => {
      if (!config || !sessionId || !pendingApproval) return;
      try {
        const reply = await resolveToolApproval(
          config,
          sessionId,
          pendingApproval.id,
          approved,
          approved ? "approved in UI" : "denied in UI",
          remember,
        );
        setPendingApproval(null);
        onWorking(true);
        onStatus(
          reply?.remembered?.description ||
            reply?.notRemembered ||
            (approved ? "Approved" : "Denied"),
        );
      } catch (err) {
        if (err instanceof DaemonApiError && err.status === 404) {
          setPendingApproval((current) => (current?.id === pendingApproval.id ? null : current));
          onStatus("That request is no longer open. Nothing was approved.");
          return;
        }
        onStatus(formatError(err, "Approval failed"));
      }
    },
    [config, formatError, onStatus, onWorking, pendingApproval, sessionId],
  );

  const stageApprovalHunk = useCallback(
    async (hunk: DiffHunk, decision: DiffHunkDecision) => {
      if (!config || !sessionId || !pendingApproval) return;
      const payload = buildStageDiffHunkPayload(pendingApproval.id, hunk, decision);
      try {
        await stageDiffHunk(config, sessionId, payload);
        onStatus(
          decision === "approve"
            ? `Approved hunk ${hunk.index + 1}`
            : `Rejected hunk ${hunk.index + 1}`,
        );
      } catch (err) {
        onStatus(formatError(err, "Hunk decision failed"));
        throw err;
      }
    },
    [config, formatError, onStatus, pendingApproval, sessionId],
  );

  return {
    pendingApproval,
    applyApprovalEvent,
    decideApproval,
    stageApprovalHunk,
    resetApproval,
  };
}
