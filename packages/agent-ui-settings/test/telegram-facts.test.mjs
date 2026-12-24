import { test } from "node:test";
import assert from "node:assert/strict";
import { telegramRemoteFacts } from "@rightkit/agent-ui-settings/components/settings/tabs/remote/telegramRules";

test("nothing read counts as none and warns", () => {
  const facts = telegramRemoteFacts(null, null, null);
  assert.equal(facts.state, undefined);
  assert.equal(facts.allowedUsers, 0);
  assert.equal(facts.bindings, 0);
  assert.equal(facts.activeChats, 0);
  assert.equal(facts.longPollRequested, false);
  assert.deepEqual(facts.checks, []);
  assert.deepEqual(facts.recentUsers, []);
  assert.deepEqual(new Set(Object.values(facts.tones)), new Set(["warn"]));
});

test("what was read is shown with its tone", () => {
  const facts = telegramRemoteFacts(
    { state: "not_configured", tokenConfigured: false, allowedUserCount: 0, longPollRequested: true, bindingStoreReadable: true, bindingCount: 2, runtime: { lastError: "refused", activeChatCount: 1 } },
    { verdict: "block", checks: [] },
    { verdict: "pass", userCount: 1, users: [{ userId: 7 }], detail: null, error: "late" },
  );
  assert.equal(facts.state, "not configured");
  assert.equal(facts.lastError, "refused");
  assert.equal(facts.usersNotice, "late");
  assert.equal(facts.userCount, 1);
  assert.deepEqual(facts.tones, { bot: "block", allowedUsers: "warn", longPoll: "pass", bindings: "pass", activeChats: "pass", verdict: "block" });
});
