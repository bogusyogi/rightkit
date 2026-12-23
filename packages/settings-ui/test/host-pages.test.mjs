import { test } from "node:test";
import assert from "node:assert/strict";
import { canPrepare, reviewPage } from "../dist/review-queue.js";
import { checkFilings, factId } from "../dist/fact-profile.js";

const item = (id, decision = null) => ({ id, decision: decision && { decision, correctedContent: null } });

test("the review page filters to undecided items and counts the rest as hidden", () => {
  const list = { available: true, total: 4, items: [item("a", "keep"), item("b"), item("c"), item("d")] };
  assert.deepEqual(reviewPage(list, true, 2), { visible: [list.items[1], list.items[2]], hidden: 1 });
  assert.equal(reviewPage(list, false, 25).visible.length, 4);
  assert.deepEqual(reviewPage({ ...list, available: false }, false, 25), { visible: [], hidden: 0 });
  assert.deepEqual(reviewPage(null, true, 25), { visible: [], hidden: 0 });
});

test("only kept or corrected items and deletion markers can be prepared", () => {
  const list = { available: true, total: 0, items: [] };
  assert.equal(canPrepare(list), false);
  assert.equal(canPrepare({ ...list, keep: 1 }), true);
  assert.equal(canPrepare({ ...list, correct: 1 }), true);
  assert.equal(canPrepare({ ...list, tombstones: 2 }), true);
});

test("only an approved request is committed, and a pending or unread one stays", async () => {
  const states = { a: { state: "approved" }, b: { state: "pending" }, c: { state: "denied" }, d: {} };
  const approved = [];
  const closed = [];
  checkFilings(
    Object.fromEntries(["a", "b", "c", "d", "e"].map((id) => [id, { request: id, summary: "" }])),
    async (request) => states[request] ?? Promise.reject(new Error("unread")),
    (proposalId, request) => approved.push([proposalId, request]),
    (proposalId, state) => closed.push([proposalId, state]),
  );
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(approved, [["a", "a"]]);
  assert.deepEqual(closed, [["c", "denied"]]);
});

test("a question is identified by its area and key", () => {
  assert.equal(factId({ area: "work", key: "role" }), "work/role");
});
