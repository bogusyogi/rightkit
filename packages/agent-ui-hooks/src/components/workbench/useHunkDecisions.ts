import { useState } from "react";
import type { DiffHunk, DiffHunkDecision, DiffRow } from "./diffModel.js";

export type HunkDecisionState = DiffHunkDecision | "pending" | "error";

/** A hunk takes no further decision while one is being applied. */
export function hunkDecisionBlocked(state: HunkDecisionState | undefined): boolean {
  return state === "pending";
}

/** The rows of a hunk without its hunk and file header lines. */
export function hunkBodyRows(rows: readonly DiffRow[]): DiffRow[] {
  return rows.filter((row) => row.kind !== "hunk" && row.kind !== "file");
}

export async function settleHunkDecision(
  decision: DiffHunkDecision,
  apply: () => Promise<void> | void,
): Promise<HunkDecisionState> {
  try {
    await apply();
    return decision;
  } catch {
    return "error";
  }
}

/** Tracks each hunk's decision by hunk id: pending, then the decision, or error when it could not be applied. */
export function useHunkDecisions(onDecide?: (hunk: DiffHunk, decision: DiffHunkDecision) => Promise<void> | void) {
  const [states, setStates] = useState<Record<string, HunkDecisionState>>({});

  const decide = async (hunk: DiffHunk, decision: DiffHunkDecision) => {
    if (!onDecide) return;
    const record = (state: HunkDecisionState) => setStates((current) => ({ ...current, [hunk.id]: state }));
    record("pending");
    record(await settleHunkDecision(decision, () => onDecide(hunk, decision)));
  };

  return { states, decide } as const;
}
