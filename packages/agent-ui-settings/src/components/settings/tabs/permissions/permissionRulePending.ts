/** The pending key of a rule being added. */
export const ADD_RULE_PENDING = "add";

/** The pending key of a session rule being removed. */
export const sessionRulePendingKey = (rule: { index: number }): string => String(rule.index);

export const isAddingRule = (pendingId: string | null): boolean => pendingId === ADD_RULE_PENDING;

export const isRemovingSessionRule = (pendingId: string | null, rule: { index: number }): boolean =>
  pendingId === sessionRulePendingKey(rule);
