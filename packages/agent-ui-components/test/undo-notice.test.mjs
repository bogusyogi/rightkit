import { test } from "node:test";
import assert from "node:assert/strict";
import { undoRunNotice } from "@rightkit/agent-ui-components/components/review/undoRunFiles";

const wording = {
  unavailable: "none yet",
  nothing: "nothing",
  reverted: (n) => `${n} back`,
  partly: (n, failed) => `${n} back, ${failed} not`,
};

test("an undo is an error when it could not run or partly failed", () => {
  assert.deepEqual(undoRunNotice({ status: "unavailable" }, wording), { message: "none yet", tone: "error" });
  assert.deepEqual(undoRunNotice({ status: "nothing" }, wording), { message: "nothing", tone: "info" });
  assert.deepEqual(undoRunNotice({ status: "done", reverted: 2, failed: 0 }, wording), { message: "2 back", tone: "success" });
  assert.deepEqual(undoRunNotice({ status: "done", reverted: 1, failed: 1 }, wording), { message: "1 back, 1 not", tone: "error" });
});
