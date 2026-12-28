import assert from "node:assert/strict";
import test from "node:test";
import { MemoryBackend } from "./memory-backend.js";
import type { CommandMap, CommandName, WorkerReply, WorkerRequest } from "./protocol.js";
import { VAULT_FORMAT } from "./types.js";
import { bindVaultWasm, type VaultCoreHandle, type WasmBindings, WASM_ABI_VERSION } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";

const SIGN_KEY = "a".repeat(64);
const ROSTER_HASH = "b".repeat(64);

function makeWorkerHarness() {
  const listeners: Array<(e: MessageEvent<unknown>) => void> = [];
  const replies = new Map<number, (reply: WorkerReply) => void>();
  let seq = 0;
  let capturedOrigin = "";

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
      account: "acc_1",
      deviceId: "dev_rust_root",
      ownerRootSignKey: SIGN_KEY,
      entryJson: JSON.stringify({ seq: 1, action: "Enroll", account: "acc_1", device: "dev_rust_root", sign_key: SIGN_KEY }),
      deviceKeys: { n: "01", c: "02" },
      pin: { rootDevice: "dev_rust_root", rosterSeq: 1, rosterHash: ROSTER_HASH, generation: 0 },
    }),
    heapBytes: () => 1024,
    free: () => {},
  };

  const persisted = {
    meta: {
      format: VAULT_FORMAT,
      vaultId: "acc_1",
      kdf: { memoryKib: 65536, iterations: 3, lanes: 1 },
      saltHex: "00".repeat(16),
      rootKey: { n: "01", c: "02" },
      deviceId: "dev_initial",
    },
    collections: [],
    revisions: [],
  };

  const bindings: WasmBindings = {
    abi_version: () => WASM_ABI_VERSION,
    kdf_capacity_kib: () => 200_000,
    generate_password: () => "generated",
    VaultCore: {
      create: () => ({ core: fakeCore, resultJson: JSON.stringify({ kit: "A1-B2-C3", persisted }) }),
      open: () => fakeCore,
    },
    VaultSync: {
      open: (_core, _meta, _keys, _pin, _state, origin) => {
        capturedOrigin = origin;
        return {
          pass: () => JSON.stringify({ status: { code: "ok" }, roster: null, state: "s1", persisted }),
          finishRecovery: () => { throw new Error("unused"); },
          free: () => {},
        };
      },
    },
    RecoveryNew: { start: () => { throw new Error("unused"); } },
    vault_open_with_prf: () => fakeCore,
  };

  const backend = new MemoryBackend();
  startVaultWorker({
    scope,
    wasm: bindVaultWasm(async () => bindings),
    openBackend: async () => backend,
    makeSyncFetch: () => () => null,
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

  return { call, getCapturedOrigin: () => capturedOrigin };
}

test("vault worker prepares Rust owner claim and pins runtime syncOrigin for sync.pass", async () => {
  const { call, getCapturedOrigin } = makeWorkerHarness();

  await call("enroll", { password: "correct-horse-battery-staple" });
  const claim = await call("sync.prepare_owner_claim", {});
  assert.equal(claim.account, "acc_1");
  assert.equal(claim.deviceId, "dev_rust_root");
  assert.equal(claim.ownerRootSignKey, SIGN_KEY);

  assert.deepEqual(await call("sync.get_origin", {}), { origin: null });
  await assert.rejects(() => call("sync.set_origin", { origin: "http://evil.example" }), /bare https origin/i);

  const pinned = await call("sync.set_origin", { origin: "https://ward-sync.alice.workers.dev" });
  assert.equal(pinned.origin, "https://ward-sync.alice.workers.dev");
  assert.deepEqual(await call("sync.get_origin", {}), { origin: "https://ward-sync.alice.workers.dev" });

  await call("sync.pass", {});
  assert.equal(getCapturedOrigin(), "https://ward-sync.alice.workers.dev");
});
