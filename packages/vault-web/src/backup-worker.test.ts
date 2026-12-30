// The worker's backup, restore and folder rename on a fake core: what it refuses, and what it tells the core.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore } from "./store.js";
import { type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type VaultMeta } from "./types.js";

const META: VaultMeta = { format: VAULT_FORMAT, vaultId: "vault_1", kdf: KDF_RECOMMENDED, saltHex: "0011", suite: 1, file: "AAAA", deviceId: "dev_9" };

function harness(backend: MemoryBackend, wasm: Partial<VaultWasm>) {
  const waiting = new Map<number, (reply: WorkerReply) => void>();
  let listener: ((event: MessageEvent<unknown>) => void) | undefined;
  const scope: VaultWorkerScope = {
    postMessage: (message) => { const reply = message as WorkerReply; waiting.get(reply.seq)?.(reply); },
    addEventListener: (_type, l) => { listener = l; },
  };
  startVaultWorker({
    scope,
    wasm: wasm as VaultWasm,
    openBackend: async () => backend,
    signUp: {
      cloudflareClientId: "made-up",
      redirectUri: "https://ward.example.test/cloudflare",
      workerHashesJson: "{}",
      http: async () => ({ status: 200, body: "answer" }),
    },
  });
  let seq = 0;
  return <C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<WorkerReply> => {
    seq += 1;
    const mine = seq;
    return new Promise((resolve) => {
      waiting.set(mine, resolve);
      listener?.({ data: { seq: mine, command, params } } as MessageEvent<unknown>);
    });
  };
}
const codeOf = (reply: WorkerReply): string => (reply.ok ? "ok" : reply.code);
const FILE = { bytes: new Uint8Array([1]), name: "made-up-backup", attachmentsLeftOut: 0 };

test("a tab that has missed what another saved writes no backup", async () => {
  const backend = new MemoryBackend();
  await backend.write([{ op: "put", store: "meta", key: "vault", value: META }]);
  let written = 0;
  const adapter = {
    list: () => [], dispose: () => undefined, firstDownloadDone: () => false,
    exportBackup: () => { written += 1; return FILE; },
  } as unknown as VaultCoreAdapter;
  const call = harness(backend, { openVault: async () => adapter });
  assert.equal(codeOf(await call("unlock", { password: "made up" })), "ok");
  assert.equal(codeOf(await call("export_backup", { password: "made up" })), "ok");
  const other = new CiphertextStore(backend);
  await other.readVault();
  await other.apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  assert.equal(codeOf(await call("export_backup", { password: "made up" })), "stale");
  assert.equal(written, 1);
});

test("one restore at a time", async () => {
  let release: () => void = () => undefined;
  let begun = 0;
  const made = { adapter: { list: () => [], dispose: () => undefined, firstDownloadDone: () => false } as unknown as VaultCoreAdapter,
    persisted: { meta: META, collections: [], revisions: [] }, report: { account: "vault_1" } };
  const call = harness(new MemoryBackend(), {
    restoreBackup: (async () => {
      begun += 1;
      await new Promise<void>((resolve) => { release = resolve; });
      return made;
    }) as unknown as VaultWasm["restoreBackup"],
  });
  const params = { bytes: new Uint8Array([1]), password: "made up" };
  const first = call("restore_backup", params);
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(codeOf(await call("restore_backup", params)), "invalid");
  release();
  assert.equal(codeOf(await first), "ok");
  assert.equal(begun, 1);
});

test("the core hears from the worker, not from the page, whether the vault syncs", async () => {
  for (const synced of [false, true]) {
    const backend = new MemoryBackend();
    await backend.write([{ op: "put", store: "meta", key: "vault", value: META }]);
    if (synced) await new CiphertextStore(backend).setSyncOrigin("c2VhbGVk");
    const asked: unknown[] = [];
    const adapter = {
      list: () => [], dispose: () => undefined, firstDownloadDone: () => false,
      manage: (action: unknown) => { asked.push(action); return { items: [], kept: 0 }; },
    } as unknown as VaultCoreAdapter;
    const call = harness(backend, { openVault: async () => adapter });
    await call("unlock", { password: "made up" });
    asked.length = 0;
    await call("manage", { action: { do: "rename_folder", id: "col_1", name: "Office", server: !synced } });
    assert.deepEqual(asked, [{ do: "rename_folder", id: "col_1", name: "Office", server: synced }]);
  }
});
