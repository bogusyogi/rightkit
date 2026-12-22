import assert from "node:assert/strict";
import test from "node:test";
import { FRESH_MS, INITIAL, type LockState, banner, guard, mustPurge, next, parseReply, unchanged } from "./lockdown.js";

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
