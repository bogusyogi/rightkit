import { test } from "node:test";
import assert from "node:assert/strict";
import { createUpdateSession } from "../dist/index.js";

const EVENT = "background-update-status";
const settle = () => new Promise((resolve) => setImmediate(resolve));

/** A session following a native background loop whose cached status is `cached()`. */
function harness(t, cached = async () => ({ kind: "up_to_date" })) {
  const listeners = new Map();
  const checks = [];
  const timers = [];
  t.mock.method(globalThis, "setTimeout", (_fn, delay) => timers.push(delay));
  t.mock.method(globalThis, "setInterval", (_fn, delay) => timers.push(delay));
  const session = createUpdateSession(
    () => ({
      checkOnce: async () => {
        checks.push("checkOnce");
        return { kind: "up_to_date" };
      },
    }),
    {
      transport: {
        invoke: () => cached(),
        listen: async (event, handler) => {
          listeners.set(event, handler);
          return () => {};
        },
      },
      relaunch: () => {},
      background: { statusCommand: "background_update_status", statusEvent: EVENT },
    },
  );
  const statuses = [];
  session.subscribe((status) => statuses.push(status));
  const emit = (payload) => listeners.get(EVENT)({ payload });
  return { session, listeners, checks, timers, statuses, emit };
}

test("startup arms no polling timer and does not check while up to date", async (t) => {
  const { session, listeners, checks, timers, statuses } = harness(t);
  session.startBackground();
  await settle();

  assert.deepEqual(timers, [], "the frontend must not schedule its own update poll");
  assert.deepEqual(checks, [], "an up-to-date native status must not trigger a check");
  assert.ok(listeners.has(EVENT), "must subscribe to native status");
  assert.deepEqual(statuses.at(-1), { kind: "up_to_date" }, "subscribers must reflect the completed native check");
});

test("native errors and recovery reach status subscribers", async (t) => {
  const { session, checks, statuses, emit } = harness(t);
  session.startBackground();
  await settle();
  emit({ kind: "error", message: "Network unavailable" });
  assert.deepEqual(statuses.at(-1), { kind: "error", message: "Network unavailable" });
  emit({ kind: "up_to_date" });
  assert.deepEqual(statuses.at(-1), { kind: "up_to_date" });
  assert.deepEqual(checks, []);
});

test("a stale startup cache cannot overwrite a newer native event", async (t) => {
  let resolveCache;
  const { session, statuses, emit } = harness(t, () => new Promise((resolve) => { resolveCache = resolve; }));
  session.startBackground();
  await settle();
  emit({ kind: "error", message: "Latest check failed" });
  resolveCache({ kind: "up_to_date" });
  await settle();
  assert.deepEqual(statuses.at(-1), { kind: "error", message: "Latest check failed" });
});

test("a native available event triggers exactly one frontend check", async (t) => {
  const { session, checks, timers, emit } = harness(t);
  session.startBackground();
  await settle();
  emit({ kind: "available" });
  await settle();
  assert.deepEqual(checks, ["checkOnce"]);
  assert.deepEqual(timers, [], "reacting to an update must still arm no poll timer");
});

test("the cached native status at startup is enough to surface an update", async (t) => {
  const { session, checks } = harness(t, async () => ({ kind: "available" }));
  session.startBackground();
  await settle();
  assert.deepEqual(checks, ["checkOnce"], "a window opened after the native check must catch up");
});
