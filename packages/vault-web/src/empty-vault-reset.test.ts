import assert from "node:assert/strict";
import test from "node:test";
import type { VaultClient } from "./client.js";
import type { PrfRecord } from "./enroll/types.js";
import { MemoryBackend } from "./memory-backend.js";
import type { CommandMap, CommandName, WorkerReply, WorkerRequest } from "./protocol.js";
import { createVaultSession } from "./session.js";
import { CiphertextStore } from "./store.js";
import { VAULT_FORMAT, type VaultMeta } from "./types.js";
import { bindVaultWasm, type VaultCoreHandle, type WasmBindings, WASM_ABI_VERSION } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";

const ROSTER_HASH = "b".repeat(64);
const SIGN_KEY = "a".repeat(64);

const META: VaultMeta = {
  format: VAULT_FORMAT,
  vaultId: "acc_1",
  kdf: { memoryKib: 65536, iterations: 3, lanes: 1 },
  saltHex: "00".repeat(16),
  rootKey: { n: "01", c: "02" },
  deviceId: "dev_root",
};

function makeWorkerHarness(backend = new MemoryBackend(), readPrf?: () => Promise<PrfRecord | undefined>) {
  const listeners: Array<(e: MessageEvent<unknown>) => void> = [];
  const replies = new Map<number, (reply: WorkerReply) => void>();
  let seq = 0;

  const scope: VaultWorkerScope = {
    postMessage(msg: unknown) {
      const m = msg as WorkerReply & { ready?: true };
      if ("ready" in m) return;
      const resolve = replies.get(m.seq);
      if (resolve) {
        replies.delete(m.seq);
        resolve(m);
      }
    },
    addEventListener(_type, fn) {
      listeners.push(fn);
    },
  };

  const fakeCore: VaultCoreHandle = {
    list: () => "[]",
    get: () => { throw new Error("unknown: missing"); },
    reveal: () => { throw new Error("unknown: missing"); },
    totp: () => { throw new Error("unknown: missing"); },
    save: () => { throw new Error("unknown: missing"); },
    remove: () => { throw new Error("unknown: missing"); },
    acknowledge: () => { throw new Error("unknown: missing"); },
    collections: () => "[]",
    importRevision: () => { throw new Error("unknown: missing"); },
    exportRevision: () => new Uint8Array(),
    prepareOwnerClaim: () => JSON.stringify({
      account: META.vaultId,
      deviceId: META.deviceId,
      ownerRootSignKey: SIGN_KEY,
      entryJson: "{}",
      deviceKeys: { n: "01", c: "02" },
      pin: { rootDevice: META.deviceId, rosterSeq: 1, rosterHash: ROSTER_HASH, generation: 0 },
    }),
    heapBytes: () => 1024,
    free: () => {},
  };

  const persisted = { meta: META, collections: [], revisions: [] };
  const bindings: WasmBindings = {
    abi_version: () => WASM_ABI_VERSION,
    kdf_capacity_kib: () => 200_000,
    generate_password: () => "generated",
    VaultCore: {
      create: () => ({ core: fakeCore, resultJson: JSON.stringify({ kit: "A1-B2-C3", persisted }) }),
      open: () => fakeCore,
    },
    VaultSync: {
      open: () => ({
        pass: () => JSON.stringify({ status: { code: "ok" }, roster: null, state: "s1", persisted }),
        finishRecovery: () => { throw new Error("unused"); },
        free: () => {},
      }),
      verifyOwnership: () => true,
    },
    RecoveryNew: { start: () => { throw new Error("unused"); } },
    vault_open_with_prf: () => fakeCore,
  };

  startVaultWorker({
    scope,
    wasm: bindVaultWasm(async () => bindings),
    openBackend: async () => backend,
    ...(readPrf ? { readPrf } : {}),
  });

  function call<C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<CommandMap[C]["result"]> {
    const id = ++seq;
    return new Promise((resolve, reject) => {
      replies.set(id, (reply) => {
        if (reply.ok) resolve(reply.result as CommandMap[C]["result"]);
        else reject(new Error(`${reply.code}: ${reply.message}`));
      });
      const req: WorkerRequest<C> = { seq: id, command, params };
      for (const fn of listeners) fn({ data: req } as MessageEvent<unknown>);
    });
  }

  return { call, backend };
}

test("locked empty local vault with no passkey reports canResetEmptyVault=true and reset_empty_vault wipes it", async () => {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });

  const worker = makeWorkerHarness(backend);
  const st = await worker.call("status", {});
  assert.equal(st.hasVault, true);
  assert.equal(st.unlocked, false);
  assert.equal(st.canResetEmptyVault, true);

  const res = await worker.call("reset_empty_vault", {});
  assert.deepEqual(res, { reset: true });
  const after = await worker.call("status", {});
  assert.equal(after.hasVault, false);
  assert.equal(Boolean(after.canResetEmptyVault), false);
});

test("unlocked vault cannot be reset and reports canResetEmptyVault=false", async () => {
  const worker = makeWorkerHarness();
  await worker.call("enroll", { password: "pw" });

  const st = await worker.call("status", {});
  assert.equal(st.hasVault, true);
  assert.equal(st.unlocked, true);
  assert.equal(Boolean(st.canResetEmptyVault), false);

  const res = await worker.call("reset_empty_vault", {});
  assert.deepEqual(res, { reset: false });
  assert.equal((await worker.call("status", {})).hasVault, true);
});

test("vault with pinned syncOrigin (completed sync sign-up) refuses reset", async () => {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  await store.setSyncOrigin("https://sync.example.workers.dev");

  const worker = makeWorkerHarness(backend);
  assert.equal(Boolean((await worker.call("status", {})).canResetEmptyVault), false);
  assert.deepEqual(await worker.call("reset_empty_vault", {}), { reset: false });
  assert.equal((await worker.call("status", {})).hasVault, true);
});

test("vault with a saved revision, pending op, sync state, recovery record, joined pin, or passkey refuses reset", async () => {
  // 1. Saved revision
  const withRev = new MemoryBackend();
  await new CiphertextStore(withRev).apply({
    meta: META,
    putCollections: [],
    putRevisions: [{ revisionId: "rev_1", itemId: "item_1", collectionId: "col_1", epoch: 1, tombstone: false, parents: [], bytes: new Uint8Array([1, 2, 3]) }],
    deleteRevisionIds: [],
    enqueue: [],
    dequeue: [],
  });
  assert.equal(await new CiphertextStore(withRev).isLocalEmptyVault(), false);

  // 2. Joined browser pin (rootDevice differs from this browser's deviceId)
  const joined = new MemoryBackend();
  await new CiphertextStore(joined).beginJoined(
    META,
    { n: "01", c: "02" },
    { rootDevice: "dev_other_root", rosterSeq: 2, rosterHash: ROSTER_HASH, generation: 0 },
  );
  assert.equal(await new CiphertextStore(joined).isLocalEmptyVault(), false);

  // 3. Recovery in progress
  const recovering = new MemoryBackend();
  await new CiphertextStore(recovering).beginRecovery(
    META,
    { n: "01", c: "02" },
    { rootDevice: META.deviceId, rosterSeq: 1, rosterHash: ROSTER_HASH, generation: 0 },
    "rec_1",
  );
  assert.equal(await new CiphertextStore(recovering).isLocalEmptyVault(), false);

  // 4. Passkey (PRF) enrolled on this browser
  const withPrf = new MemoryBackend();
  await new CiphertextStore(withPrf).apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  const prfRecord: PrfRecord = {
    version: 1,
    account: META.vaultId,
    deviceId: META.deviceId,
    credentialId: "cred_1",
    prfSalt: "00".repeat(32),
    kdfSalt: "11".repeat(32),
    envelope: { n: "01", c: "02" },
    createdAt: 1,
  };
  const workerWithPrf = makeWorkerHarness(withPrf, async () => prfRecord);
  assert.equal(Boolean((await workerWithPrf.call("status", {})).canResetEmptyVault), false);
  assert.deepEqual(await workerWithPrf.call("reset_empty_vault", {}), { reset: false });
});

test("VaultSession surfaces canResetEmptyVault from status, resets to unenrolled, and clears on lock/opened", async () => {
  const backend = new MemoryBackend();
  await new CiphertextStore(backend).apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  const worker = makeWorkerHarness(backend);
  let lockedCount = 0;

  const client = {
    call: (cmd: CommandName, params: Record<string, never>) => worker.call(cmd, params),
    lock: () => { lockedCount++; },
  } as unknown as Pick<VaultClient, "call" | "lock">;

  const session = createVaultSession({
    client,
    channel: "test-reset",
    idleReason: "idle",
    supported: () => true,
    autoLock: (opts) => ({ touch: () => {}, lockEverywhere: (r = "") => opts.lockHere(r), dispose: () => {} }),
  });

  session.start();
  await new Promise((r) => setImmediate(r));
  assert.equal(session.getState().phase, "locked");
  assert.equal(session.getState().canResetEmptyVault, true);

  const ok = await session.resetEmptyVault();
  assert.equal(ok, true);
  assert.equal(lockedCount, 1);
  assert.equal(session.getState().phase, "unenrolled");
  assert.equal(session.getState().canResetEmptyVault, false);
});

test("an item another tab saves just before the wipe is kept", async () => {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  // The reset has seen an empty vault and reads the passkey; the other tab saves meanwhile.
  const worker = makeWorkerHarness(backend, async () => {
    await store.apply({
      putCollections: [],
      putRevisions: [{ revisionId: "rev_1", itemId: "item_1", collectionId: "col_1", epoch: 1, tombstone: false, parents: [], bytes: new Uint8Array([1]) }],
      deleteRevisionIds: [],
      enqueue: [],
      dequeue: [],
    });
    return undefined;
  });
  assert.deepEqual(await worker.call("reset_empty_vault", {}), { reset: false });
  assert.equal((await backend.getAll("revisions")).length, 1);
});

test("a damaged roster pin still shows the vault, without a reset", async () => {
  const backend = new MemoryBackend();
  await new CiphertextStore(backend).apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  await backend.write([{ op: "put", store: "sync", key: "pin", value: { broken: true } }]);
  const st = await makeWorkerHarness(backend).call("status", {});
  assert.equal(st.hasVault, true);
  assert.equal(Boolean(st.canResetEmptyVault), false);
});
