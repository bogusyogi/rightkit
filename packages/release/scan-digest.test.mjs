import assert from "node:assert/strict";
import test from "node:test";
import { clippyBatchPlan } from "./scan-digest.mjs";

test("NN-8: crates that name crate-specific --features share one clippy invocation per workspace and feature set; no --features solo split", () => {
  const entries = [
    { name: "a", ws: ".", set: ["--features", "x"], count: 2 },
    { name: "b", ws: ".", set: ["--features", "x"], count: 1 },
    { name: "c", ws: ".", set: ["--features", "y"], count: 1 },
    { name: "d", ws: ".", set: [], count: 1 },
    { name: "e", ws: ".", set: [], count: 1 },
  ];
  const { batches } = clippyBatchPlan(entries);
  const byUnits = batches.map((b) => b.units.join("+")).sort();
  assert.deepEqual(byUnits, ["a+b", "c", "d+e"], "one invocation per workspace and feature set");
  assert.ok(batches.every((b) => b.reason === null), "no batch carries a solo reason");
  assert.ok(batches.every((b) => !b.identity.includes('"only"')), "no batch is keyed on a single crate");
});

test("a sidecar-bound crate still schedules apart from independent crates", () => {
  const entries = [{ name: "a", ws: ".", set: [] }, { name: "b", ws: ".", set: [] }];
  const { batches } = clippyBatchPlan(entries, { sidecarBound: new Set(["b"]) });
  assert.deepEqual(batches.map((b) => [b.units.join("+"), b.order]).sort(), [["a", "independent"], ["b", "sidecar"]]);
});
