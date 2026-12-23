import type { PersistentPermissionRuleRow } from "@rightkit/agent-ui-core/lib/types";

/** Identity of a durable rule: the pending-removal id the permissions store and the list share. */
export function persistentPermissionRuleKey(rule: PersistentPermissionRuleRow): string {
  return `${rule.scope}:${rule.workspaceRoot ?? ""}:${rule.index}`;
}
