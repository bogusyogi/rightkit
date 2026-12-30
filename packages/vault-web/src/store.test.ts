// The ciphertext store on an in-memory backend. Covers the queue rule (a queued revision keeps its row until its
// operation is acknowledged, in the same write as the queue change), refusals that leave storage untouched, and reopen.
import { test } from "node:test";
import assert from "node:assert/strict";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore, StoreError } from "./store.js";
import { type PersistDelta, type PendingOp, type StoredRevision, VAULT_FORMAT, type VaultMeta } from "./types.js";

const envelope = { n: "00ff", c: "abcd" };

const META: VaultMeta = {
  format: VAULT_FORMAT,
  vaultId: "vault_1",
  kdf: { memoryKib: 65536, iterations: 2, lanes: 1 },
  saltHex: "0011",
  suite: 1,
  file: "AAAA",
  deviceId: "dev_1",
};

function revision(id: string, bytes: number[] = [1, 2, 3]): StoredRevision {
  return { revisionId: id, itemId: "item_1", collectionId: "col_1", epoch: 1, tombstone: false, parents: [], bytes: Uint8Array.from(bytes) };
}

function queued(opId: string, revisionId: string, createdAt: number): PendingOp {
  return { opId, revisionId, attempts: 0, createdAt };
}

function delta(partial: Partial<PersistDelta>): PersistDelta {
  return { putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [], ...partial };
}

/** A store with a header, and a save of `rev_1` that is still queued. */
async function savedOnce(): Promise<{ backend: MemoryBackend; store: CiphertextStore }> {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.apply(delta({ meta: META }));
  await store.apply(delta({ putRevisions: [revision("rev_1")], enqueue: [queued("op_1", "rev_1", 1)] }));
  return { backend, store };
}

test("a save writes the row and the queue entry, and readVault returns both", async () => {
  const { backend, store } = await savedOnce();
  const vault = await store.readVault();
  assert.equal(vault?.meta.vaultId, "vault_1");
  assert.deepEqual(vault?.revisions.map((r) => r.revisionId), ["rev_1"]);
  assert.deepEqual(vault?.queue.map((p) => p.opId), ["op_1"]);
  assert.equal(backend.count("pending"), 1);
});

test("a queued revision cannot be deleted, and the refused write changes nothing", async () => {
  const { backend, store } = await savedOnce();
  const before = backend.count("revisions");
  await assert.rejects(store.apply(delta({ deleteRevisionIds: ["rev_1"] })), (e: unknown) => e instanceof StoreError && e.code === "invalid");
  assert.equal(backend.count("revisions"), before);
  assert.equal(backend.count("pending"), 1);
});

test("acknowledging an op removes its queue entry and its replaced row in one write", async () => {
  const { backend, store } = await savedOnce();
  await store.apply(delta({ putRevisions: [revision("rev_2")], enqueue: [queued("op_2", "rev_2", 2)] }));
  // rev_1 is replaced and still queued: its row stays until op_1 is acknowledged.
  assert.equal(backend.count("revisions"), 2);
  await store.apply(delta({ dequeue: ["op_1"], deleteRevisionIds: ["rev_1"] }));
  assert.equal(backend.count("revisions"), 1);
  assert.deepEqual((await store.pending()).map((p) => p.opId), ["op_2"]);
});

test("a queued revision with no stored bytes is refused before anything is written", async () => {
  const { backend, store } = await savedOnce();
  await assert.rejects(store.apply(delta({ enqueue: [queued("op_9", "rev_missing", 9)] })), StoreError);
  assert.equal(backend.count("pending"), 1);
});

test("a revision row or queue entry carrying a plaintext field is refused on write", async () => {
  const { store } = await savedOnce();
  const withTitle = { ...revision("rev_2"), title: "Bank login" } as unknown as StoredRevision;
  await assert.rejects(store.apply(delta({ putRevisions: [withTitle] })), StoreError);
  const opWithSecret = { ...queued("op_3", "rev_1", 3), secret: "hunter2" } as unknown as PendingOp;
  await assert.rejects(store.apply(delta({ enqueue: [opWithSecret] })), StoreError);
});

test("a plaintext field written straight into storage is refused on read", async () => {
  const { backend, store } = await savedOnce();
  await backend.write([{ op: "put", store: "revisions", value: { ...revision("rev_5"), username: "someone" } }]);
  await assert.rejects(store.readVault(), StoreError);
});

test("a failing write in a batch leaves every record as it was", async () => {
  const backend = new MemoryBackend();
  await backend.write([{ op: "put", store: "meta", key: "vault", value: META }]);
  await assert.rejects(backend.write([
    { op: "put", store: "revisions", value: revision("rev_1") },
    { op: "put", store: "meta", value: META },
  ]));
  assert.equal(backend.count("revisions"), 0);
});

test("a queue survives a reopen, and the acknowledgement still works after it", async () => {
  const { backend } = await savedOnce();
  const reopened = new CiphertextStore(backend);
  assert.deepEqual((await reopened.pending()).map((p) => p.revisionId), ["rev_1"]);
  await reopened.apply(delta({ dequeue: ["op_1"] }));
  assert.equal(backend.count("pending"), 0);
  assert.equal(backend.count("revisions"), 1);
});

test("two writes issued together run in order: the second sees the first's queue", async () => {
  const { backend, store } = await savedOnce();
  const results = await Promise.allSettled([
    store.apply(delta({ putRevisions: [revision("rev_2")], enqueue: [queued("op_2", "rev_2", 2)] })),
    store.apply(delta({ deleteRevisionIds: ["rev_2"] })),
  ]);
  assert.equal(results[0].status, "fulfilled");
  assert.equal(results[1].status, "rejected");
  assert.equal(backend.count("revisions"), 2);
});

test("a sync cursor round-trips and a plaintext cursor field is refused", async () => {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.setCursor({ scope: "pull", cursor: "c1" });
  assert.equal((await store.cursor("pull"))?.cursor, "c1");
  await assert.rejects(store.setCursor({ scope: "pull", cursor: "c2", title: "x" } as never), StoreError);
});

test("wipe removes every record", async () => {
  const { backend, store } = await savedOnce();
  await store.wipe();
  assert.equal(await store.readMeta(), undefined);
  assert.equal(backend.count("revisions") + backend.count("pending") + backend.count("meta"), 0);
});

test("the backend copies records in and out, so a caller never shares the stored bytes", async () => {
  const backend = new MemoryBackend();
  const bytes = Uint8Array.from([7, 7]);
  await backend.write([{ op: "put", store: "revisions", value: { ...revision("rev_1"), bytes } }]);
  bytes[0] = 0;
  const row = (await backend.get("revisions", "rev_1")) as StoredRevision;
  assert.deepEqual([...row.bytes], [7, 7]);
});
