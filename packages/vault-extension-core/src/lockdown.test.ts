import assert from "node:assert/strict";
import test from "node:test";
import { FRESH_MS, INITIAL, type LockState, type Operation, banner, guard, mustPurge, next, parseReply, unchanged } from "./lockdown.js";

const OPEN = { agent_sessions: 0, epoch: 7, locked: false };
const LOCKED = { agent_sessions: 2, epoch: 8, locked: true };

test("the initial state is unconfirmed, never open", () => {
  assert.equal(INITIAL.kind, "unconfirmed");
  assert.deepEqual(guard(INITIAL, "fill", 0), { allow: false, reason: "unconfirmed" });
});

test("reply parsing accepts exactly the three known fields and refuses everything else", () => {
  assert.deepEqual(parseReply(OPEN), { ok: true, locked: false, sessions: 0, epoch: 7 });
  assert.deepEqual(parseReply(LOCKED), { ok: true, locked: true, sessions: 2, epoch: 8 });
  assert.equal(parseReply({ ...OPEN, extra: 1 }).ok, false);
  assert.equal(parseReply({ agent_sessions: 0, epoch: 7 }).ok, false);
  assert.equal(parseReply(null).ok, false);
  assert.equal(parseReply([]).ok, false);
  assert.equal(parseReply({ ...OPEN, locked: "no" }).ok, false);
  assert.equal(parseReply({ ...OPEN, epoch: -1 }).ok, false);
  assert.equal(parseReply({ ...OPEN, epoch: 1.5 }).ok, false);
  assert.equal(parseReply({ ...OPEN, agent_sessions: -1 }).ok, false);
});

test("a reply that says unlocked while counting a session is malformed, not open", () => {
  assert.deepEqual(parseReply({ agent_sessions: 1, epoch: 3, locked: false }), { ok: false, reason: "malformed" });
  assert.deepEqual(next(INITIAL, { type: "reply", raw: { agent_sessions: 1, epoch: 3, locked: false }, at: 10 }), {
    kind: "unconfirmed",
    reason: "malformed",
  });
});

test("an open reply allows operations only while fresh", () => {
  const state = next(INITIAL, { type: "reply", raw: OPEN, at: 1000 });
  assert.equal(guard(state, "fill", 1000).allow, true);
  assert.equal(guard(state, "capture", 1000 + FRESH_MS).allow, true);
  assert.deepEqual(guard(state, "save", 1000 + FRESH_MS + 1), { allow: false, reason: "unconfirmed" });
  assert.deepEqual(guard(state, "list", 999), { allow: false, reason: "unconfirmed" });
});

test("a locked reply refuses every operation and purges what is held", () => {
  const state = next(INITIAL, { type: "reply", raw: LOCKED, at: 1000 });
  for (const op of ["list", "fill", "reveal", "capture", "save"] as const) {
    assert.deepEqual(guard(state, op, 1000), { allow: false, reason: "locked" });
  }
  assert.equal(mustPurge(state), true);
  assert.equal(banner(state), "locked");
});

test("a late reply sent before the current state's stamp cannot overwrite a newer answer", () => {
  const locked = next(INITIAL, { type: "reply", raw: LOCKED, at: 2000 });
  const stale = next(locked, { type: "reply", raw: OPEN, at: 1500 });
  assert.equal(stale.kind, "locked");
});

test("failure and host loss always fall back to unconfirmed", () => {
  const open = next(INITIAL, { type: "reply", raw: OPEN, at: 1000 });
  assert.deepEqual(next(open, { type: "failure", code: "timeout" }), { kind: "unconfirmed", reason: "timeout" });
  assert.deepEqual(next(open, { type: "host_lost" }), { kind: "unconfirmed", reason: "host_unavailable" });
  assert.equal(banner(next(open, { type: "host_lost" })), "unconfirmed");
});

test("unchanged requires both checks open with the same epoch", () => {
  const a: LockState = { kind: "open", at: 1, epoch: 4 };
  assert.equal(unchanged(a, { kind: "open", at: 9, epoch: 4 }), true);
  assert.equal(unchanged(a, { kind: "open", at: 9, epoch: 5 }), false);
  assert.equal(unchanged(a, { kind: "locked", at: 9, sessions: 1, epoch: 4 }), false);
});

// Checks moved from the RightPass extension app. Their fixtures are renamed, because OPEN and LOCKED above mean other values.
const OPEN_EPOCH4 = { locked: false, agent_sessions: 0, epoch: 4 };
const LOCKED_EPOCH5 = { locked: true, agent_sessions: 1, epoch: 5 };
const OPERATIONS: Operation[] = ["list", "fill", "reveal", "capture", "save"];

function openState(at: number, epoch = 4): LockState {
  return { kind: "open", at, epoch };
}

test("parse: the exact three-field reply is accepted", () => {
  assert.deepEqual(parseReply(OPEN_EPOCH4), { ok: true, locked: false, sessions: 0, epoch: 4 });
  assert.deepEqual(parseReply(LOCKED_EPOCH5), { ok: true, locked: true, sessions: 1, epoch: 5 });
});

test("parse: anything else is not a confirmation", () => {
  const bad: unknown[] = [
    null,
    undefined,
    "open",
    5,
    [],
    {},
    { locked: false },
    { locked: false, agent_sessions: 0 },
    { ...OPEN_EPOCH4, extra: 1 },
    { locked: "false", agent_sessions: 0, epoch: 1 },
    { locked: 0, agent_sessions: 0, epoch: 1 },
    { locked: false, agent_sessions: "0", epoch: 1 },
    { locked: false, agent_sessions: 0.5, epoch: 1 },
    { locked: false, agent_sessions: -1, epoch: 1 },
    { locked: false, agent_sessions: 0, epoch: -1 },
    { locked: false, agent_sessions: 0, epoch: 1.5 },
    { locked: false, agent_sessions: 0, epoch: Number.NaN },
    { locked: false, agent_sessions: 0, epoch: Infinity },
    { locked: false, agent_sessions: 0, epoch: 2 ** 60 },
    // Inconsistent: "not locked" with a session counted is NOT open, and "locked" with none is not a lock.
    { locked: false, agent_sessions: 1, epoch: 1 },
    { locked: true, agent_sessions: 0, epoch: 1 },
  ];
  for (const raw of bad) assert.equal(parseReply(raw).ok, false, JSON.stringify(raw));
});

test("initial state permits nothing: the extension never starts open", () => {
  assert.equal(INITIAL.kind, "unconfirmed");
  for (const op of OPERATIONS) assert.equal(guard(INITIAL, op, 0).allow, false, op);
});

test("a good reply opens, and a fresh open permits every operation", () => {
  const state = next(INITIAL, { type: "reply", raw: OPEN_EPOCH4, at: 100 });
  assert.deepEqual(state, { kind: "open", at: 100, epoch: 4 });
  for (const op of OPERATIONS) assert.deepEqual(guard(state, op, 100 + FRESH_MS), { allow: true, epoch: 4 }, op);
});

test("an open confirmation goes stale, and a clock that went backwards is not fresh", () => {
  const state = openState(100);
  assert.equal(guard(state, "fill", 100 + FRESH_MS + 1).allow, false);
  assert.equal(guard(state, "fill", 99).allow, false);
});

test("a locked reply refuses every operation, fresh or not", () => {
  const state = next(openState(100), { type: "reply", raw: LOCKED_EPOCH5, at: 200 });
  assert.deepEqual(state, { kind: "locked", at: 200, sessions: 1, epoch: 5 });
  for (const op of OPERATIONS) assert.deepEqual(guard(state, op, 200), { allow: false, reason: "locked" }, op);
  assert.equal(mustPurge(state), true);
  assert.equal(banner(state), "locked");
});

test("fail closed: every kind of failure leaves unconfirmed, from open and from locked", () => {
  for (const before of [openState(100), next(openState(100), { type: "reply", raw: LOCKED_EPOCH5, at: 200 })]) {
    for (const code of ["host_unavailable", "timeout", "unknown_method", "engine_unavailable", "engine_refused", "engine_identity", "internal", "failed"]) {
      const after = next(before, { type: "failure", code });
      assert.deepEqual(after, { kind: "unconfirmed", reason: code });
      for (const op of OPERATIONS) assert.equal(guard(after, op, 300).allow, false);
      assert.equal(mustPurge(after), true);
    }
    assert.equal(next(before, { type: "host_lost" }).kind, "unconfirmed");
  }
});

test("fail closed: a malformed reply is unconfirmed, even from open", () => {
  for (const raw of [{}, null, { locked: false, agent_sessions: 1, epoch: 1 }, "ok"]) {
    assert.equal(next(openState(100), { type: "reply", raw, at: 200 }).kind, "unconfirmed");
  }
});

test("an old reply never overwrites a newer state", () => {
  const locked = next(openState(100), { type: "reply", raw: LOCKED_EPOCH5, at: 200 });
  // A request sent at 150 answers late, saying open: ignored, the state stays locked.
  assert.deepEqual(next(locked, { type: "reply", raw: OPEN_EPOCH4, at: 150 }), locked);
  // A request sent at 250 saying open is newer than the lock: the agent session ended.
  assert.deepEqual(next(locked, { type: "reply", raw: OPEN_EPOCH4, at: 250 }), { kind: "open", at: 250, epoch: 4 });
});

test("an agent that starts after the check but before the answer is not missed", () => {
  // Sent at 100, answered at 130 with open. The state carries the SEND time, so it expires from 100, not from 130.
  const state = next(INITIAL, { type: "reply", raw: OPEN_EPOCH4, at: 100 });
  assert.equal(guard(state, "fill", 100 + FRESH_MS).allow, true);
  assert.equal(guard(state, "fill", 100 + FRESH_MS + 1).allow, false);
});

test("recovery needs a new positive confirmation: unconfirmed never becomes open by itself", () => {
  const lost = next(openState(100), { type: "host_lost" });
  assert.equal(guard(lost, "fill", 101).allow, false);
  assert.equal(next(lost, { type: "reply", raw: OPEN_EPOCH4, at: 200 }).kind, "open");
});

test("before and after an operation: same epoch and open on both sides, or it is cancelled", () => {
  assert.equal(unchanged(openState(1, 4), openState(2, 4)), true);
  assert.equal(unchanged(openState(1, 4), openState(2, 5)), false); // a session came and went in between
  assert.equal(unchanged(openState(1, 4), { kind: "locked", at: 2, sessions: 1, epoch: 5 }), false);
  assert.equal(unchanged(openState(1, 4), { kind: "unconfirmed", reason: "timeout" }), false);
  assert.equal(unchanged({ kind: "unconfirmed", reason: "x" }, openState(2, 4)), false);
});

test("banner: shown on pages only for a confirmed agent session", () => {
  assert.equal(banner(openState(1)), "none");
  assert.equal(banner(INITIAL), "unconfirmed");
  assert.equal(mustPurge(openState(1)), false);
});
