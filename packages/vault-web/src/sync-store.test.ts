// The sync records in the store: a recovery's one write, a sync step's one write with the vault and the state, and the
// refusals that leave storage as it was.
import { test } from "node:test";
import assert from "node:assert/strict";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore, type StoreOp, StoreError, SYNC_KEYS } from "./store.js";
import { type Envelope, KDF_RECOMMENDED, type PersistDelta, type StoredRevision, type SyncPin, VAULT_FORMAT, type VaultMeta } from "./types.js";

const META: VaultMeta = {
  format: VAULT_FORMAT,
  vaultId: "vault_1",
  kdf: KDF_RECOMMENDED,
  saltHex: "0011",
  rootKey: { n: "00", c: "00" },
  deviceId: "dev_1",
};
const KEYS: Envelope = { n: "aa", c: "bb" };
const PIN: SyncPin = { rootDevice: "a".repeat(32), rosterSeq: 3, rosterHash: "cd".repeat(32), generation: 2 };

/** A backend that counts its writes and can be made to fail them. */
class Backend extends MemoryBackend {
  readonly batches: (readonly StoreOp[])[] = [];
  failWrites = false;

  override async write(ops: readonly StoreOp[]): Promise<void> {
    if (this.failWrites) throw new StoreError("unavailable", "The browser storage failed.");
    this.batches.push(ops);
    await super.write(ops);
  }
}

function revision(id: string): StoredRevision {
  return { revisionId: id, itemId: "item_1", collectionId: "col_1", epoch: 1, tombstone: false, parents: [], bytes: Uint8Array.from([1, 2]) };
}

test("a recovery writes the header, the device keys, the pin and the record in one write", async () => {
  const backend = new Backend();
  const store = new CiphertextStore(backend);
  await store.beginRecovery(META, KEYS, PIN, "RECORD");
  assert.equal(backend.batches.length, 1);
  const sync = await store.readSync();
  assert.equal(sync.recoveryRecord, "RECORD");
  assert.deepEqual(sync.deviceKeys, KEYS);
  assert.deepEqual(sync.pin, PIN);
  assert.equal((await store.readMeta())?.vaultId, "vault_1");
});

test("a second recovery is refused once a vault is held, and the refusal writes nothing", async () => {
  const backend = new Backend();
  const store = new CiphertextStore(backend);
  await store.beginRecovery(META, KEYS, PIN, "RECORD");
  await assert.rejects(store.beginRecovery(META, KEYS, PIN, "OTHER"), (e: unknown) => e instanceof StoreError && e.code === "invalid");
  assert.equal((await store.readSync()).recoveryRecord, "RECORD");
  assert.equal(backend.batches.length, 1);
});

test("a sync record with a plaintext field is refused before anything is written", async () => {
  const backend = new Backend();
  const store = new CiphertextStore(backend);
  await assert.rejects(store.beginRecovery(META, { ...KEYS, title: "Bank" } as unknown as Envelope, PIN, "RECORD"), StoreError);
  await assert.rejects(store.beginRecovery(META, KEYS, { ...PIN, password: "x" } as unknown as SyncPin, "RECORD"), StoreError);
  assert.equal(backend.batches.length, 0);
  assert.equal(await store.readMeta(), undefined);
});

test("a failed recovery write leaves no header and no record behind", async () => {
  const backend = new Backend();
  backend.failWrites = true;
  const store = new CiphertextStore(backend);
  await assert.rejects(store.beginRecovery(META, KEYS, PIN, "RECORD"), StoreError);
  backend.failWrites = false;
  assert.equal(await store.readMeta(), undefined);
  assert.equal((await store.readSync()).recoveryRecord, undefined);
});

test("a sync step writes the state and the whole vault in one write, and the recovery record stays until it is ended", async () => {
  const backend = new Backend();
  const store = new CiphertextStore(backend);
  await store.beginRecovery(META, KEYS, PIN, "RECORD");
  const before = backend.batches.length;

  await store.syncStep(() => ({ persisted: { meta: META, collections: [], revisions: [revision("rev_1")] }, state: "STATE-1" }));
  assert.equal(backend.batches.length, before + 1);
  const batch = backend.batches[backend.batches.length - 1] ?? [];
  assert.ok(batch.some((op) => op.op === "put" && op.store === "sync" && op.key === SYNC_KEYS.state));
  assert.ok(batch.some((op) => op.op === "put" && op.store === "revisions"));
  assert.equal((await store.readSync()).syncState, "STATE-1");
  assert.equal((await store.readSync()).recoveryRecord, "RECORD");

  await store.syncStep(() => ({ persisted: { meta: META, collections: [], revisions: [] }, state: "STATE-2" }));
  assert.equal((await store.readSync()).syncState, "STATE-2");
  assert.equal((await store.readSync()).recoveryRecord, "RECORD");
  await store.endRecovery();
  assert.equal((await store.readSync()).recoveryRecord, undefined);
  assert.equal((await store.readVault())?.revisions.length, 0);
});

test("a failed sync write leaves the previous state and vault as they were", async () => {
  const backend = new Backend();
  const store = new CiphertextStore(backend);
  await store.beginRecovery(META, KEYS, PIN, "RECORD");
  await store.syncStep(() => ({ persisted: { meta: META, collections: [], revisions: [revision("rev_1")] }, state: "STATE-1" }));
  backend.failWrites = true;
  await assert.rejects(store.syncStep(() => ({ persisted: { meta: META, collections: [], revisions: [] }, state: "STATE-2" })), StoreError);
  backend.failWrites = false;
  assert.equal((await store.readSync()).syncState, "STATE-1");
  assert.equal((await store.readSync()).recoveryRecord, "RECORD");
  assert.deepEqual((await store.readVault())?.revisions.map((r) => r.revisionId), ["rev_1"]);
});

/** What a tab writes when a person saves an item in it. */
function saved(name: string, createdAt: number): PersistDelta {
  return {
    putCollections: [],
    putRevisions: [revision(`rev_${name}`)],
    deleteRevisionIds: [],
    enqueue: [{ opId: `op_${name}`, revisionId: `rev_${name}`, attempts: 0, createdAt }],
    dequeue: [],
  };
}

/** A step of a core that holds these revisions and sent whatever it had queued. */
const stepWith = (...names: string[]) => () => ({
  persisted: { meta: META, collections: [], revisions: names.map((name) => revision(`rev_${name}`)) },
  state: "STATE-1",
});

/** Two tabs that both opened the same stored vault. */
async function twoTabs(): Promise<{ backend: Backend; a: CiphertextStore; b: CiphertextStore }> {
  const backend = new Backend();
  const a = new CiphertextStore(backend);
  const b = new CiphertextStore(backend);
  await a.beginJoined(META, KEYS, PIN);
  await b.readVault();
  return { backend, a, b };
}

const isStale = (e: unknown): boolean => e instanceof StoreError && e.code === "stale";

test("a sync step in one tab does not run while it misses what another tab saved", async () => {
  const { a, b } = await twoTabs();
  await b.apply(saved("other", 1));
  let ran = false;
  await assert.rejects(a.syncStep(() => { ran = true; return stepWith()(); }), isStale);
  assert.equal(ran, false);
  const vault = await a.readVault();
  assert.deepEqual(vault?.queue.map((p) => p.opId), ["op_other"]);
  assert.deepEqual(vault?.revisions.map((r) => r.revisionId), ["rev_other"]);
  // It has read what the other tab saved, so its step may replace the vault now. The other tab has to read first.
  await a.syncStep(stepWith("other"));
  await assert.rejects(b.syncStep(stepWith()), isStale);
});

test("a save made in another tab during a sync step waits for it and survives it", async () => {
  const { a, b } = await twoTabs();
  let save: Promise<void> | undefined;
  await a.syncStep(() => {
    save = b.apply(saved("other", 1));
    return stepWith("mine")();
  });
  await save;
  const vault = await a.readVault();
  assert.deepEqual(vault?.revisions.map((r) => r.revisionId), ["rev_mine", "rev_other"]);
  assert.deepEqual(vault?.queue.map((p) => p.opId), ["op_other"]);
});

test("a tab that missed another tab's write may save, and still may not sync", async () => {
  const { a, b } = await twoTabs();
  await b.apply(saved("other", 1));
  await a.apply(saved("mine", 2));
  assert.deepEqual((await b.pending()).map((p) => p.opId), ["op_other", "op_mine"]);
  await assert.rejects(a.syncStep(stepWith("mine")), isStale);
});

test("a tab neither revives a vault another tab removed nor writes into the next one", async () => {
  const { backend, a, b } = await twoTabs();
  await b.wipe();
  await assert.rejects(a.apply(saved("late", 1)), isStale);
  await assert.rejects(a.syncStep(stepWith()), isStale);
  assert.equal(backend.count("meta"), 0);
  const next = { ...META, vaultId: "vault_2" };
  const made: PersistDelta = { meta: next, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] };
  await b.apply(made);
  await assert.rejects(a.apply(saved("late", 1)), isStale);
  await assert.rejects(a.apply({ ...made, meta: META }), isStale);
  assert.equal((await a.readMeta())?.vaultId, "vault_2");
  assert.equal(backend.count("revisions"), 0);
});

test("a vault stored before generations existed is not revived after a wipe either", async () => {
  const backend = new Backend();
  await backend.write([{ op: "put", store: "meta", key: "vault", value: META }]);
  const a = new CiphertextStore(backend);
  await a.readVault();
  await new CiphertextStore(backend).wipe();
  await assert.rejects(a.syncStep(stepWith()), isStale);
  assert.equal(backend.count("meta"), 0);
});
