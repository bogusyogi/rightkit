// The page side of enrollment: the passkey order, the pairing driver and the two recovery stage machines. Offline, with
// synthetic workers.
import { mock, test } from "node:test";
import assert from "node:assert/strict";
import { EnrollClient } from "./enroll/client.js";
import { createPairing } from "./enroll/pairing.js";
import { enrollPrf } from "./enroll/prf.js";
import { createRecovery, createRecoveryFinishing } from "./enroll/recovery-flow.js";
import type { VaultSession } from "./session.js";

const settle = (): Promise<void> => new Promise((r) => setImmediate(r));

function rig(answer: (command: string) => unknown) {
  const log: string[] = [];
  const params: Record<string, unknown> = {};
  const call = async (command: string, p: unknown): Promise<unknown> => {
    log.push(command);
    params[command] = p;
    const out = await answer(command);
    if (out instanceof Error) throw out;
    return out;
  };
  const client = { call, stop: () => { log.push("stop"); } } as unknown as Pick<EnrollClient, "call" | "stop">;
  const session = {
    call,
    opened: (account: string) => { log.push(`opened:${account}`); },
    hold: (account: string) => { log.push(`hold:${account}`); },
    resumed: () => { log.push("resumed"); },
  } as unknown as Pick<VaultSession, "call" | "opened" | "hold" | "resumed">;
  return { client, session, log, params };
}

test("passkey enrollment verifies with a second fresh output and aborts on any failure", async () => {
  const outputs: Uint8Array<ArrayBuffer>[] = [];
  const steps = {
    password: "pw",
    secretKey: "key",
    create: async () => ({ credentialId: "cred" }),
    assert: async () => {
      const output = new Uint8Array(32);
      outputs.push(output);
      return output;
    },
  };
  const good = rig(() => ({ prfSalt: "00" }));
  await enrollPrf({
    ...steps,
    client: good.client,
    accepted: () => { good.log.push("accepted"); },
    create: async () => { good.log.push("create"); return { credentialId: "cred" }; },
  });
  assert.deepEqual(good.log, ["prf_begin", "accepted", "create", "prf_register", "prf_verify"]);
  assert.equal(outputs.length, 2);
  assert.equal((good.params["prf_register"] as { output: Uint8Array }).output, outputs[0]);
  assert.equal((good.params["prf_verify"] as { output: Uint8Array }).output, outputs[1]);

  const bad = rig((c) => (c === "prf_register" ? new Error("no") : { prfSalt: "00" }));
  await assert.rejects(enrollPrf({ ...steps, client: bad.client }), /no/);
  assert.deepEqual(bad.log, ["prf_begin", "prf_register", "prf_abort"]);
});

test("pairing polls only a waiting step, one read at a time, until it stops watching", async () => {
  mock.timers.enable({ apis: ["setInterval"] });
  try {
    let release: (v: unknown) => void = () => {};
    const { client, session, log } = rig((c) => (c === "pair_start" ? { pair: { step: "waiting_offer" } } : new Promise((r) => { release = r; })));
    const pairing = createPairing({ client, session, describe: String, pollMs: 10 });
    const off = pairing.watch();
    mock.timers.tick(30);
    assert.deepEqual(log, []);
    assert.equal(await pairing.begin("invite"), true);
    mock.timers.tick(30);
    assert.deepEqual(log, ["pair_start", "pair_poll"]);
    release({ pair: { step: "waiting_offer" } });
    await settle();
    mock.timers.tick(10);
    assert.equal(log.length, 3);
    release({ pair: { step: "waiting_offer" } });
    await settle();
    off();
    mock.timers.tick(30);
    assert.equal(log.length, 3);

    const again = pairing.watch();
    mock.timers.tick(10);
    assert.equal(log.length, 4);
    release({ pair: { step: "ready" } });
    await settle();
    mock.timers.tick(30);
    assert.equal(log.length, 4);
    again();
  } finally {
    mock.timers.reset();
  }
});

test("a failed finish re-reads the step and opens nothing; a finished one opens and stops", async () => {
  const failed = rig((c) => (c === "pair_finish" ? new Error("bad") : { pair: { step: "failed", error: "x" } }));
  const one = createPairing({ client: failed.client, session: failed.session, describe: () => "said" });
  assert.equal(await one.finish("pw", "key"), false);
  assert.deepEqual(failed.log, ["pair_finish", "status"]);
  assert.equal(one.getState().step, "failed");
  assert.equal(one.getState().error, "said");

  const good = rig(() => ({ account: "a" }));
  assert.equal(await createPairing({ client: good.client, session: good.session, describe: String }).finish("pw", " key "), true);
  assert.deepEqual(good.log, ["pair_finish", "unlock", "opened:a", "stop"]);
  assert.deepEqual(good.params["unlock"], { password: "pw", secretKey: "key" });
});

test("an unlock that fails after pairing wrote the vault stops the worker and reloads", async () => {
  const { client, session, log } = rig((c) => (c === "unlock" ? new Error("memory") : {}));
  let reloads = 0;
  await createPairing({ client, session, describe: String, reload: () => { reloads++; log.push("reload"); } }).finish("pw", "key");
  assert.equal(reloads, 1);
  assert.deepEqual(log.slice(0, 4), ["pair_finish", "unlock", "stop", "reload"]);
  assert.equal(log.some((l) => l.startsWith("opened")), false);
});

test("recovery runs its stages in order, drops the secrets and opens only after finished", async () => {
  const entry = { entryJson: "e", statementJson: "s", newVerifier: "v" };
  const { client, session, log } = rig((c) => (c === "recover_bundle" ? { bundle: "b" } : c === "recovery.prepare" ? entry : { account: "a" }));
  const recovery = createRecovery({ client, session, describe: String });
  await recovery.signIn();
  await recovery.prepare();
  recovery.finished();
  assert.deepEqual(log, []);
  recovery.set("account", "a");
  recovery.set("code", "c");
  await recovery.signIn();
  recovery.set("anchor", "root");
  recovery.set("generation", "x");
  assert.equal(recovery.getState().ready, false);
  recovery.set("generation", "2");
  await recovery.verify();
  recovery.set("password", "pw");
  recovery.set("secretKey", "key");
  await recovery.prepare();
  assert.deepEqual(log, ["recover_code", "recover_bundle", "recovery.prepare", "recover_send", "unlock", "hold:a"]);
  const { code, password, secretKey } = recovery.getState().fields;
  assert.deepEqual([code, password, secretKey], ["", "", ""]);
  recovery.finished();
  assert.deepEqual(log.slice(-2), ["stop", "resumed"]);
});

test("a recovery retry reuses the prepared entry until the password or Secret Key changes", async () => {
  const entry = { entryJson: "e", statementJson: "s", newVerifier: "v" };
  const { client, session, log } = rig((c) =>
    c === "recover_bundle" ? { bundle: "b" } : c === "recovery.prepare" ? entry : c === "unlock" ? new Error("memory") : {},
  );
  const recovery = createRecovery({ client, session, describe: String });
  recovery.set("account", "a");
  recovery.set("code", "c");
  await recovery.signIn();
  recovery.set("anchor", "root");
  recovery.set("generation", "2");
  await recovery.verify();
  recovery.set("password", "pw");
  recovery.set("secretKey", "key");
  const attempt = async (): Promise<string[]> => {
    log.length = 0;
    await recovery.prepare();
    return [...log];
  };
  const fresh = ["recovery.prepare", "recover_send", "unlock"];
  assert.deepEqual(await attempt(), fresh);
  assert.deepEqual(await attempt(), ["unlock"]);
  recovery.set("password", "pw2");
  assert.deepEqual(await attempt(), fresh);
  recovery.set("secretKey", "key2");
  assert.deepEqual(await attempt(), fresh);
});

test("recovery.saved is sent only after a new code is shown and the person confirms", async () => {
  const { session, log } = rig((c) => (c === "recovery.finish" ? { finished: true, missingKeys: 1, newCode: "new" } : { ended: true }));
  let saved = 0;
  const finishing = createRecoveryFinishing({ session, describe: String, exhaustedMessage: "gave up", onSaved: () => saved++ });
  await finishing.start();
  await finishing.start();
  await finishing.saved();
  assert.equal(finishing.getState().stage, "missing");
  assert.deepEqual(log, ["recovery.finish"]);
  await finishing.continueWithMissing();
  assert.equal(finishing.getState().newCode, "new");
  assert.equal(saved, 0);
  await finishing.saved();
  assert.equal(saved, 1);
  assert.equal(finishing.getState().newCode, "");
});

test("a finish that never completes reports the app's wording and offers no code", async () => {
  const { session } = rig(() => ({ finished: false, missingKeys: 0, newCode: null }));
  const finishing = createRecoveryFinishing({ session, describe: (e) => (e as Error).message, exhaustedMessage: "gave up", onSaved: () => {} });
  await finishing.start();
  assert.deepEqual([finishing.getState().stage, finishing.getState().error, finishing.getState().busy], ["working", "gave up", false]);
});

test("stopping the enroll worker before it is ready settles the waiting call", async () => {
  let ended = false;
  const worker = { addEventListener: () => {}, removeEventListener: () => {}, terminate: () => { ended = true; } } as unknown as Worker;
  const copy = { codes: { cancelled: "stopped" }, workerUnavailable: "none" } as unknown as ConstructorParameters<typeof EnrollClient>[0]["copy"];
  const client = new EnrollClient({ createWorker: () => worker, copy });
  const waiting = client.call("recovery_pending", {});
  client.stop();
  await assert.rejects(waiting, /stopped/);
  assert.equal(ended, true);
});

test("a stopped enroll client starts no worker to continue or end a passkey session", async () => {
  let started = 0;
  const worker = { addEventListener: () => {}, removeEventListener: () => {}, terminate: () => {} } as unknown as Worker;
  const copy = { codes: { cancelled: "stopped" }, workerUnavailable: "none" } as unknown as ConstructorParameters<typeof EnrollClient>[0]["copy"];
  const client = new EnrollClient({ createWorker: () => { started++; return worker; }, copy });
  const waiting = client.call("recovery_pending", {});
  client.stop();
  await assert.rejects(waiting, /stopped/);
  const output = new Uint8Array(32).fill(1);
  await assert.rejects(client.call("prf_register", { credentialId: "cred", output }, [output]), /stopped/);
  await assert.rejects(client.call("prf_verify", { output }, [output]), /stopped/);
  await assert.rejects(client.call("prf_abort", {}), /stopped/);
  assert.deepEqual([started, output.every((b) => b === 0)], [1, true]);
});
