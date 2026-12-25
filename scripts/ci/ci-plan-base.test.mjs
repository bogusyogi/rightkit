import assert from "node:assert/strict";
import { test } from "node:test";
import { assertSomethingSelected, gateStartBase } from "./shards.mjs";

const [head, parent, fork] = ["a", "b", "c"].map((c) => c.repeat(40));

test("a gate start on a branch diffs from where it left main, so an earlier commit of it counts", () => {
  assert.equal(gateStartBase({ head, parent, forked: fork }), fork);
});

test("a gate start on a commit of main diffs from its parent", () => {
  assert.equal(gateStartBase({ head, parent, forked: head }), parent);
  assert.equal(gateStartBase({ head, parent, forked: "" }), parent);
});

const none = () => ({ rust: { test: [], check: [] }, npm: { test: [] }, root: [], swift: [] });

test("a start that selects no unit on any runner is refused", () => {
  assert.throws(() => assertSomethingSelected([none(), none()]), /nothing selected/);
});

test("one unit on one runner is enough", () => {
  for (const some of [{ rust: { test: ["rightkit-x"], check: [] } }, { rust: { test: [], check: ["rightkit-x"] } }, { npm: { test: ["packages/x"] } }, { root: ["suite"] }, { swift: ["swift/x"] }]) {
    assert.doesNotThrow(() => assertSomethingSelected([none(), { ...none(), ...some }]));
  }
});
