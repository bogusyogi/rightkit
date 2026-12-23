import { useState } from "react";

import { DaemonApiError } from "@rightkit/agent-ui-core/lib/generated/daemon-openapi";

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
