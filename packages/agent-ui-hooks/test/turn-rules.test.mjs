import { test } from "node:test";
import assert from "node:assert/strict";
import { isRunWorking, turnGroupState, verdictLinksShown } from "@rightkit/agent-ui-hooks/hooks/useWorkbenchDerivations";

const human = { kind: "human", id: "g1", message: { id: "m1" } };
const turns = { lastGroupId: "g1", result: null };

test("only the last turn of a working session is being written", () => {
  assert.equal(turnGroupState(turns, human, { working: true, canEdit: false }).working, true);
  assert.equal(turnGroupState(turns, { ...human, id: "g0" }, { working: true, canEdit: false }).working, false);
  assert.equal(turnGroupState(turns, human, { working: false, canEdit: false }).working, false);
});

test("a person's own message is editable when the session can roll back", () => {
  assert.equal(turnGroupState(turns, human, { working: false, canEdit: true }).editableMessageId, "m1");
  assert.equal(turnGroupState(turns, human, { working: false, canEdit: false }).editableMessageId, null);
  const reply = { kind: "assistant:clarification", id: "g1" };
  assert.equal(turnGroupState(turns, reply, { working: false, canEdit: true }).editableMessageId, null);
});

test("an earlier run is never working and a result card takes the verdict links", () => {
  assert.equal(isRunWorking({ latest: true }, true), true);
  assert.equal(isRunWorking({ latest: false }, true), false);
  assert.equal(verdictLinksShown(turns), true);
  assert.equal(verdictLinksShown({ result: { files: 1 } }), false);
});
