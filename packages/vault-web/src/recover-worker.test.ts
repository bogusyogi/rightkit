// Recovery and sign-in in a browser that already holds a vault: what is asked first, and what is replaced.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type VaultMeta } from "./types.js";

const meta = (vaultId: string, file: string): VaultMeta => ({ format: VAULT_FORMAT, vaultId, kdf: KDF_RECOMMENDED, saltHex: "0011", suite: 1, file, deviceId: "dev_9" });
const ENVELOPE = { n: "AAAA", c: "AAAA" };
const PIN = { rootDevice: "dev_1", rosterSeq: 1, rosterHash: "ab".repeat(32), generation: 0 };

async function harness(held: boolean) {
  const backend = new MemoryBackend();
  if (held) await backend.write([{ op: "put", store: "meta", key: "vault", value: meta("vault_1", "T0xE") }]);
  const sent: string[] = [];
  const adapter = { list: () => [], dispose: () => undefined, unshownRecoveryCode: () => undefined } as unknown as VaultCoreAdapter;
  const recovery = {
    cfAnswer: () => undefined,
    beginOpenWithCode: () => JSON.stringify({ done: false, request: { url: "https://w.example/rotate", bearer: null, body: "{}" } }),
    stepOpen: () => JSON.stringify({ done: true }),
    free: () => undefined,
  };
  const wasm = {
    recoveryMachine: async () => ({ instance: recovery, staticHandle: { cfConsent: () => JSON.stringify({ url: "u", tabKey: "k", sealed: "s" }), cfReturned: () => JSON.stringify({ url: "https://a.example/prove", bearer: null, body: "{}" }) } }),
    signInMachine: async () => ({ sessionRequest: () => JSON.stringify({ url: "https://a.example/session", bearer: null, body: "{}", withSession: true }), sessionAnswer: () => JSON.stringify({ state: "with_vault", email: "a@example.com", syncAddress: "https://w.example" }), challengeRequest: () => JSON.stringify({ url: "https://w.example/challenge", bearer: "t", body: "{}" }), free: () => undefined }),
    takeSignedUp: async () => ({ adapter, meta: meta("vault_1", "TkVX"), deviceKeys: ENVELOPE, pin: PIN, newRecoveryCode: "RPR1-NEW" }),
  };
  const waiting = new Map<number, (reply: WorkerReply) => void>();
  let listener: ((event: MessageEvent<unknown>) => void) | undefined;
  const scope: VaultWorkerScope = {
    postMessage: (message) => { const reply = message as WorkerReply; waiting.get(reply.seq)?.(reply); },
    addEventListener: (_type, l) => { listener = l; },
  };
  startVaultWorker({
    scope,
    wasm: wasm as unknown as VaultWasm,
    openBackend: async () => backend,
    signUp: { cloudflareClientId: "c", redirectUri: "https://ward.example.test/start", workerHashesJson: "{}", http: async (url) => { sent.push(url); return { status: 200, body: "{}" }; } },
  });
  let seq = 0;
  const call = <C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<WorkerReply> =>
    new Promise((resolve) => { waiting.set(++seq, resolve); listener?.({ data: { seq, command, params } } as MessageEvent<unknown>); });
  const file = async () => ((await backend.get("meta", "vault")) as VaultMeta | undefined)?.file;
  return { call, backend, sent, file };
}

const RESET = { method: "code", secret: "RPR1-OLD", newPassword: "a new made up master" } as const;

test("recovery over a held vault is refused before the server hears of it, and says what would be lost", async () => {
  const { call, sent, file } = await harness(true);
  await call("recover_cf_consent", {});
  const local = await call("recover_local", {});
  assert.deepEqual(local.ok && local.result, { holdsVault: true, unsent: 0 });
  const refused = await call("recover_complete", RESET);
  assert.equal(refused.ok, false);
  assert.equal(!refused.ok && refused.code, "conflict");
  assert.deepEqual(sent, []);
  assert.equal(await file(), "T0xE");
});

test("on the person's yes the recovered vault takes the place of the held one and the new code is returned", async () => {
  const { call, sent, file } = await harness(true);
  await call("recover_cf_consent", {});
  const done = await call("recover_complete", { ...RESET, replace: true });
  assert.equal(done.ok, true, JSON.stringify(done));
  // No sync address is stored here, so the first pass cannot run; the answer still arrives.
  assert.equal(done.ok && (done.result as { newRecoveryCode: string }).newRecoveryCode, "RPR1-NEW");
  assert.deepEqual(sent, ["https://w.example/rotate"]);
  assert.equal(await file(), "TkVX");
});

test("signing in where a vault is held joins no second device", async () => {
  const { call, sent } = await harness(true);
  await call("sign_in_session", {});
  const refused = await call("sign_in_prove", { password: "made up" });
  assert.equal(!refused.ok && refused.code, "conflict");
  assert.deepEqual(sent, ["https://a.example/session"]);
});
