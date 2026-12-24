/**
 * Apply, dismiss and take picks on stored auto-edit plans: each runs `autoedit.apply` with a review,
 * re-reads the plans and asks the host to re-read the project.
 */
import { useCallback, useEffect, useState } from "react";
import { errorMessage } from "../lib/engine.js";
import { autoeditApply, editplanList, type StoredPlan } from "../lib/media.js";
import { planCutPreset, type ChangeReview, type ReviewPlan } from "./changes.js";

export function useChangeReview({ dir, plans, onCommitted }: { dir: string; plans: StoredPlan[]; onCommitted: () => void }) {
  const [local, setLocal] = useState<StoredPlan[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [takesOpenFor, setTakesOpenFor] = useState<string | null>(null);
  useEffect(() => setLocal(null), [plans]);

  const review = useCallback(
    async (plan: ReviewPlan, change: ChangeReview) => {
      setError(null);
      try {
        await autoeditApply(dir, planCutPreset(plan), {
          source: plan.source ?? plan.source_blake3,
          review: change,
        });
        const r = await editplanList(dir);
        setLocal(r.plans);
        onCommitted();
      } catch (e) {
        setError(errorMessage(e));
        onCommitted();
      }
    },
    [dir, onCommitted],
  );

  return {
    /** The plans after the last review, or the host's. */
    plans: local ?? plans,
    error,
    review,
    takesOpenFor,
    toggleTakes: (itemId: string) => setTakesOpenFor((open) => (open === itemId ? null : itemId)),
  };
}
