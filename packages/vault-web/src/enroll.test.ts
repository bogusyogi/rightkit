// The enrollment rules that need no wasm and no network: the recovery order on the page (prepare once, send once, retry with
// the same entry, a bounded finish), the invitation format, and the sync origin. Offline; the core is tested in its own crate.
import { test } from "node:test";
import assert from "node:assert/strict";
import { normalizeSyncOrigin, requireSyncOrigin } from "./enroll/transport.js";
import { parseInvitation } from "./enroll/types.js";
import { RecoveryAttempt, finishRecovery, type FinishReport, type PreparedEntry } from "./enroll/recovery.js";

const ENTRY: PreparedEntry = { entryJson: '{"entry":1}', statementJson: '{"statement":1}', newVerifier: "ab".repeat(32) };

test("the entry is prepared once and sent once, and a retry after a failed unlock reuses it", async () => {
  const attempt = new RecoveryAttempt();
  let prepared = 0;
  let sent = 0;
  let unlocks = 0;
  const steps = {
    prepare: async (): Promise<PreparedEntry> => { prepared++; return ENTRY; },
    send: async (entry: PreparedEntry): Promise<void> => { sent++; assert.deepEqual(entry, ENTRY); },
    unlock: async (): Promise<string> => { unlocks++; if (unlocks === 1) throw new Error("wrong password"); return "account"; },
  };
  await assert.rejects(attempt.run(steps), /wrong password/);
  assert.equal(await attempt.run(steps), "account");
  assert.equal(prepared, 1);
  assert.equal(sent, 1);
  assert.equal(unlocks, 2);
});

test("a send that fails is retried with the same entry, without preparing a second device", async () => {
  const attempt = new RecoveryAttempt();
  let prepared = 0;
  let sends = 0;
  const steps = {
    prepare: async (): Promise<PreparedEntry> => { prepared++; return ENTRY; },
    send: async (): Promise<void> => { sends++; if (sends === 1) throw new Error("offline"); },
    unlock: async (): Promise<number> => 7,
  };
  await assert.rejects(attempt.run(steps), /offline/);
  assert.equal(await attempt.run(steps), 7);
  assert.equal(prepared, 1);
  assert.equal(sends, 2);
});

test("forget drops the prepared entry, so the next attempt prepares again", async () => {
  const attempt = new RecoveryAttempt();
  let prepared = 0;
  const steps = {
    prepare: async (): Promise<PreparedEntry> => { prepared++; return ENTRY; },
    send: async (): Promise<void> => undefined,
    unlock: async (): Promise<void> => undefined,
  };
  await attempt.run(steps);
  attempt.forget();
  await attempt.run(steps);
  assert.equal(prepared, 2);
});

test("finish stops at missing keys unless the person accepts them", async () => {
  const missing = async (): Promise<FinishReport> => ({ finished: false, missingKeys: 2, newCode: null });
  assert.deepEqual(await finishRecovery(missing, false), { kind: "missing", missingKeys: 2 });
});

test("finish goes on past missing keys once they are accepted, and returns the new code", async () => {
  const step = async (accept: boolean): Promise<FinishReport> =>
    accept ? { finished: true, missingKeys: 2, newCode: "RK-NEW" } : { finished: false, missingKeys: 2, newCode: null };
  assert.deepEqual(await finishRecovery(step, true), { kind: "newcode", newCode: "RK-NEW" });
});

test("finish is bounded: a run that never finishes reports exhausted after the step limit", async () => {
  let calls = 0;
  const step = async (): Promise<FinishReport> => { calls++; return { finished: false, missingKeys: 0, newCode: null }; };
  assert.deepEqual(await finishRecovery(step, false, 3), { kind: "exhausted" });
  assert.equal(calls, 3);
});

test("an invitation parses only in its exact format", () => {
  const slot = "a".repeat(32);
  const secret = "b".repeat(32);
  assert.deepEqual(parseInvitation(` RPI1~acct_1~${slot}~${secret} `), { account: "acct_1", slot, secret });
  assert.equal(parseInvitation(`RPI2~acct~${slot}~${secret}`), undefined);
  assert.equal(parseInvitation(`RPI1~acct~${slot}`), undefined);
  assert.equal(parseInvitation(`RPI1~acct~${"A".repeat(32)}~${secret}`), undefined);
});

test("the sync origin must be a bare https origin, lower-cased", () => {
  assert.equal(normalizeSyncOrigin("  HTTPS://Sync.Example.Test:8443 "), "https://sync.example.test:8443");
  assert.equal(normalizeSyncOrigin("http://sync.example.test"), undefined);
  assert.equal(normalizeSyncOrigin("https://sync.example.test/path"), undefined);
  assert.equal(normalizeSyncOrigin(""), undefined);
  assert.equal(normalizeSyncOrigin(undefined), undefined);
});

test("a build takes no sync origin or a bare https one, and throws the app's sentence on any other", () => {
  assert.equal(requireSyncOrigin(undefined, "bad"), "");
  assert.equal(requireSyncOrigin("  ", "bad"), "");
  assert.equal(requireSyncOrigin("https://Sync.Example.Test", "bad"), "https://sync.example.test");
  assert.throws(() => requireSyncOrigin("http://sync.example.test", "bad"), /^Error: bad$/);
});
