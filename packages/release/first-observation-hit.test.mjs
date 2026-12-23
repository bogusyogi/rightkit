import assert from "node:assert/strict";
import test from "node:test";
import { classACacheMismatch } from "./deterministic-scans.mjs";

const K = "a".repeat(64), F = "b".repeat(64), X = "c".repeat(64);
const fp = { id: "license", key: K, failureKey: F };
const first = { id: "license", key: K, failureKey: F, expected: "run", firstObservation: true, reason: "first observation of row in this store" };

test("a row forecast as a first observation that is answered from the store is a divergence, even under the same key (rightkit#1973)", () => {
  assert.equal(classACacheMismatch(first, { actual: "hit", status: "pass", key: K }, fp)?.actual, "hit");
  assert.equal(classACacheMismatch(first, { actual: "hit", status: "fail", key: F }, fp)?.actual, "hit");
  assert.equal(classACacheMismatch(first, { actual: "run" }, fp), null);
});

test("a first observation answered from another key is still a divergence", () => {
  assert.equal(classACacheMismatch(first, { actual: "hit", status: "pass", key: X }, fp)?.actual, "hit");
});

test("a row with history that expects a run and gets a hit is still a divergence", () => {
  assert.equal(classACacheMismatch({ id: "license", key: K, priorKey: X, expected: "run" }, { actual: "hit", status: "pass", key: K }, fp)?.expected, "run");
});
