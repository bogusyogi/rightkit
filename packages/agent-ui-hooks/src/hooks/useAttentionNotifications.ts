import { useEffect, useRef } from "react";

import { notifyOs, setBadgeCount } from "@rightkit/agent-ui-core/lib/notifications";
import { useAttentionStore } from "@rightkit/agent-ui-core/state/attentionStore";
import type { PendingApproval } from "./useApprovals.js";
import type { GoalSnapshotV1 } from "@rightkit/agent-ui-core/lib/types";

interface UseAttentionNotificationsOptions {
  pendingApproval: PendingApproval | null;
  activeGoal: GoalSnapshotV1 | null;
  runFailedSeq?: number;
}

export function useAttentionNotifications({
  pendingApproval,
  activeGoal,
  runFailedSeq,
}: UseAttentionNotificationsOptions): void {
  const prevApprovalId = useRef<string | null>(null);
  const prevGoalBlocked = useRef(false);
  const prevFailedCount = useRef(0);
  const prevNeedsInputCount = useRef(0);
  const prevRunFailedSeq = useRef<number | undefined>(undefined);

  useEffect(() => {
    const unsub = useAttentionStore.subscribe((state) => {
      const counts = state.list?.counts;
      const badge = (counts?.needsInput ?? 0) + (counts?.failed ?? 0);
      setBadgeCount(badge);

      const failed = counts?.failed ?? 0;
      const needsInput = counts?.needsInput ?? 0;
      const grew = failed > prevFailedCount.current || needsInput > prevNeedsInputCount.current;
      if (grew && (failed > 0 || needsInput > 0)) {
        const title = failed > prevFailedCount.current ? "Run failed" : "Approval needed";
        const body =
          failed > prevFailedCount.current
            ? `${failed} item${failed === 1 ? "" : "s"} need attention`
            : `${needsInput} item${needsInput === 1 ? "" : "s"} need input`;
        void notifyOs(title, body);
      }
      prevFailedCount.current = failed;
      prevNeedsInputCount.current = needsInput;
    });
    const counts = useAttentionStore.getState().list?.counts;
    setBadgeCount((counts?.needsInput ?? 0) + (counts?.failed ?? 0));
    return () => unsub();
  }, []);

  useEffect(() => {
    if (!pendingApproval) {
      prevApprovalId.current = null;
      return;
    }
    if (prevApprovalId.current === pendingApproval.id) return;
    prevApprovalId.current = pendingApproval.id;
    void notifyOs("Approval needed", pendingApproval.name);
    const counts = useAttentionStore.getState().list?.counts;
    setBadgeCount((counts?.needsInput ?? 0) + (counts?.failed ?? 0) + 1);
  }, [pendingApproval]);

  useEffect(() => {
    const blocked = activeGoal?.status === "blocked";
    if (blocked && !prevGoalBlocked.current) {
      void notifyOs("Goal blocked", activeGoal?.objective ?? "A goal needs attention");
    }
    prevGoalBlocked.current = blocked;
  }, [activeGoal]);

  useEffect(() => {
    if (runFailedSeq === undefined) return;
    if (prevRunFailedSeq.current === runFailedSeq) return;
    if (prevRunFailedSeq.current === undefined) {
      prevRunFailedSeq.current = runFailedSeq;
      return;
    }
    prevRunFailedSeq.current = runFailedSeq;
    void notifyOs("Run failed", "A run failed and needs attention");
  }, [runFailedSeq]);
}
