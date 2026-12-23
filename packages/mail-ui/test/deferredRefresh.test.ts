import test from "node:test";
import assert from "node:assert/strict";
import { decideDeferredRefresh } from "../src/lib/deferredRefresh";

test("writer free: always runs immediately regardless of prior deferral", () => {
  assert.deepEqual(decideDeferredRefresh(false, false), {
    action: "run",
    deferredOnce: false,
  });
  assert.deepEqual(decideDeferredRefresh(false, true), {
    action: "run",
    deferredOnce: false,
  });
});

test("writer busy on first check: defers exactly one cycle", () => {
  assert.deepEqual(decideDeferredRefresh(true, false), {
    action: "defer",
    deferredOnce: true,
  });
});

test("writer still busy after one deferral: runs anyway, never defers twice", () => {
  assert.deepEqual(decideDeferredRefresh(true, true), {
    action: "run",
    deferredOnce: false,
  });
});
