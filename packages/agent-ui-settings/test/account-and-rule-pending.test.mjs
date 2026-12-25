import { test } from "node:test";
import assert from "node:assert/strict";
import { canAddClaudeAccount } from "@rightkit/agent-ui-settings/hooks/useClaudeAccounts";
import {
  ADD_RULE_PENDING,
  isAddingRule,
  isRemovingSessionRule,
  sessionRulePendingKey,
} from "@rightkit/agent-ui-settings/components/settings/tabs/permissions/permissionRulePending";

test("a name that reduces to nothing cannot be added", () => {
  assert.equal(canAddClaudeAccount("!!!", "/f"), false);
  assert.equal(canAddClaudeAccount("Work", " "), false);
  assert.equal(canAddClaudeAccount("Work", "/f"), true);
});

test("a pending key names the rule it is for", () => {
  assert.equal(isAddingRule(ADD_RULE_PENDING), true);
  assert.equal(isAddingRule(sessionRulePendingKey({ index: 2 })), false);
  assert.equal(isRemovingSessionRule("2", { index: 2 }), true);
  assert.equal(isRemovingSessionRule("2", { index: 3 }), false);
  assert.equal(isRemovingSessionRule(null, { index: 2 }), false);
});
