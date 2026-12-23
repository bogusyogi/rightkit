// The session's security order and refusals: what a lock does and in which order, what locks it, and what holds the vault
// back after an unlock. Offline, with a synthetic client and a synthetic auto-lock.
import { test } from "node:test";
import assert from "node:assert/strict";
import type { AutoLockOptions } from "./auto-lock.js";
import { VaultCallError, type VaultClient } from "./client.js";
import { createVaultSession, needsSecretKey } from "./session.js";

function rig(answers: Record<string, unknown> = {}, pending: boolean | Promise<boolean> = false) {
  const log: string[] = [];
  const params: unknown[] = [];
  let touches = 0;
  const client = {
    call: async (command: string, p: unknown): Promise<unknown> => {
      log.push(command);
      params.push(p);
      const answer = command in answers ? answers[command] : { hasVault: true, account: "acct" };
      if (answer instanceof Error) throw answer;
      return answer;
    },
    lock: (): void => { log.push("terminate"); },
  } as unknown as Pick<VaultClient, "call" | "lock">;
  let auto: AutoLockOptions | undefined;
  const session = createVaultSession({
    client,
    idleMs: 1000,
    channel: "test",
    idleReason: "idle",
    beforeLock: () => { log.push("expose-end"); },
    recovery: { pending: async () => ({ pending: await pending }), end: () => { log.push("end"); } },
    supported: () => true,
    autoLock: (options) => {
      auto = options;
      return { touch: () => { touches++; }, lockEverywhere: (reason = "") => { options.lockHere(reason); }, dispose: () => {} };
    },
  });
  return { session, log, params, auto: () => auto, touches: () => touches };
}

test("each command and each opening counts as activity", async () => {
  const { session, touches } = rig();
  session.start();
  session.opened("acct");
  assert.equal(touches(), 1);
  await session.call("list" as "status", {});
  assert.equal(touches(), 2);
});

test("the first phase follows the status answer, and a failed or unsupported start is unsupported", async () => {
  for (const [answer, phase] of [[{ hasVault: true }, "locked"], [{ hasVault: false }, "unenrolled"], [new Error("no"), "unsupported"]] as const) {
    const { session } = rig({ status: answer });
    session.start();
    await new Promise((r) => setImmediate(r));
    assert.equal(session.getState().phase, phase);
  }
});

test("a lock ends the exposure, then terminates the worker, then changes the phase; a locked page is left alone", () => {
  const { session, log } = rig();
  session.start();
  session.lock("early");
  assert.equal(log.includes("terminate"), false);
  session.opened("acct");
  log.length = 0;
  session.subscribe(() => log.push(session.getState().phase));
  session.lock("why");
  assert.deepEqual(log, ["expose-end", "terminate", "locked"]);
  assert.equal(session.getState().notice, "why");
  assert.equal(session.getState().account, undefined);
});

test("a locked answer locks, another failure does not, and the auto-lock sees only an unlocked session", async () => {
  const ok = rig({ list: new VaultCallError("storage", "x") });
  ok.session.start();
  ok.session.opened("acct");
  assert.equal(ok.auto()?.isUnlocked(), true);
  await assert.rejects(ok.session.call("list" as "status", {}));
  assert.equal(ok.session.getState().phase, "unlocked");

  const locked = rig({ list: new VaultCallError("locked", "x") });
  locked.session.start();
  locked.session.opened("acct");
  await assert.rejects(locked.session.call("list" as "status", {}));
  assert.equal(locked.session.getState().phase, "locked");
  assert.equal(locked.auto()?.isUnlocked(), false);
});

test("an unlock opens the vault, and an unfinished recovery holds it back until resumed", async () => {
  const open = rig();
  await open.session.unlock("pw", "  key  ");
  assert.deepEqual(open.params[0], { password: "pw", secretKey: "key" });
  assert.equal(open.session.getState().phase, "unlocked");

  const held = rig({}, true);
  held.session.start();
  await held.session.unlock("pw");
  assert.equal(held.session.getState().phase, "locked");
  assert.deepEqual(held.session.getState().resume, { account: "acct" });
  held.session.resumed();
  assert.equal(held.session.getState().phase, "unlocked");
  assert.equal(held.log.includes("end"), true);
});

test("a lock while a recovery is held ends the vault worker and the recovery", async () => {
  const { session, log, auto } = rig({}, true);
  session.start();
  assert.equal(auto()?.isUnlocked(), false);
  await session.unlock("pw");
  assert.equal(auto()?.isUnlocked(), true);
  log.length = 0;
  session.lock("idle");
  assert.deepEqual(log, ["expose-end", "terminate", "end"]);
  assert.equal(session.getState().resume, undefined);
  session.resumed();
  assert.equal(session.getState().phase, "locked");
});

test("a lock while an unlock is under way ends the worker, and that unlock never opens the vault", async () => {
  // The worker unlocked and the recovery check is still running.
  let answer = (_: boolean): void => {};
  const checking = rig({}, new Promise<boolean>((resolve) => { answer = resolve; }));
  checking.session.start();
  const waiting = checking.session.unlock("pw");
  await new Promise((r) => setImmediate(r));
  assert.equal(checking.auto()?.isUnlocked(), true);
  checking.session.lock("idle");
  assert.deepEqual(checking.log.slice(-3), ["expose-end", "terminate", "end"]);
  answer(true);
  await assert.rejects(waiting, (e) => e instanceof VaultCallError && e.code === "locked");
  assert.deepEqual([checking.session.getState().phase, checking.session.getState().resume], ["locked", undefined]);
  // The unlock call itself has not answered.
  let refuse = (_: Error): void => {};
  const calling = rig({ unlock: new Promise((_, reject) => { refuse = reject; }) });
  calling.session.start();
  const refused = calling.session.unlock("pw");
  calling.session.lock();
  assert.equal(calling.log.filter((l) => l === "terminate").length, 1);
  refuse(new VaultCallError("locked", "x"));
  await assert.rejects(refused);
  assert.equal(calling.log.filter((l) => l === "terminate").length, 1);
  assert.equal(calling.auto()?.isUnlocked(), false);
});

test("a refused unlock leaves no worker behind, and ends an overlapping unlock that waits", async () => {
  const refused = rig({ unlock: new VaultCallError("storage", "x") });
  refused.session.start();
  await assert.rejects(refused.session.unlock("pw"));
  assert.equal(refused.log.at(-1), "terminate");
  assert.equal(refused.auto()?.isUnlocked(), false);
  let answer = (_: boolean): void => {};
  const answers: Record<string, unknown> = {};
  const overlap = rig(answers, new Promise<boolean>((resolve) => { answer = resolve; }));
  overlap.session.start();
  const first = overlap.session.unlock("pw");
  await new Promise((r) => setImmediate(r));
  answers.unlock = new VaultCallError("unlock_failed", "x");
  await assert.rejects(overlap.session.unlock("other"));
  answer(false);
  await assert.rejects(first, (e) => e instanceof VaultCallError && e.code === "locked");
  assert.notEqual(overlap.session.getState().phase, "unlocked");
});

test("a first-time recovery held open locks like an open vault, and opens only when resumed", async () => {
  const { session, log, auto } = rig({ status: { hasVault: false } });
  session.start();
  await new Promise((r) => setImmediate(r));
  session.hold("acct");
  assert.equal(session.getState().phase, "unenrolled");
  assert.equal(auto()?.isUnlocked(), true);
  session.lock("idle");
  assert.equal(log.includes("terminate"), true);
  assert.equal(session.getState().phase, "locked");
  session.resumed();
  assert.equal(session.getState().phase, "locked");
  session.hold("acct");
  session.resumed();
  assert.deepEqual([session.getState().phase, session.getState().account], ["unlocked", "acct"]);
});

test("a refused unlock opens nothing, and resumed does nothing when nothing is held", async () => {
  const { session, log } = rig({ unlock: new VaultCallError("secret_key_needed", "x") });
  await assert.rejects(session.unlock("pw"), (e) => needsSecretKey(e));
  assert.equal(needsSecretKey(new VaultCallError("unlock_failed", "x")), false);
  session.resumed();
  assert.notEqual(session.getState().phase, "unlocked");
  assert.equal(log.includes("end"), false);
});

test("every lock runs onLock after the worker is gone, and a locked page does not run it again", () => {
  const log: string[] = [];
  const session = createVaultSession({
    client: { call: async () => ({}), lock: () => { log.push("terminate"); } } as unknown as Pick<VaultClient, "call" | "lock">,
    idleMs: 1000,
    channel: "test",
    idleReason: "idle",
    onLock: () => { log.push("onLock"); },
  });
  session.opened("acct");
  session.lock("why");
  session.lock("again");
  assert.deepEqual(log, ["terminate", "onLock"]);
});
