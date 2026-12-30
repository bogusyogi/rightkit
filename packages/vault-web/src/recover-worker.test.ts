// Recovery and sign-in in a browser that already holds a vault: what is asked first, and what is replaced.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore } from "./store.js";
import { type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type VaultMeta } from "./types.js";

const meta = (vaultId: string, file: string): VaultMeta => ({ format: VAULT_FORMAT, vaultId, kdf: KDF_RECOMMENDED, saltHex: "0011", suite: 1, file, deviceId: "dev_9" });
const ENVELOPE = { n: "AAAA", c: "AAAA" };
const PIN = { rootDevice: "dev_1", rosterSeq: 1, rosterHash: "ab".repeat(32), generation: 0 };

async function harness(held: "vault_1" | "vault_2" | undefined, backend = new MemoryBackend(), machines: { recovery?: object; signIn?: object } = {}) {
  if (held !== undefined) await backend.write([
    { op: "put", store: "meta", key: "vault", value: meta(held, "T0xE") },
    { op: "put", store: "sync", key: "syncState", value: "b2xk" },
  ]);
  const sent: string[] = [];
  const adapter = { list: () => [], dispose: () => undefined, unshownRecoveryCode: () => undefined } as unknown as VaultCoreAdapter;
  const recovery = {
    accountId: () => "vault_1",
    cfAnswer: () => undefined,
    beginOpenWithCode: () => JSON.stringify({ done: false, request: { url: "https://w.example/rotate", bearer: null, body: "{}" } }),
    stepOpen: () => JSON.stringify({ done: true }),
    free: () => undefined,
    ...machines.recovery,
  };
  const wasm = {
    recoveryMachine: async () => ({ instance: recovery, staticHandle: { cfConsent: () => JSON.stringify({ url: "u", tabKey: "k", sealed: "s" }), cfReturned: () => JSON.stringify({ url: "https://a.example/prove", bearer: null, body: "{}" }) } }),
    signInMachine: async () => ({ sessionRequest: () => JSON.stringify({ url: "https://a.example/session", bearer: null, body: "{}", withSession: true }), sessionAnswer: () => JSON.stringify({ state: "with_vault", email: "a@example.com", syncAddress: "https://w.example" }), challengeRequest: () => JSON.stringify({ url: "https://w.example/challenge", bearer: "t", body: "{}" }), free: () => undefined, ...machines.signIn }),
    takeSignedUp: async () => ({ adapter, meta: meta("vault_1", "TkVX"), deviceKeys: ENVELOPE, pin: PIN, address: "YWRkcmVzcw", newRecoveryCode: "RPR1-NEW" }),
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
  const { call, sent, file } = await harness("vault_1");
  await call("recover_cf_consent", {});
  const local = await call("recover_local", {});
  // Never synced here, so all of it may be lost.
  assert.deepEqual(local.ok && local.result, { held: { otherAccount: false, synced: false, unsent: true } });
  const refused = await call("recover_complete", RESET);
  assert.equal(refused.ok, false);
  assert.equal(!refused.ok && refused.code, "conflict");
  assert.deepEqual(sent, []);
  assert.equal(await file(), "T0xE");
});

test("on the person's yes the recovered vault takes the place of the held one and the new code is returned", async () => {
  const { call, backend, sent, file } = await harness("vault_1");
  await call("recover_cf_consent", {});
  const done = await call("recover_complete", { ...RESET, replace: true });
  assert.equal(done.ok, true, JSON.stringify(done));
  // The fake core cannot sync, so the first pass fails; the answer still arrives.
  assert.deepEqual(done.ok && done.result, { account: "vault_1", newRecoveryCode: "RPR1-NEW", stored: true, codeActive: false });
  assert.equal(await backend.get("sync", "syncState"), undefined, "nothing of the old vault stays");
  assert.equal(await backend.get("sync", "syncOrigin"), "YWRkcmVzcw");
  assert.deepEqual(sent, ["https://w.example/rotate"]);
  assert.equal(await file(), "TkVX");
});

test("signing in where a vault is held joins no second device", async () => {
  const { call, sent } = await harness("vault_1");
  await call("sign_in_session", {});
  const refused = await call("sign_in_prove", { password: "made up" });
  assert.equal(!refused.ok && refused.code, "conflict");
  assert.deepEqual(sent, ["https://a.example/session"]);
});

test("a vault of someone else is named as such", async () => {
  const { call } = await harness("vault_2");
  await call("recover_cf_consent", {});
  const local = await call("recover_local", {});
  assert.equal(local.ok && (local.result as { held: { otherAccount: boolean } }).held.otherAccount, true);
});

test("when the browser cannot keep the vault the old one stays whole and no code is shown that never works", async () => {
  const backend = new MemoryBackend();
  const { call, file } = await harness("vault_1", backend);
  await call("recover_cf_consent", {});
  const write = backend.write.bind(backend);
  backend.write = async () => { throw new Error("disk full"); };
  const done = await call("recover_complete", { ...RESET, replace: true });
  backend.write = write;
  assert.deepEqual(done.ok && done.result, { account: "vault_1", newRecoveryCode: "", stored: false, codeActive: false });
  assert.equal(await file(), "T0xE");
  assert.equal((await call("forget_vault", {})).ok, true);
  assert.equal(await file(), undefined);
});

test("a change counts as unsent until a sync that sent everything", async () => {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  const delta = (file: string) => ({ meta: meta("vault_1", file), putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  const step = (status: object) => store.syncStep(() => ({ persisted: { meta: meta("vault_1", "TkVX"), collections: [], revisions: [] }, state: "c3RhdGU", ...status }));
  const unsent = async () => (await store.held())?.unsent;
  await store.apply(delta("T0xE"));
  assert.equal(await unsent(), true);
  await step({});
  assert.equal(await unsent(), true);
  await step({ sent: false });
  assert.equal(await unsent(), true);
  await step({ sent: true });
  assert.equal(await unsent(), false);
  await store.apply(delta("T0xF"));
  assert.equal(await unsent(), true);
});

test("a vault removed in one tab is not written back by another", async () => {
  const backend = new MemoryBackend();
  const [here, there] = [new CiphertextStore(backend), new CiphertextStore(backend)];
  const delta = (file: string) => ({ meta: meta("vault_1", file), putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  await here.apply(delta("T0xE"));
  await there.readVault();
  await here.wipe();
  await assert.rejects(there.apply(delta("TkVX")), { code: "stale" });
  assert.equal(await here.held(), undefined);
  // The tab that removed it may start a new one.
  await here.apply(delta("TkVX"));
  assert.equal((await here.held())?.vaultId, "vault_1");
});

test("a refused recovery code reaches the page by its code, and nothing else of the error does", async () => {
  for (const [thrown, code] of [
    ["recovery_code_missing: no code in that text", "recovery_code_missing"],
    ["recovery_codes_differ: two codes", "recovery_codes_differ"],
    ["recovery_invalid: not this vault's", "recovery_invalid"],
    ["made_up_code: something held", "internal"],
    ["something held", "internal"],
  ] as const) {
    const { call } = await harness(undefined, new MemoryBackend(), { recovery: { beginOpenWithCode: () => { throw new Error(thrown); } } });
    await call("recover_cf_consent", {});
    const refused = await call("recover_complete", RESET);
    assert.equal(!refused.ok && refused.code, code);
    assert.ok(!refused.ok && !refused.message.includes("held") && !refused.message.includes("codes"), thrown);
  }
});

test("a sign-in says why the master password step failed", async () => {
  const refuses = { challengeAnswer: () => { throw new Error("sign_in: not accepted"); } };
  for (const [failure, code] of [["wrong_master_password", "wrong_master_password"], ["server_unreachable", "server_unreachable"], [undefined, "sign_in"]] as const) {
    const { call } = await harness(undefined, new MemoryBackend(), { signIn: { ...refuses, failure: () => failure } });
    await call("sign_in_session", {});
    const refused = await call("sign_in_prove", { password: "made up" });
    assert.equal(!refused.ok && refused.code, code);
  }
});
