import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { dispatchStreamEvent, lifecycleFromState } from "../dist/queue/lib/ipc/streamEvents.js";

function recorder() {
  const seen = [];
  const handlers = {
    onJobUpdate: (e) => seen.push(`update:${e.id}:${e.pct}`),
    onJobKind: (e) => seen.push(`kind:${e.id}`),
    onEngineState: (e) => seen.push(`state:${e.state}`),
    onResync: (s) => seen.push(`resync:${s.jobs.length}:${s.engine_state}`),
  };
  return { seen, handlers };
}

describe("engine stream dispatch", () => {
  it("routes each tagged event to its handler in arrival order", () => {
    const { seen, handlers } = recorder();
    dispatchStreamEvent(handlers, {
      type: "job_update",
      data: {
        id: "a",
        stage: "downloading",
        pct: 40,
        msg: null,
        error: null,
        error_kind: null,
        needs_auth: null,
      },
    });
    dispatchStreamEvent(handlers, { type: "job_kind", data: { id: "a", kind: "carousel" } });
    dispatchStreamEvent(handlers, { type: "engine_state", data: lifecycleFromState("ready") });
    assert.deepEqual(seen, ["update:a:40", "kind:a", "state:ready"]);
  });

  it("a resync event hands the full snapshot to its handler (#178)", () => {
    const { seen, handlers } = recorder();
    dispatchStreamEvent(handlers, { type: "resync", data: { jobs: [{ id: "a" }], engine_state: "ready" } });
    assert.deepEqual(seen, ["resync:1:ready"]);
  });

  it("builds a lifecycle event from a snapshot state", () => {
    const event = lifecycleFromState("recovering");
    assert.equal(event.state, "recovering");
    assert.equal(event.message, "");
  });
});
