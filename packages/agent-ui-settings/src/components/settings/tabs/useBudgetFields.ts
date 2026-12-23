import { useState } from "react";
import type { BudgetConfig } from "@rightkit/agent-ui-core/lib/types";

export function budgetFieldValue(budget: BudgetConfig, key: keyof BudgetConfig): number {
  return Number.isFinite(budget[key]) ? budget[key] : 0;
}

/** Blank or unusable input leaves the budget as it was, because 0 lifts some of the limits. */
export function withBudgetField(budget: BudgetConfig, key: keyof BudgetConfig, input: string): BudgetConfig {
  const value = Number(input);
  return input.trim() && Number.isFinite(value) ? { ...budget, [key]: value } : budget;
}

/**
 * Edits a draft's budget. A cleared field stays blank until it is typed in or left, and goes back to
 * the limit it had when editing began, not to the last digit left while deleting.
 */
export function useBudgetFields<D extends { budget: BudgetConfig }>(draft: D | null, onDraft: (draft: D) => void) {
  const [editing, setEditing] = useState<{ key: keyof BudgetConfig; start: number; blank: boolean } | null>(null);

  function fieldValue(key: keyof BudgetConfig): number | "" {
    return !draft || (editing?.key === key && editing.blank) ? "" : budgetFieldValue(draft.budget, key);
  }

  function changeField(key: keyof BudgetConfig, input: string) {
    if (!draft) return;
    const start = editing?.key === key ? editing.start : budgetFieldValue(draft.budget, key);
    const blank = !input.trim();
    setEditing({ key, start, blank });
    const budget = withBudgetField(draft.budget, key, blank ? String(start) : input);
    if (budget !== draft.budget) onDraft({ ...draft, budget });
  }

  return { fieldValue, changeField, leaveField: () => setEditing(null) };
}
