import { useState } from "react";

import { resolveToolApproval } from "@rightkit/agent-ui-core/lib/daemon";
import { DaemonApiError } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export interface ToolApprovalHost {
  resolve: ((approved: boolean) => Promise<unknown>) | null;
  onResolved: (approved: boolean) => void;
  onFailed: (message: string) => void;
}

export function useToolApproval({ resolve, onResolved, onFailed }: ToolApprovalHost) {
  const [pending, setPending] = useState<"approve" | "deny" | null>(null);
  const [closed, setClosed] = useState(false);

  const decide = async (approved: boolean) => {
    if (!resolve) return;
    setPending(approved ? "approve" : "deny");
    try {
      await resolve(approved);
      onResolved(approved);
    } catch (err) {
      if (err instanceof DaemonApiError && err.status === 404) {
        setClosed(true);
        return;
      }
      onFailed(err instanceof Error ? err.message : String(err));
    } finally {
      setPending(null);
    }
  };

  return { pending, closed, decide } as const;
}

export interface SessionApprovalWords {
  /** The reason recorded with the decision. */
  approvedNote: string;
  deniedNote: string;
  approved: string;
  denied: string;
  failed: (message: string) => string;
}

export interface SessionToolApprovalHost {
  config: DaemonConfig | null | undefined;
  sessionId: string | null | undefined;
  toolCallId: string;
  words?: SessionApprovalWords;
  onApprove?: () => void;
  onDeny?: () => void;
  onStatus?: (status: string) => void;
}

const DEFAULT_APPROVAL_WORDS: SessionApprovalWords = {
  approvedNote: "approved",
  deniedNote: "denied",
  approved: "Approved",
  denied: "Denied",
  failed: (message) => `Approval failed: ${message}`,
};

/** Sends the decision to the session's engine and reports how it went. Without a session nothing is sent. */
export function sessionToolApproval({
  config,
  sessionId,
  toolCallId,
  words = DEFAULT_APPROVAL_WORDS,
  onApprove,
  onDeny,
  onStatus,
}: SessionToolApprovalHost): ToolApprovalHost {
  return {
    resolve:
      config && sessionId
        ? (approved) =>
            resolveToolApproval(
              config,
              sessionId,
              toolCallId,
              approved,
              approved ? words.approvedNote : words.deniedNote,
            )
        : null,
    onResolved: (approved) => {
      onStatus?.(approved ? words.approved : words.denied);
      if (approved) onApprove?.();
      else onDeny?.();
    },
    onFailed: (message) => onStatus?.(words.failed(message)),
  };
}

export function useSessionToolApproval(host: SessionToolApprovalHost) {
  return useToolApproval(sessionToolApproval(host));
}
