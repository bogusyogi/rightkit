import test from "node:test";
import assert from "node:assert/strict";
import { middlewareDecisionOutcome } from "../src/approvals/lib/toolApproval";

test("a refusal wins over a word of approval in the same decision", () => {
  assert.equal(middlewareDecisionOutcome("Blocked: approve manually"), "deny");
  assert.equal(middlewareDecisionOutcome("denied"), "deny");
  assert.equal(middlewareDecisionOutcome("ALLOWED"), "allow");
  assert.equal(middlewareDecisionOutcome("observed"), "neutral");
});
