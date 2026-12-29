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
//
// The sync records (the sync state, this browser's sealed device keys, its roster pin and a recovery record) live in the
// `sync` store under explicit keys. A sync step writes them with the vault in one write (`syncStep`).
//
// Tab rule: every tab has its own store and its own unlocked core on the same records. One tab at a time reads the vault,
// writes it or runs a sync step (`StoreBackend.exclusive`), and each write leaves a new `generation`. A sync step replaces
// the whole vault, so it is refused as `stale` when another tab wrote after this one read: it would delete what that tab
// saved.
import {
  isEnvelope,
  isId,
  isPendingOp,
  isStoredCollection,
  isStoredRevision,
  isSyncCursor,
  isSyncPin,
  isSyncText,
  isVaultMeta,
  type Envelope,
  type PendingOp,
  type PersistDelta,
  type PersistedVault,
  type StoredCollection,
  type StoredRevision,
  type SyncCursor,
  type SyncPin,
  type VaultMeta,
} from "./types.js";

export const STORE_NAMES = ["meta", "collections", "revisions", "pending", "cursors", "sync"] as const;
export type StoreName = (typeof STORE_NAMES)[number];

/** The header's key in the `meta` store. Every other store is keyed by a field of its own records. */
export const META_KEY = "vault";

/** The keys of the `sync` store. */
export const SYNC_KEYS = {
  state: "syncState",
  deviceKeys: "deviceKeys",
  pin: "pin",
  recovery: "recoveryRecord",
  generation: "generation",
  origin: "syncOrigin",
} as const;

/** What the `sync` store holds. Each field is absent until this browser has joined, or has started a recovery. */
export interface SyncRecords {
  readonly syncState?: string;
  readonly deviceKeys?: Envelope;
  readonly pin?: SyncPin;
  readonly recoveryRecord?: string;
  readonly syncOrigin?: string;
}

/** What a sync step leaves to be stored. */
export interface SyncResult {
  readonly persisted: Omit<PersistedVault, "queue">;
  readonly state: string;
}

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
  /** Run `work` while no other tab or worker runs its own on the same storage. Not reentrant. */
  exclusive<T>(work: () => Promise<T>): Promise<T>;
}

export class StoreError extends Error {
  constructor(
    readonly code: "unavailable" | "invalid" | "blocked" | "stale",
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

function isSyncOriginValue(value: unknown): value is string {
  if (typeof value !== "string" || value.length === 0 || value.length > 256) return false;
  try {
    const parsed = new URL(value);
    return parsed.protocol === "https:" && parsed.origin === value && parsed.username === "" && parsed.password === "";
  } catch {
    return false;
  }
}

const staleError = (): StoreError => new StoreError("stale", "This vault changed in another tab. Unlock it again.");

export class CiphertextStore {
  /** Every operation runs after the one before it, so a check reads the queue the previous write left. One owner per store. */
  private chain: Promise<unknown> = Promise.resolve();
  /** The vault this store read or wrote last, and its generation then. */
  private seen: { readonly vaultId: string; readonly generation: string | undefined } | undefined;

  constructor(private readonly backend: StoreBackend) {}

  /** The vault header, or undefined when the browser holds none (enroll or recover; never recreate silently). */
  readMeta(): Promise<VaultMeta | undefined> {
    return this.serial(() => this.readMetaNow());
  }

  /** The whole stored vault, for the core to open. Undefined when there is no header. Read as one consistent pass. */
  readVault(): Promise<PersistedVault | undefined> {
    return this.alone(async () => {
      const meta = await this.readMetaNow();
      if (meta === undefined) return undefined;
      const collections = await this.backend.getAll("collections");
      const revisions = await this.backend.getAll("revisions");
      const queue = await this.readPendingNow();
      const vault = {
        meta,
        collections: collections.map((c) => check(c, isStoredCollection, "collection record")),
        revisions: revisions.map((r) => check(r, isStoredRevision, "revision")),
        queue,
      };
      this.seen = { vaultId: meta.vaultId, generation: await this.generationNow() };
      return vault;
    });
  }

  /**
   * Apply what a core operation changed, all or nothing. Every record is shape-checked before the write opens. It lands
   * beside what another tab wrote. Refused as `stale` when that tab removed or replaced the vault, or changed it since a
   * delta that carries a header was made.
   */
  apply(delta: PersistDelta): Promise<void> {
    return this.alone(async () => {
      if (delta.meta) check(delta.meta, isVaultMeta, "vault header");
      delta.putCollections.forEach((c) => check(c, isStoredCollection, "collection record"));
      delta.putRevisions.forEach((r) => check(r, isStoredRevision, "revision"));
      delta.enqueue.forEach((p) => check(p, isPendingOp, "pending operation"));
      delta.deleteRevisionIds.forEach((id) => check(id, isId, "revision id"));
      delta.dequeue.forEach((id) => check(id, isId, "operation id"));

      const held = (await this.readMetaNow())?.vaultId;
      const generation = await this.generationNow();
      const current = held === this.seen?.vaultId && generation === this.seen?.generation;
      const other = this.seen !== undefined && held !== this.seen.vaultId;
      if (delta.meta ? held !== undefined && !current : other) throw staleError();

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
      if (ops.length === 0) return;
      const written = await this.writeNext(ops);
      const vaultId = delta.meta?.vaultId ?? held;
      // A store that had missed another tab's write still has.
      if (vaultId !== undefined && (current || delta.meta)) this.seen = { vaultId, generation: written };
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

  /** The sync records of this browser. Read as one pass. */
  readSync(): Promise<SyncRecords> {
    return this.alone(async () => {
      const get = (key: string): Promise<unknown> => this.backend.get("sync", key);
      const state = await get(SYNC_KEYS.state);
      const keys = await get(SYNC_KEYS.deviceKeys);
      const pin = await get(SYNC_KEYS.pin);
      const record = await get(SYNC_KEYS.recovery);
      const origin = await get(SYNC_KEYS.origin);
      return {
        syncState: state === undefined ? undefined : check(state, isSyncText, "sync state"),
        deviceKeys: keys === undefined ? undefined : check(keys, isEnvelope, "device keys"),
        pin: pin === undefined ? undefined : check(pin, isSyncPin, "pin"),
        recoveryRecord: record === undefined ? undefined : check(record, isSyncText, "recovery record"),
        ...(origin === undefined ? {} : { syncOrigin: check(origin, isSyncOriginValue, "sync origin") }),
      };
    });
  }

  /** Persist the root device identity produced by Rust core (`meta.deviceId`, sealed `deviceKeys`, and `pin`). */
  saveOwnerClaim(meta: VaultMeta, deviceKeys: Envelope, pin: SyncPin): Promise<void> {
    return this.alone(async () => {
      check(meta, isVaultMeta, "vault header");
      check(deviceKeys, isEnvelope, "device keys");
      check(pin, isSyncPin, "pin");
      const held = await this.readMetaNow();
      if (held === undefined || held.vaultId !== meta.vaultId) throw staleError();
      const generation = await this.writeNext([
        { op: "put", store: "meta", key: META_KEY, value: meta },
        { op: "put", store: "sync", key: SYNC_KEYS.deviceKeys, value: deviceKeys },
        { op: "put", store: "sync", key: SYNC_KEYS.pin, value: pin },
      ]);
      this.seen = { vaultId: meta.vaultId, generation };
    });
  }

  /** Store the pinned bare https sync origin for this vault. Refuses replacing an already-pinned different origin. */
  setSyncOrigin(origin: string): Promise<void> {
    return this.alone(async () => {
      check(origin, isSyncOriginValue, "sync origin");
      const existing = await this.backend.get("sync", SYNC_KEYS.origin);
      if (existing !== undefined) {
        const pinned = check(existing, isSyncOriginValue, "sync origin");
        if (pinned !== origin) {
          throw new StoreError("invalid", "This vault is already pinned to another sync server.");
        }
        return;
      }
      await this.backend.write([{ op: "put", store: "sync", key: SYNC_KEYS.origin, value: origin }]);
    });
  }

  /**
   * Start a recovery on a browser that holds no vault: the header, this browser's sealed device keys, the roster pin and
   * the recovery record, in one write. Refused when a vault is already held.
   */
  beginRecovery(meta: VaultMeta, deviceKeys: Envelope, pin: SyncPin, record: string): Promise<void> {
    return this.alone(async () => {
      check(record, isSyncText, "recovery record");
      await this.begin(meta, deviceKeys, pin, [{ op: "put", store: "sync", key: SYNC_KEYS.recovery, value: record }]);
    });
  }

  /**
   * Hold the vault a pairing joined: the header, this browser's sealed device keys and the roster pin, in one write. A
   * sync pass opens from these. Refused when a vault is already held.
   */
  beginJoined(meta: VaultMeta, deviceKeys: Envelope, pin: SyncPin): Promise<void> {
    return this.alone(() => this.begin(meta, deviceKeys, pin, []));
  }

  private async begin(meta: VaultMeta, deviceKeys: Envelope, pin: SyncPin, more: readonly StoreOp[]): Promise<void> {
    check(meta, isVaultMeta, "vault header");
    check(deviceKeys, isEnvelope, "device keys");
    check(pin, isSyncPin, "pin");
    if ((await this.readMetaNow()) !== undefined) throw new StoreError("invalid", "This browser already holds a vault.");
    const generation = await this.writeNext([
      { op: "put", store: "meta", key: META_KEY, value: meta },
      { op: "put", store: "sync", key: SYNC_KEYS.deviceKeys, value: deviceKeys },
      { op: "put", store: "sync", key: SYNC_KEYS.pin, value: pin },
      ...more,
    ]);
    this.seen = { vaultId: meta.vaultId, generation };
  }

  /**
   * Run one sync step and store its result in one write: the vault as the core now holds it (its queue is empty after a
   * pass) and the sync state. Storage never holds one without the other, and no other tab writes between the start of the
   * step and that write. Refused as `stale`, before `step` runs, when another tab wrote the vault since this store read it:
   * the core does not hold what that tab saved.
   */
  syncStep<R extends SyncResult>(step: () => R): Promise<R> {
    return this.alone(async () => {
      const seen = this.seen;
      const held = (await this.readMetaNow())?.vaultId;
      if (seen === undefined || held !== seen.vaultId || (await this.generationNow()) !== seen.generation) throw staleError();
      const result = step();
      const { persisted: vault, state } = result;
      check(vault.meta, isVaultMeta, "vault header");
      vault.collections.forEach((c) => check(c, isStoredCollection, "collection record"));
      vault.revisions.forEach((r) => check(r, isStoredRevision, "revision"));
      check(state, isSyncText, "sync state");
      const ops: StoreOp[] = [
        { op: "put", store: "meta", key: META_KEY, value: vault.meta },
        { op: "clear", store: "collections" },
        { op: "clear", store: "revisions" },
        { op: "clear", store: "pending" },
      ];
      for (const c of vault.collections) ops.push({ op: "put", store: "collections", value: c });
      for (const r of vault.revisions) ops.push({ op: "put", store: "revisions", value: r });
      ops.push({ op: "put", store: "sync", key: SYNC_KEYS.state, value: state });
      this.seen = { vaultId: vault.meta.vaultId, generation: await this.writeNext(ops) };
      return result;
    });
  }

  /** Drop the recovery record: the person has the new code. */
  endRecovery(): Promise<void> {
    return this.alone(() => this.backend.write([{ op: "delete", store: "sync", key: SYNC_KEYS.recovery }]));
  }

  /**
   * True when the store holds an empty, unsynced local vault created on this browser: a header is present, there are
   * no saved revisions or queued sync operations, no sync state or pinned sync origin, no recovery in progress, and no
   * joined-device roster pin from another root.
   */
  isLocalEmptyVault(): Promise<boolean> {
    return this.alone(() => this.localEmptyNow());
  }

  /** Wipe the store only if it is still a local empty vault, in one turn, so no other tab can save an item in between. */
  wipeLocalEmptyVault(): Promise<boolean> {
    return this.alone(async () => {
      if (!(await this.localEmptyNow())) return false;
      await this.clearNow();
      return true;
    });
  }

  private async localEmptyNow(): Promise<boolean> {
    const meta = await this.readMetaNow();
    if (meta === undefined) return false;
    if ((await this.backend.get("sync", SYNC_KEYS.state)) !== undefined) return false;
    if ((await this.backend.get("sync", SYNC_KEYS.origin)) !== undefined) return false;
    if ((await this.backend.get("sync", SYNC_KEYS.recovery)) !== undefined) return false;
    const pinRaw = await this.backend.get("sync", SYNC_KEYS.pin);
    if (pinRaw !== undefined) {
      const pin = check(pinRaw, isSyncPin, "pin");
      if (pin.rootDevice !== meta.deviceId || pin.rosterSeq !== 1) return false;
    }
    if ((await this.backend.getAll("pending")).length > 0) return false;
    return (await this.backend.getAll("revisions")).length === 0;
  }

  private clearNow(): Promise<void> {
    return this.backend.write(STORE_NAMES.map((store): StoreOp => ({ op: "clear", store })));
  }

  /** Remove every record, in one write. For sign-out on a shared computer. */
  wipe(): Promise<void> {
    return this.alone(() => this.clearNow());
  }

  /** Stored collections, read and checked. Used by the vault's own readers and by tests. */
  collections(): Promise<StoredCollection[]> {
    return this.serial(async () => (await this.backend.getAll("collections")).map((c) => check(c, isStoredCollection, "collection record")));
  }

  /** Write the vault and leave a new generation. */
  private async writeNext(ops: readonly StoreOp[]): Promise<string> {
    const generation = crypto.randomUUID();
    await this.backend.write([...ops, { op: "put", store: "sync", key: SYNC_KEYS.generation, value: generation }]);
    return generation;
  }

  private async generationNow(): Promise<string | undefined> {
    const value = await this.backend.get("sync", SYNC_KEYS.generation);
    return value === undefined ? undefined : check(value, isId, "generation");
  }

  private async readMetaNow(): Promise<VaultMeta | undefined> {
    const value = await this.backend.get("meta", META_KEY);
    return value === undefined ? undefined : check(value, isVaultMeta, "vault header");
  }

  private async readPendingNow(): Promise<PendingOp[]> {
    const rows = await this.backend.getAll("pending");
    return rows.map((p) => check(p, isPendingOp, "pending operation")).sort((a, b) => a.createdAt - b.createdAt);
  }

  /** After this store's earlier operations, and while no other tab works on the vault. */
  private alone<T>(work: () => Promise<T>): Promise<T> {
    return this.serial(() => this.backend.exclusive(work));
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
