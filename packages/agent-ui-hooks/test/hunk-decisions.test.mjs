import { test } from "node:test";
import assert from "node:assert/strict";
import { parseDiffRows } from "@rightkit/agent-ui-hooks/components/workbench/diffModel";
import { hunkBodyRows, settleHunkDecision } from "@rightkit/agent-ui-hooks/components/workbench/useHunkDecisions";

test("a hunk settles on its decision, or on error when it could not be applied", async () => {
  assert.equal(await settleHunkDecision("approve", async () => {}), "approve");
  assert.equal(await settleHunkDecision("reject", () => {}), "reject");
  assert.equal(await settleHunkDecision("approve", () => { throw new Error("offline"); }), "error");
  assert.equal(await settleHunkDecision("approve", async () => { throw new Error("offline"); }), "error");
});

test("a hunk body has no header rows", () => {
  const rows = parseDiffRows("diff --git a/x b/x\n@@ -1,2 +1,2 @@\n keep\n-old\n+new");
  assert.deepEqual(hunkBodyRows(rows).map((row) => row.kind), ["ctx", "del", "add"]);
});
