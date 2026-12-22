// The ciphertext store. It holds what a vault needs to open offline and nothing else: the vault header with the wrapped
// root key, collection records with wrapped keys and sealed names, revision rows (sealed bytes plus public ids), the
// queue of pending sync operations, and sync cursors.
//
// Offline rule: the store never holds a key, a password, a Secret Key, a plaintext title, user name, origin, field or
// secret, or a search index. Every record is shape-checked against the exact fields in `types.ts` before a write opens,
// and again when it is read back, so a plaintext field added by mistake is refused in both directions.
//
// Queue rule: a revision row stays until the operation that names it is acknowledged. `apply` enforces this itself, so
// it does not rely on the core: a delete of a queued revision is refused, and so is a queued operation whose bytes are
// not stored. Each write (the rows, the queue change and any row delete) is one backend transaction, so a page that
// closes between steps sees either the old state or the new one.
import {
  isId,
  isPendingOp,
  isStoredCollection,
  isStoredRevision,
  isSyncCursor,
  isVaultMeta,
  type PendingOp,
  type PersistDelta,
  type PersistedVault,
  type StoredCollection,
  type StoredRevision,
  type SyncCursor,
  type VaultMeta,
} from "./types";

export const STORE_NAMES = ["meta", "collections", "revisions", "pending", "cursors"] as const;
export type StoreName = (typeof STORE_NAMES)[number];

/** The header's key in the `meta` store. Every other store is keyed by a field of its own records. */
export const META_KEY = "vault";

/** One change inside a write. `put` without a key is for stores keyed by a field of the record. */
export type StoreOp =
  | { readonly op: "put"; readonly store: StoreName; readonly key?: string; readonly value: unknown }
  | { readonly op: "delete"; readonly store: StoreName; readonly key: string }
  | { readonly op: "clear"; readonly store: StoreName };

/**
 * The storage a `CiphertextStore` runs on. The browser's IndexedDB is one (`idb.ts`); a test double is another
 * (`memory-backend.ts`). `write` applies every operation or none of them.
 */
export interface StoreBackend {
  getAll(store: StoreName): Promise<unknown[]>;
  /** The record under `key`, or `undefined` when there is none. */
  get(store: StoreName, key: string): Promise<unknown>;
  write(ops: readonly StoreOp[]): Promise<void>;
}

export class StoreError extends Error {
  constructor(
    readonly code: "unavailable" | "invalid" | "blocked",
    message: string,
  ) {
    super(message);
    this.name = "StoreError";
  }
}

function check<T>(value: unknown, guard: (v: unknown) => v is T, what: string): T {
  if (!guard(value)) throw new StoreError("invalid", `Refused to store or read a ${what} that is not ciphertext-only.`);
  return value;
}

export class CiphertextStore {
  /** Every operation runs after the one before it, so a check reads the queue the previous write left. One owner per store. */
  private chain: Promise<unknown> = Promise.resolve();

  constructor(private readonly backend: StoreBackend) {}

  /** The vault header, or undefined when the browser holds none (enroll or recover; never recreate silently). */
  readMeta(): Promise<VaultMeta | undefined> {
    return this.serial(() => this.readMetaNow());
  }

  /** The whole stored vault, for the core to open. Undefined when there is no header. Read as one consistent pass. */
  readVault(): Promise<PersistedVault | undefined> {
    return this.serial(async () => {
      const meta = await this.readMetaNow();
      if (meta === undefined) return undefined;
      const collections = await this.backend.getAll("collections");
      const revisions = await this.backend.getAll("revisions");
      const queue = await this.readPendingNow();
      return {
        meta,
        collections: collections.map((c) => check(c, isStoredCollection, "collection record")),
        revisions: revisions.map((r) => check(r, isStoredRevision, "revision")),
        queue,
      };
    });
  }

  /** Apply what a core operation changed, all or nothing. Every record is shape-checked before the write opens. */
  apply(delta: PersistDelta): Promise<void> {
    return this.serial(async () => {
      if (delta.meta) check(delta.meta, isVaultMeta, "vault header");
      delta.putCollections.forEach((c) => check(c, isStoredCollection, "collection record"));
      delta.putRevisions.forEach((r) => check(r, isStoredRevision, "revision"));
      delta.enqueue.forEach((p) => check(p, isPendingOp, "pending operation"));
      delta.deleteRevisionIds.forEach((id) => check(id, isId, "revision id"));
      delta.dequeue.forEach((id) => check(id, isId, "operation id"));

      // The queue as it will be once this write lands. A revision still in it keeps its row.
      const leaving = new Set(delta.dequeue);
      const remaining = new Set((await this.readPendingNow()).filter((p) => !leaving.has(p.opId)).map((p) => p.revisionId));
      for (const p of delta.enqueue) remaining.add(p.revisionId);
      for (const id of delta.deleteRevisionIds) {
        if (remaining.has(id)) throw new StoreError("invalid", "Refused to delete a revision that a queued operation still names.");
      }
      const putting = new Set(delta.putRevisions.map((r) => r.revisionId));
      for (const p of delta.enqueue) {
        if (!putting.has(p.revisionId) && (await this.backend.get("revisions", p.revisionId)) === undefined) {
          throw new StoreError("invalid", "Refused to queue a revision whose bytes are not stored.");
        }
      }

      const ops: StoreOp[] = [];
      if (delta.meta) ops.push({ op: "put", store: "meta", key: META_KEY, value: delta.meta });
      for (const c of delta.putCollections) ops.push({ op: "put", store: "collections", value: c });
      for (const r of delta.putRevisions) ops.push({ op: "put", store: "revisions", value: r });
      for (const id of delta.deleteRevisionIds) ops.push({ op: "delete", store: "revisions", key: id });
      for (const p of delta.enqueue) ops.push({ op: "put", store: "pending", value: p });
      for (const id of delta.dequeue) ops.push({ op: "delete", store: "pending", key: id });
      if (ops.length > 0) await this.backend.write(ops);
    });
  }

  /** Every queued operation, oldest first by creation time. */
  pending(): Promise<PendingOp[]> {
    return this.serial(() => this.readPendingNow());
  }

  /** The stored row of one revision, or undefined. */
  revision(revisionId: string): Promise<StoredRevision | undefined> {
    return this.serial(async () => {
      const value = await this.backend.get("revisions", revisionId);
      return value === undefined ? undefined : check(value, isStoredRevision, "revision");
    });
  }

  /** Store a sync cursor. Cursors hold opaque server positions only. */
  setCursor(cursor: SyncCursor): Promise<void> {
    return this.serial(async () => {
      check(cursor, isSyncCursor, "sync cursor");
      await this.backend.write([{ op: "put", store: "cursors", value: cursor }]);
    });
  }

  cursor(scope: string): Promise<SyncCursor | undefined> {
    return this.serial(async () => {
      const value = await this.backend.get("cursors", scope);
      return value === undefined ? undefined : check(value, isSyncCursor, "sync cursor");
    });
  }

  /** Remove every record, in one write. For sign-out on a shared computer. */
  wipe(): Promise<void> {
    return this.serial(() => this.backend.write(STORE_NAMES.map((store): StoreOp => ({ op: "clear", store }))));
  }

  /** Stored collections, read and checked. Used by the vault's own readers and by tests. */
  collections(): Promise<StoredCollection[]> {
    return this.serial(async () => (await this.backend.getAll("collections")).map((c) => check(c, isStoredCollection, "collection record")));
  }

  private async readMetaNow(): Promise<VaultMeta | undefined> {
    const value = await this.backend.get("meta", META_KEY);
    return value === undefined ? undefined : check(value, isVaultMeta, "vault header");
  }

  private async readPendingNow(): Promise<PendingOp[]> {
    const rows = await this.backend.getAll("pending");
    return rows.map((p) => check(p, isPendingOp, "pending operation")).sort((a, b) => a.createdAt - b.createdAt);
  }

  private serial<T>(work: () => Promise<T>): Promise<T> {
    const run = this.chain.then(work);
    this.chain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }
}
