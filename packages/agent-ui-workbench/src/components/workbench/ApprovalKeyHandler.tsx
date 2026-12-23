import { useEffect } from "react";
import { useEscapeOwner } from "@rightkit/react-shell/react";
import type { PendingApproval } from "@rightkit/agent-ui-hooks/hooks/useApprovals";
import { registerShortcut } from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";

function focusIsInApprovalCard(): boolean {
  const active = document.activeElement;
  return active instanceof Element && active.closest("[data-approval-card]") !== null;
}

export default function ApprovalKeyHandler({
  pendingApproval,
  onApprove,
  onDeny,
}: {
  pendingApproval: PendingApproval | null;
  onApprove: () => void;
  onDeny: () => void;
}) {
  useEffect(() => {
    if (!pendingApproval) return;
    const keys = { hidden: true, allowInInput: false, allowDefaultPrevented: false } as const;
    const decide = (act: () => void) => (event: KeyboardEvent) => {
      if (event.repeat || event.isComposing || !focusIsInApprovalCard()) return false;
      act();
      return true;
    };
    const unregister = [
      registerShortcut({
        id: "approval.approve",
        chord: "y",
        label: "Approve",
        ...keys,
        run: decide(onApprove),
      }),
      registerShortcut({
        id: "approval.deny",
        chord: "n",
        label: "Deny",
        ...keys,
        run: decide(onDeny),
      }),
    ];
    return () => {
      for (const remove of unregister) remove();
    };
  }, [pendingApproval, onApprove, onDeny]);
  useEscapeOwner(pendingApproval !== null, () => {
    onDeny();
  });
  return null;
}
