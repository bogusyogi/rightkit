import { test } from "node:test";
import assert from "node:assert/strict";
import { pendingApprovals, unlockErrorText } from "../dist/remote-approvals-logic.js";

test("keeps the rows with an id and refuses an unknown answer", () => {
  assert.deepEqual(pendingApprovals({ items: [{ id: "a" }, { id: 1 }, null] }, "bad"), [{ id: "a" }]);
  assert.throws(() => pendingApprovals({}, "bad"), /bad/);
});

test("turns a coded refusal into its sentence", () => {
  assert.equal(unlockErrorText("pin_not_set: x", "set one"), "set one");
  assert.equal(unlockErrorText("pin_wrong: Wrong PIN", "set one"), "Wrong PIN");
  assert.equal(unlockErrorText(new Error("offline"), "set one"), "offline");
});
