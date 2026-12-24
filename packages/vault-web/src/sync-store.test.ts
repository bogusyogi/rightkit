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

  await store.commitSync({ meta: META, collections: [], revisions: [revision("rev_1")] }, "STATE-1");
  assert.equal(backend.batches.length, before + 1);
  const batch = backend.batches[backend.batches.length - 1] ?? [];
  assert.ok(batch.some((op) => op.op === "put" && op.store === "sync" && op.key === SYNC_KEYS.state));
  assert.ok(batch.some((op) => op.op === "put" && op.store === "revisions"));
  assert.equal((await store.readSync()).syncState, "STATE-1");
  assert.equal((await store.readSync()).recoveryRecord, "RECORD");

  await store.commitSync({ meta: META, collections: [], revisions: [] }, "STATE-2");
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
  await store.commitSync({ meta: META, collections: [], revisions: [revision("rev_1")] }, "STATE-1");
  backend.failWrites = true;
  await assert.rejects(store.commitSync({ meta: META, collections: [], revisions: [] }, "STATE-2"), StoreError);
  backend.failWrites = false;
  assert.equal((await store.readSync()).syncState, "STATE-1");
  assert.equal((await store.readSync()).recoveryRecord, "RECORD");
  assert.deepEqual((await store.readVault())?.revisions.map((r) => r.revisionId), ["rev_1"]);
});

/** What a tab writes when a person saves an item in it. */
const SAVED: PersistDelta = {
  putCollections: [],
  putRevisions: [revision("rev_other")],
  deleteRevisionIds: [],
  enqueue: [{ opId: "op_other", revisionId: "rev_other", attempts: 0, createdAt: 1 }],
  dequeue: [],
};

/** Two tabs that both opened the same stored vault. */
async function twoTabs(): Promise<{ backend: Backend; a: CiphertextStore; b: CiphertextStore }> {
  const backend = new Backend();
  const a = new CiphertextStore(backend);
  const b = new CiphertextStore(backend);
  await a.beginJoined(META, KEYS, PIN);
  await a.readVault();
  await b.readVault();
  return { backend, a, b };
}

const isStale = (e: unknown): boolean => e instanceof StoreError && e.code === "stale";

test("a sync step in one tab never removes what another tab saved", async () => {
  const { a, b } = await twoTabs();
  await b.apply(SAVED);
  assert.equal(await a.isCurrent(), false);
  await assert.rejects(a.commitSync({ meta: META, collections: [], revisions: [] }, "STATE-1"), isStale);
  const vault = await a.readVault();
  assert.deepEqual(vault?.queue.map((p) => p.opId), ["op_other"]);
  assert.deepEqual(vault?.revisions.map((r) => r.revisionId), ["rev_other"]);
  // It has read what the other tab saved, so its next step may replace the vault.
  await a.commitSync({ meta: META, collections: [], revisions: [revision("rev_other")] }, "STATE-1");
  assert.equal(await b.isCurrent(), false);
});

test("a save from a tab that missed another tab's write lands, and that tab still may not sync", async () => {
  const { a, b } = await twoTabs();
  await b.apply(SAVED);
  await a.apply({ ...SAVED, putRevisions: [revision("rev_mine")], enqueue: [{ opId: "op_mine", revisionId: "rev_mine", attempts: 0, createdAt: 2 }] });
  assert.deepEqual((await b.pending()).map((p) => p.opId), ["op_other", "op_mine"]);
  await assert.rejects(a.commitSync({ meta: META, collections: [], revisions: [] }, "STATE-1"), isStale);
});

test("two saves at the same moment in two tabs both land", async () => {
  const { a, b } = await twoTabs();
  await Promise.all([
    b.apply(SAVED),
    a.apply({ ...SAVED, putRevisions: [revision("rev_mine")], enqueue: [{ opId: "op_mine", revisionId: "rev_mine", attempts: 0, createdAt: 2 }] }),
  ]);
  assert.deepEqual((await a.pending()).map((p) => p.opId), ["op_other", "op_mine"]);
  // At most one of them holds everything that is stored.
  assert.equal([await a.isCurrent(), await b.isCurrent()].filter(Boolean).length <= 1, true);
});

test("a tab neither writes to a vault another tab removed nor replaces one it made", async () => {
  const { a, b } = await twoTabs();
  await b.wipe();
  await assert.rejects(a.apply(SAVED), isStale);
  await assert.rejects(a.commitSync({ meta: META, collections: [], revisions: [] }, "STATE-1"), isStale);
  assert.equal(await a.readMeta(), undefined);
  const made: PersistDelta = { ...SAVED, meta: META, putRevisions: [], enqueue: [] };
  await b.apply(made);
  await assert.rejects(a.apply({ ...made, meta: { ...META, vaultId: "vault_2" } }), isStale);
  assert.equal((await a.readMeta())?.vaultId, "vault_1");
});
