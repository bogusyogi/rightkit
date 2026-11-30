import { test } from "node:test";
import assert from "node:assert/strict";
import { allFeaturesCheckIsRedundant as redundant } from "./deterministic-scans.mjs";

const all = ["--all-features"];
test("the default --all-features check is dropped only when a clippy set already turns on every declared feature (NN27)", () => {
  assert.equal(redundant({ set: all, declared: [], lintSets: [[]] }), true, "no features: --all-features is the default set");
  assert.equal(redundant({ set: all, declared: ["slow"], lintSets: [[], ["--features", "slow"]] }), true);
  assert.equal(redundant({ set: all, declared: ["a", "b"], lintSets: [["--features", "a,b"]] }), true);
  assert.equal(redundant({ set: all, declared: ["a", "b"], lintSets: [["--features", "a", "--features", "b"]] }), true);
  assert.equal(redundant({ set: all, declared: ["a", "b"], lintSets: [["--features=a b"]] }), true);
  assert.equal(redundant({ set: all, declared: ["alpha", "beta", "excl-a", "excl-b"], lintSets: [[], ["--features", "alpha"]] }), false);
  assert.equal(redundant({ set: all, declared: [], lintSets: [[]], explicit: true }), false);
  assert.equal(redundant({ set: all, declared: null, lintSets: [[]] }), false);
  assert.equal(redundant({ set: ["--no-default-features"], declared: [], lintSets: [[]] }), false);
  assert.equal(redundant({ set: all, declared: ["a"], lintSets: [["--all-features"]] }), false);
});
