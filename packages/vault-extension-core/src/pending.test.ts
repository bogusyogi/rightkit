import assert from "node:assert/strict";
import test from "node:test";
import { type Captured, PENDING_TTL_MS, PendingStore } from "./pending.js";

const ORIGIN = "https://login.example.com";
const MADE_UP = "synthetic-value-1";
const CAPTURED: Captured = { origin: ORIGIN, username: "ada", password: MADE_UP, at: 1000 };

test("pending: a capture reads back within its window and expires at the TTL", () => {
  const store = new PendingStore();
  store.set(1, CAPTURED);
  assert.equal(store.get(1, 1000, ORIGIN)?.username, "ada");
  assert.equal(store.get(1, 1000 + PENDING_TTL_MS - 1, ORIGIN)?.username, "ada");
  assert.equal(store.get(1, 1000 + PENDING_TTL_MS, ORIGIN), null);
  assert.equal(store.size, 0);
});

test("pending: another origin reads nothing and drops it", () => {
  const store = new PendingStore();
  store.set(1, CAPTURED);
  assert.equal(store.get(1, 1001, "https://evil.test"), null);
  assert.equal(store.size, 0);
});

test("pending: another tab reads nothing and keeps the capture", () => {
  const store = new PendingStore();
  store.set(1, CAPTURED);
  assert.equal(store.get(2, 1001, ORIGIN), null);
  assert.equal(store.size, 1);
});

test("pending: a clock that went backwards expires it", () => {
  const store = new PendingStore();
  store.set(1, CAPTURED);
  assert.equal(store.get(1, 999, ORIGIN), null);
});

test("pending: navigation to another origin drops it; the same origin keeps it", () => {
  const store = new PendingStore();
  store.set(1, CAPTURED);
  assert.equal(store.navigated(1, ORIGIN), false);
  assert.equal(store.size, 1);
  assert.equal(store.navigated(1, "https://other.example.org"), true);
  assert.equal(store.size, 0);
  store.set(1, CAPTURED);
  assert.equal(store.navigated(1, null), true);
});

test("pending: clear drops every capture and names the tabs", () => {
  const store = new PendingStore();
  store.set(1, CAPTURED);
  store.set(7, CAPTURED);
  assert.deepEqual(store.clear().sort(), [1, 7]);
  assert.equal(store.size, 0);
  assert.deepEqual(store.clear(), []);
});

test("pending: expired lists only the old ones", () => {
  const store = new PendingStore();
  store.set(1, { ...CAPTURED, at: 0 });
  store.set(2, { ...CAPTURED, at: PENDING_TTL_MS });
  assert.deepEqual(store.expired(PENDING_TTL_MS), [1]);
});
