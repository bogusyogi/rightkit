// The session's security order and refusals: what a lock does and in which order, what locks it, and what holds the vault
// back after an unlock. Offline, with a synthetic client and a synthetic auto-lock.
import { test } from "node:test";
import assert from "node:assert/strict";
import type { AutoLockOptions, LockGuardLike } from "./auto-lock.js";
import { VaultCallError, type VaultClient } from "./client.js";
import { createVaultSession } from "./session.js";

function testGuard(): LockGuardLike {
  let phase = "loading";
  let opening = 0;
  let seq = 0;
  const isUnlocked = () => phase === "unlocked" || opening > 0;
  return {
    event: () => undefined,
    phase: () => phase,
    isUnlocked,
    lockSeq: () => seq,
    sessionEvent(ev) {
      if (ev === "unsupported" && phase === "loading") phase = "unsupported";
      else if (ev === "status_locked" && phase === "loading") phase = "locked";
      else if (ev === "status_unenrolled" && phase === "loading") phase = "unenrolled";
      else if (ev === "begin_opening") opening += 1;
      else if (ev === "cancel_opening") {
        opening = Math.max(0, opening - 1);
        if (!isUnlocked()) seq += 1;
      } else if (ev === "opened") {
        opening = 0;
        phase = "unlocked";
      } else if (ev === "lock" && isUnlocked()) {
        opening = 0;
        seq += 1;
        phase = "locked";
      }
      return phase;
    },
  };
}

function rig(answers: Record<string, unknown> = {}) {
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
    guard: testGuard(),
    channel: "test",
    idleReason: "idle",
    beforeLock: () => { log.push("expose-end"); },
    supported: () => true,
    autoLock: (options) => {
      auto = options;
      return { touch: () => { touches++; }, keysHeld: () => { touches++; }, lockEverywhere: (reason = "") => { options.lockHere(reason); }, dispose: () => {} };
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

test("a refused unlock leaves no worker behind", async () => {
  const refused = rig({ unlock: new VaultCallError("storage", "x") });
  refused.session.start();
  await assert.rejects(refused.session.unlock("pw"));
  assert.equal(refused.log.at(-1), "terminate");
  assert.equal(refused.auto()?.isUnlocked(), false);
});

test("every lock runs onLock after the worker is gone, and a locked page does not run it again", () => {
  const log: string[] = [];
  const session = createVaultSession({
    client: { call: async () => ({}), lock: () => { log.push("terminate"); } } as unknown as Pick<VaultClient, "call" | "lock">,
    guard: testGuard(),
    channel: "test",
    idleReason: "idle",
    onLock: () => { log.push("onLock"); },
  });
  session.opened("acct");
  session.lock("why");
  session.lock("again");
  assert.deepEqual(log, ["terminate", "onLock"]);
});

test("a background sync pass is not activity", async () => {
  const { session, touches } = rig();
  session.start();
  session.opened("acct");
  const before = touches();
  await session.call("sync.pass", {});
  assert.equal(touches(), before);
});

test("a lock while an unlock is under way ends the worker, and that unlock never opens the vault", async () => {
  let refuse = (_: Error): void => {};
  const calling = rig({ unlock: new Promise((_, reject) => { refuse = reject; }) });
  calling.session.start();
  const refused = calling.session.unlock("pw");
  assert.equal(calling.auto()?.isUnlocked(), true);
  calling.session.lock();
  assert.equal(calling.log.filter((l) => l === "terminate").length, 1);
  refuse(new VaultCallError("locked", "x"));
  await assert.rejects(refused);
  assert.equal(calling.log.filter((l) => l === "terminate").length, 1);
  assert.equal(calling.session.getState().phase, "locked");
});
