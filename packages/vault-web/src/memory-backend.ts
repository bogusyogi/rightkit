// An in-memory `StoreBackend` with the same contract as IndexedDB: records are copied in and out (structured clone, so a
// caller never shares bytes with the store), a key comes from the record for keyed stores, and `write` applies every
// operation or none. It is the store double the tests use, and it is exported for an app's own tests.
import { type StoreBackend, type StoreName, type StoreOp, STORE_NAMES } from "./store.js";

/** The field each store is keyed by. `meta` is keyed by an explicit key and has no field. */
const KEY_FIELD: Partial<Record<StoreName, string>> = {
  collections: "id",
  revisions: "revisionId",
  pending: "opId",
  cursors: "scope",
};

type Tables = Record<StoreName, Map<string, unknown>>;

function emptyTables(): Tables {
  return { meta: new Map(), collections: new Map(), revisions: new Map(), pending: new Map(), cursors: new Map(), sync: new Map() };
}

function keyOf(store: StoreName, value: unknown): string {
  const field = KEY_FIELD[store];
  const key = field === undefined || typeof value !== "object" || value === null ? undefined : (value as Record<string, unknown>)[field];
  if (typeof key !== "string") throw new Error("A record has no key for its store.");
  return key;
}

export class MemoryBackend implements StoreBackend {
  private tables: Tables = emptyTables();
  private turn: Promise<unknown> = Promise.resolve();

  exclusive<T>(work: () => Promise<T>): Promise<T> {
    const run = this.turn.then(work);
    this.turn = run.catch(() => undefined);
    return run;
  }

  async getAll(store: StoreName): Promise<unknown[]> {
    return [...this.tables[store].values()].map((v) => structuredClone(v));
  }

  async get(store: StoreName, key: string): Promise<unknown> {
    const value = this.tables[store].get(key);
    return value === undefined ? undefined : structuredClone(value);
  }

  /** Stage every operation on copies of the tables; swap them in only when all of them applied. */
  async write(ops: readonly StoreOp[]): Promise<void> {
    const staged: Tables = emptyTables();
    for (const name of STORE_NAMES) staged[name] = new Map(this.tables[name]);
    for (const op of ops) {
      const table = staged[op.store];
      if (op.op === "clear") {
        table.clear();
      } else if (op.op === "delete") {
        table.delete(op.key);
      } else if (op.key === undefined) {
        table.set(keyOf(op.store, op.value), structuredClone(op.value));
      } else {
        if (KEY_FIELD[op.store] !== undefined) throw new Error("A keyed store takes no explicit key.");
        table.set(op.key, structuredClone(op.value));
      }
    }
    this.tables = staged;
  }

  /** The number of records in one store. For tests. */
  count(store: StoreName): number {
    return this.tables[store].size;
  }
}
