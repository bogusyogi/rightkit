// The worker's recovery passkey and Google / Apple commands on a fake core: what it passes in, stores and zeroes.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore } from "./store.js";
import { type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type VaultMeta } from "./types.js";

const ADDRESS = "c2VhbGVkLWFkZHJlc3M";
const META: VaultMeta = { format: VAULT_FORMAT, vaultId: "vault_1", kdf: KDF_RECOMMENDED, saltHex: "0011", suite: 1, file: "AAAA", deviceId: "dev_9" };
const OPTIONS = { rpName: "Ward", userId: "dXNlcg", userName: "Ward recovery", challenge: "Y2g", prfSalt: "ab".repeat(32) };

async function harness(wasm: Partial<VaultWasm>) {
  const backend = new MemoryBackend();
  await backend.write([{ op: "put", store: "meta", key: "vault", value: META }]);
  await new CiphertextStore(backend).setSyncOrigin(ADDRESS);
  const waiting = new Map<number, (reply: WorkerReply) => void>();
  let listener: ((event: MessageEvent<unknown>) => void) | undefined;
  const scope: VaultWorkerScope = {
    postMessage: (message) => { const reply = message as WorkerReply; waiting.get(reply.seq)?.(reply); },
    addEventListener: (_type, l) => { listener = l; },
  };
  const posted: string[][] = [];
  startVaultWorker({
    scope,
    wasm: wasm as VaultWasm,
    openBackend: async () => backend,
    signUp: {
      cloudflareClientId: "made-up",
      redirectUri: "https://ward.example.test/cloudflare",
      workerHashesJson: "{}",
      http: async (url, body) => { posted.push([url, body]); return { status: 200, body: "answer" }; },
    },
  });
  let seq = 0;
  const call = <C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<WorkerReply> =>
    new Promise((resolve) => {
      waiting.set(++seq, resolve);
      listener?.({ data: { seq, command, params } } as MessageEvent<unknown>);
    });
  const result = async <C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<unknown> => {
    const reply = await call(command, params);
    assert.equal(reply.ok, true, JSON.stringify(reply));
    return reply.ok ? reply.result : undefined;
  };
  return { call, result, backend, posted };
}

test("a recovery passkey is begun for the stored sync address, stored with its wrap, and its output zeroed", async () => {
  const asked: unknown[] = [];
  let enabled = false;
  const adapter = {
    list: () => [],
    firstDownloadDone: () => false,
    dispose: () => undefined,
    recoveryPasskeyBegin: (address: string | undefined) => { asked.push(address); return OPTIONS; },
    recoveryPasskeyFinish: (output: Uint8Array) => {
      asked.push([...output]);
      enabled = true;
      return { meta: { ...META, passkeyWrap: "{}" }, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] };
    },
    recoveryPasskeyEnabled: () => enabled,
  } as unknown as VaultCoreAdapter;
  const { call, result, backend } = await harness({ openVault: async () => adapter });

  assert.equal((await call("recovery_passkey_status", {})).ok, false, "not with the vault locked");
  await result("unlock", { password: "made up" });
  assert.deepEqual(await result("recovery_passkey_status", {}), { enabled: false });
  assert.deepEqual(await result("recovery_passkey_begin", {}), OPTIONS);
  const output = new Uint8Array(32).fill(7);
  assert.deepEqual(await result("recovery_passkey_finish", { output }), { enabled: true });
  assert.deepEqual(asked, [ADDRESS, new Array(32).fill(7)]);
  assert.deepEqual([...output], new Array(32).fill(0));
  assert.equal((await new CiphertextStore(backend).readMeta())?.passkeyWrap, "{}");
  assert.deepEqual(await result("recovery_passkey_status", {}), { enabled: true });
});

test("Google and Apple sign-in pass through the core's address, request and answer", async () => {
  const asked: unknown[][] = [];
  const redirect = { url: "https://provider.example", tabKey: "k", sealed: "s" };
  class Static {}
  const staticHandle = Object.assign(Static, {
    providerBegin: (...args: string[]) => { asked.push(args); return JSON.stringify(redirect); },
    providerReturned: (...args: string[]) => { asked.push(args); return JSON.stringify({ url: "https://a.example/login/oauth", bearer: null, body: "{}" }); },
  });
  const machine = {
    accountAnswer: (status: number, body: string) => { asked.push([status, body]); return JSON.stringify({ syncAddress: null }); },
    free: () => undefined,
  };
  const { result, posted } = await harness({
    signInStatic: async () => staticHandle as never,
    signInMachine: async () => machine as never,
  });

  assert.deepEqual(await result("sign_in_provider_begin", { provider: "apple", clientId: "c", redirectUri: "https://w.example/x" }), redirect);
  assert.deepEqual(await result("sign_in_provider_returned", { callback: "#state=1", tabKey: "k", sealed: "s" }), { syncAddress: null });
  assert.deepEqual(asked, [["apple", "c", "https://w.example/x"], ["#state=1", "k", "s"], [200, "answer"]]);
  assert.deepEqual(posted, [["https://a.example/login/oauth", "{}"]]);
});

test("recovery by passkey hands the core the bytes and zeroes them, also when it refuses", async () => {
  const seen: number[][] = [];
  const instance = {
    cfAnswer: () => undefined,
    beginOpenWithPrf: (output: Uint8Array) => { seen.push([...output]); throw new Error("refused"); },
    free: () => undefined,
  };
  const staticHandle = { cfReturned: () => JSON.stringify({ url: "https://a.example/cf", bearer: null, body: "{}" }) };
  const { call, result } = await harness({ recoveryMachine: async () => ({ staticHandle, instance }) as never });

  await result("recover_cf_returned", { query: "?code=c", tabKey: "k", sealed: "s" });
  const output = new Uint8Array(32).fill(9);
  assert.equal((await call("recover_complete", { method: "prf", output, newPassword: "made up", replace: true })).ok, false);
  assert.deepEqual(seen, [new Array(32).fill(9)]);
  assert.deepEqual([...output], new Array(32).fill(0));
});
