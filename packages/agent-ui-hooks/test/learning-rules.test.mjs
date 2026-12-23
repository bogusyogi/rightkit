import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isLearningProposalLocked,
  newestAuditEntriesFirst,
} from "@rightkit/agent-ui-hooks/hooks/useRuntimeAggregates";

test("a proposal is locked while it is saved and once it is decided", () => {
  const locked = (status, pendingId = null) => isLearningProposalLocked({ id: "p1", status }, pendingId);
  assert.deepEqual(["Promoted", "Rejected", "Pending"].map((status) => locked(status)), [true, true, false]);
  assert.equal(locked("Pending", "p1"), true);
  assert.equal(locked("Pending", "p2"), false);
});

test("audit entries are turned newest first without changing the log", () => {
  const entries = [{ seq: 1 }, { seq: 2 }];
  assert.deepEqual(newestAuditEntriesFirst(entries).map((entry) => entry.seq), [2, 1]);
  assert.equal(entries[0].seq, 1);
});
