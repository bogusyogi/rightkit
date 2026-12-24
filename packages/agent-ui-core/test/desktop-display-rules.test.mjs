import { test } from "node:test";
import assert from "node:assert/strict";
import { accountSwitchTarget } from "../dist/lib/accounts/accounts.js";
import { blockingReadinessRows, readinessRowFix } from "../dist/lib/daemon/messages-stream-readiness.js";
import { sessionActionBadgeValue } from "../dist/lib/pluginContributionProjection.js";
import { worktreeEmptyState, worktreeName } from "../dist/lib/worktrees/worktreeSession.js";

test("a session action badge shows its text, else its count, else nothing", () => {
  assert.equal(sessionActionBadgeValue(undefined), null);
  assert.equal(sessionActionBadgeValue({ text: "" }), null);
  assert.equal(sessionActionBadgeValue({ count: 0 }), 0);
  assert.equal(sessionActionBadgeValue({ text: "new", count: 3 }), "new");
});

test("only blocking rows block, and a passed row shows no fix", () => {
  const rows = [{ verdict: "pass", fix: "a" }, { verdict: "block", fix: "b" }, { verdict: "warn" }];
  assert.deepEqual(blockingReadinessRows({ rows }), [rows[1]]);
  assert.deepEqual(rows.map(readinessRowFix), [null, "b", null]);
});

test("a chat keeps its account until the conflict names another, by label or id", () => {
  assert.equal(accountSwitchTarget(null, []), null);
  assert.deepEqual(accountSwitchTarget({ requestedAccountId: "a" }, []), { accountId: "a", name: "a" });
  assert.deepEqual(accountSwitchTarget({ requestedAccountId: "a" }, [{ id: "a", label: "Work" }]), { accountId: "a", name: "Work" });
});

test("an empty worktree list is failed, empty or still loading", () => {
  assert.deepEqual(["error", "unavailable", "ready", "idle"].map(worktreeEmptyState), ["failed", "failed", "empty", "loading"]);
  assert.equal(worktreeName({ branch: "", label: "tree" }), "tree");
});
