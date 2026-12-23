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

/** Edits a draft's budget. A cleared field stays blank until it is typed in or left; its limit is kept. */
export function useBudgetFields<D extends { budget: BudgetConfig }>(draft: D | null, onDraft: (draft: D) => void) {
  const [cleared, setCleared] = useState<keyof BudgetConfig | null>(null);

  function fieldValue(key: keyof BudgetConfig): number | "" {
    return !draft || cleared === key ? "" : budgetFieldValue(draft.budget, key);
  }

  function changeField(key: keyof BudgetConfig, input: string) {
    setCleared(input.trim() ? null : key);
    if (!draft) return;
    const budget = withBudgetField(draft.budget, key, input);
    if (budget !== draft.budget) onDraft({ ...draft, budget });
  }

  return { fieldValue, changeField, leaveField: () => setCleared(null) };
}
