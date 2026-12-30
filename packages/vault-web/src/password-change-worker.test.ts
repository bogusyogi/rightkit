// The order of a synced password change in the worker: what the core returns is in storage before the step runs again,
// and only the core says when to run it again.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore, SYNC_KEYS } from "./store.js";
import { bindVaultWasm, type VaultCoreHandle, type VaultSyncHandle, type WasmBindings, WASM_ABI_VERSION } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { type Envelope, KDF_RECOMMENDED, type SyncPin, VAULT_FORMAT, type VaultMeta } from "./types.js";

const META: VaultMeta = { format: VAULT_FORMAT, vaultId: "vault_1", kdf: KDF_RECOMMENDED, saltHex: "0011", suite: 1, file: "AAAA", deviceId: "dev_9" };
const KEYS: Envelope = { n: "aa", c: "bb" };
const PIN: SyncPin = { rootDevice: "a".repeat(32), rosterSeq: 3, rosterHash: "cd".repeat(32), generation: 2 };
const PERSISTED = { meta: META, collections: [], revisions: [], queue: [] };

/** Answers of one change, and what storage held when each call was made. */
async function run(answers: readonly (object | Error)[]) {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.beginJoined(META, KEYS, PIN);
  await store.setSyncOrigin("c2VhbGVk");
  const held: unknown[] = [];
  let calls = 0;
  const core: VaultCoreHandle = {
    list: () => "[]", get: () => "{}", reveal: () => "", totp: () => "{}", save: () => "{}", remove: () => "{}",
    collections: () => "[]", importRevision: () => "{}", exportRevision: () => new Uint8Array(),
    openSyncAddress: () => "https://sync.example.test", heapBytes: () => 0, free: () => undefined,
  };
  const sync: VaultSyncHandle = {
    origin: () => "https://sync.example.test",
    pass: () => {
      throw new Error("unused in this test");
    },
    changePassword: () => {
      // The store's write of the step before has landed by the time the core is called again.
      held.push(peek);
      const answer = answers[calls++];
      if (answer === undefined || answer instanceof Error) throw answer ?? new Error("internal: called too often");
      return JSON.stringify({ status: { state: "idle" }, roster: null, persisted: PERSISTED, ...answer });
    },
    free: () => undefined,
  };
  let peek: unknown;
  const write = backend.write.bind(backend);
  backend.write = async (ops) => {
    await write(ops);
    peek = await backend.get("sync", SYNC_KEYS.state);
  };
  const bindings: WasmBindings = {
    abi_version: () => WASM_ABI_VERSION,
    kdf_capacity_kib: () => 64 * 1024,
    generate_password: () => "generated",
    VaultCore: {
      create: () => {
        throw new Error("unused in this test");
      },
      openAt: () => core,
    },
    VaultSync: { open: () => sync },
    vault_open_with_prf: () => core,
  };
  const waiting = new Map<number, (reply: WorkerReply) => void>();
  let listener: ((event: MessageEvent<unknown>) => void) | undefined;
  const scope: VaultWorkerScope = {
    postMessage: (message: unknown) => {
      const id = (message as { seq?: unknown }).seq;
      if (typeof id === "number") waiting.get(id)?.(message as WorkerReply);
    },
    addEventListener: (_type, added) => {
      listener = added;
    },
  };
  startVaultWorker({ scope, wasm: bindVaultWasm(async () => bindings), openBackend: async () => backend, makeSyncFetch: () => () => null });
  let seq = 0;
  const call = <C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<WorkerReply> => {
    const id = ++seq;
    const reply = new Promise<WorkerReply>((resolve) => waiting.set(id, resolve));
    listener?.({ data: { seq: id, command, params } } as unknown as MessageEvent<unknown>);
    return reply;
  };
  assert.equal((await call("unlock", { password: "made up" })).ok, true);
  const reply = await call("change_password", { currentPassword: "made up", newPassword: "also made up" });
  const after = await call("query_metadata", { query: "" });
  return { reply, held, calls, stored: await backend.get("sync", SYNC_KEYS.state), unlocked: after.ok };
}

test("each step's vault is stored before the core is asked for the next one", async () => {
  const { reply, held, calls, stored } = await run([
    { state: "PREPARED", more: true },
    { state: "COMMITTED", password_changed: true, sync_owed: true },
  ]);
  assert.equal(calls, 2);
  assert.equal(held[1], "PREPARED");
  assert.equal(stored, "COMMITTED");
  assert.deepEqual(reply.ok && reply.result, { changed: true, passwordChanged: true, syncOwed: true });
});

test("a second step that fails leaves the first one stored and the vault open", async () => {
  const { reply, stored, unlocked } = await run([{ state: "PREPARED", more: true }, new Error("sync: not confirmed yet")]);
  assert.equal(reply.ok, false);
  assert.equal(stored, "PREPARED");
  assert.equal(unlocked, true);
});
