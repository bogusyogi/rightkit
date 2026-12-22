// The browser's IndexedDB as a `StoreBackend`. Opened by the crypto worker, never by the UI thread. Every `write` is one
// readwrite transaction over the stores it touches, so the rows and the queue change land together or not at all.
import { type StoreBackend, StoreError, type StoreName, type StoreOp } from "./store.js";

/** The database the app's stored vault lives in. An app that renames it changes its own data, so do not. */
export const DB_NAME = "rightpass-ciphertext";
/**
 * Version 2 adds the `sync` store. An upgrade from version 1 creates only the stores that are missing, so every record
 * of the vault survives it.
 */
export const DB_VERSION = 2;

const request = <T>(r: IDBRequest<T>): Promise<T> =>
  new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(new StoreError("unavailable", "The browser storage failed."));
  });

const finished = (tx: IDBTransaction): Promise<void> =>
  new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(new StoreError("unavailable", "The browser storage failed."));
    tx.onabort = () => reject(new StoreError("unavailable", "The browser storage failed."));
  });

/** Open (and create or upgrade) the vault database. `factory` is injected so a test can pass a fake. */
export function openIndexedDb(factory: IDBFactory, name: string = DB_NAME): Promise<StoreBackend> {
  return new Promise((resolve, reject) => {
    const open = factory.open(name, DB_VERSION);
    open.onupgradeneeded = () => {
      const db = open.result;
      const names = db.objectStoreNames;
      if (!names.contains("meta")) db.createObjectStore("meta");
      if (!names.contains("collections")) db.createObjectStore("collections", { keyPath: "id" });
      if (!names.contains("revisions")) {
        const revisions = db.createObjectStore("revisions", { keyPath: "revisionId" });
        revisions.createIndex("byItem", "itemId");
      }
      if (!names.contains("pending")) db.createObjectStore("pending", { keyPath: "opId" });
      if (!names.contains("cursors")) db.createObjectStore("cursors", { keyPath: "scope" });
      if (!names.contains("sync")) db.createObjectStore("sync");
    };
    open.onsuccess = () => resolve(new IndexedDbBackend(open.result));
    open.onerror = () => reject(new StoreError("unavailable", "The browser storage failed."));
    open.onblocked = () => reject(new StoreError("blocked", "Close the other RightPass tabs and try again."));
  });
}

class IndexedDbBackend implements StoreBackend {
  constructor(private readonly db: IDBDatabase) {}

  getAll(store: StoreName): Promise<unknown[]> {
    return request<unknown[]>(this.db.transaction(store, "readonly").objectStore(store).getAll());
  }

  get(store: StoreName, key: string): Promise<unknown> {
    return request<unknown>(this.db.transaction(store, "readonly").objectStore(store).get(key));
  }

  async write(ops: readonly StoreOp[]): Promise<void> {
    const names = [...new Set(ops.map((op) => op.store))];
    if (names.length === 0) return;
    const tx = this.db.transaction(names, "readwrite");
    const done = finished(tx);
    try {
      for (const op of ops) {
        const target = tx.objectStore(op.store);
        if (op.op === "put") {
          if (op.key === undefined) target.put(op.value);
          else target.put(op.value, op.key);
        } else if (op.op === "delete") {
          target.delete(op.key);
        } else {
          target.clear();
        }
      }
    } catch {
      // A request that throws synchronously (for example a value the browser cannot clone) does not abort the
      // transaction by itself. Abort it so the requests already queued cannot commit without the rest.
      try {
        tx.abort();
      } catch {
        // The transaction already ended; nothing queued can commit.
      }
      await done.catch(() => undefined);
      throw new StoreError("unavailable", "The browser storage failed.");
    }
    await done;
  }
}
