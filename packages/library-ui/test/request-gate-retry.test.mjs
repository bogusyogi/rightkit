import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { createRequestGate } from "../dist/queue/lib/requestGate.js";

describe("latest-wins request gate (Library search, #229)", () => {
  it("a newer begin supersedes every earlier token", () => {
    const gate = createRequestGate();
    const first = gate.begin();
    const second = gate.begin();
    assert.equal(gate.isCurrent(first), false);
    assert.equal(gate.isCurrent(second), true);
    assert.equal(gate.latest(), second);
  });

  it("latest() does not invalidate the token it returns", () => {
    const gate = createRequestGate();
    const token = gate.begin();
    assert.equal(gate.latest(), token);
    assert.equal(gate.isCurrent(token), true);
  });
});
