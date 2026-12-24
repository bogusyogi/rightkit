import { test } from "node:test";
import assert from "node:assert/strict";
import "./client_core.js";

test("live text does not move the resume position", () => {
  const { streamChanges } = globalThis.createAgentWebClient({});
  const view = { lastSeq: 4, live: true, liveReasoning: false, tool: () => null };
  const moved = (event) => streamChanges(view, event).some((change) => change.type === "seq");
  for (const $kind of ["assistantDelta", "toolOutputDelta", "toolArgumentsPartial", "persistenceFailed", "streamResyncRequired"]) {
    assert.equal(moved({ $kind, seq: 5 }), false, $kind);
  }
  assert.equal(moved({ $kind: "toolCallStarted", seq: 5 }), true);
});
