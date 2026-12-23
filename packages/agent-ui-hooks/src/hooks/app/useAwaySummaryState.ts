import { useState } from "react";
import type { AwaySummary } from "@rightkit/agent-ui-core/lib/types";

/** The "while you were away" summary of the open session, its cursor and whether it is loading. */
export function useAwaySummaryState() {
  const [awaySummary, setAwaySummary] = useState<AwaySummary | null>(null);
  const [awaySummaryCursor, setAwaySummaryCursor] = useState(0);
  const [awaySummaryPending, setAwaySummaryPending] = useState(false);
  return {
    awaySummary,
    setAwaySummary,
    awaySummaryCursor,
    setAwaySummaryCursor,
    awaySummaryPending,
    setAwaySummaryPending,
  };
}
