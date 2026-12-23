import { useEffect, useState } from "react";
import {
  deletePlanStep,
  movePlanStep,
  parseEditablePlan,
  updatePlanStep,
  type EditablePlanDraft,
} from "./planEditing.js";

/** An editable copy of a proposed plan, re-read when the plan changes. */
export function usePlanDraft(plan: string) {
  const [draft, setDraft] = useState<EditablePlanDraft>(() => parseEditablePlan(plan));
  useEffect(() => {
    setDraft(parseEditablePlan(plan));
  }, [plan]);
  return {
    draft,
    update: (id: string, text: string) => setDraft((current) => updatePlanStep(current, id, text)),
    move: (id: string, direction: -1 | 1) =>
      setDraft((current) => movePlanStep(current, id, direction)),
    remove: (id: string) => setDraft((current) => deletePlanStep(current, id)),
  } as const;
}
