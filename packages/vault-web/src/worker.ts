// The dedicated crypto and storage worker. It owns the unlocked vault core (and so the keys), the ciphertext store and
// the decrypted search index. The UI thread talks to it only through protocol.ts. Locking is done by the UI terminating
// this worker; `lock` also disposes the core first, so a polite lock zeroes the keys before the thread dies.
//
// The app's worker entry calls `startVaultWorker` with the wasm bindings it loaded and a store backend (IndexedDB in a
// browser). Nothing here imports the wasm module or opens a database by path.
import { type CommandMap, type CommandName, LIMITS, type WorkerReady, type WorkerReply, type WorkerRequest, type WorkerStatus } from "./protocol";
import { CoreError, type VaultCoreAdapter, type VaultWasm } from "./wasm";
import { CiphertextStore, type StoreBackend, StoreError } from "./store";
import { KDF_RECOMMENDED, type ItemSummary, type PersistDelta, type SearchHit, VAULT_FORMAT } from "./types";

/** The part of a dedicated worker's global scope this file uses. */
export interface VaultWorkerScope {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
}

export interface VaultWorkerDeps {
  readonly scope: VaultWorkerScope;
  /** The wasm operations, bound to the app's loader (`bindVaultWasm`). */
  readonly wasm: VaultWasm;
  /** Opens the ciphertext store. Called once, on first use. */
  readonly openBackend: () => Promise<StoreBackend>;
  /** Whole seconds. Injected so a test can fix the clock. */
  readonly nowSeconds?: () => number;
  /** A new device id for an enrolled browser. Injected so a test can fix it. */
  readonly newDeviceId?: () => string;
}

interface IndexRow {
  readonly hit: SearchHit;
  readonly haystack: string;
}

/** Start serving commands. Posts `{ ready: true }` once every handler is installed. */
export function startVaultWorker(deps: VaultWorkerDeps): void {
  const { scope, wasm } = deps;
  const nowSeconds = deps.nowSeconds ?? (() => Math.floor(Date.now() / 1000));
  const newDeviceId = deps.newDeviceId ?? (() => `dev_${crypto.randomUUID().replaceAll("-", "")}`);

  let store: CiphertextStore | undefined;
  let core: VaultCoreAdapter | undefined;
  let account: string | undefined;
  let index: IndexRow[] = [];

  async function theStore(): Promise<CiphertextStore> {
    store ??= new CiphertextStore(await deps.openBackend());
    return store;
  }

  function requireCore(): VaultCoreAdapter {
    if (!core) throw new CoreError("locked", "The vault is locked.");
    return core;
  }

  function bounded(text: string, max: number, what: string): string {
    if (text.length > max) throw new CoreError("invalid", `${what} is too long.`);
    return text;
  }

  /** Drop the keys and every decrypted structure. Safe to call twice. */
  function dropSession(): void {
    index = [];
    account = undefined;
    const live = core;
    core = undefined;
    try {
      live?.dispose();
    } catch {
      /* the thread is about to be terminated; nothing here may block the lock */
    }
  }

  function rebuildIndex(adapter: VaultCoreAdapter): void {
    const items = adapter.list();
    if (items.length > LIMITS.indexedItems) throw new CoreError("memory", "This vault has more items than the client will search.");
    index = items.map(rowOf);
  }

  function rowOf(item: ItemSummary): IndexRow {
    const origin = item.origins[0] ?? null;
    return {
      hit: { id: item.id, kind: item.kind, title: item.title.slice(0, LIMITS.titleChars), username: item.username, origin },
      haystack: [item.title, item.username ?? "", ...item.origins].join("\n").toLowerCase(),
    };
  }

  function search(query: string, limit: number): SearchHit[] {
    const terms = bounded(query, LIMITS.queryChars, "The search").toLowerCase().split(/\s+/).filter((t) => t !== "");
    const cap = Math.min(Math.max(1, limit), LIMITS.searchHits);
    const hits: SearchHit[] = [];
    for (const row of index) {
      if (terms.every((t) => row.haystack.includes(t))) {
        hits.push(row.hit);
        if (hits.length >= cap) break;
      }
    }
    return hits.sort((a, b) => a.title.localeCompare(b.title));
  }

  /** Persist before the UI hears success. If storage fails the session is dropped: memory and disk must not diverge. */
  async function persist(delta: PersistDelta): Promise<void> {
    try {
      await (await theStore()).apply(delta);
    } catch (error) {
      dropSession();
      throw error;
    }
  }

  const status = async (): Promise<WorkerStatus> => {
    const meta = await (await theStore()).readMeta();
    return { hasVault: meta !== undefined, unlocked: core !== undefined, ...(account ? { account } : {}) };
  };

  /** Install an opened core as the session, or drop it if the index cannot be built. */
  function adopt(adapter: VaultCoreAdapter, vaultId: string): void {
    try {
      rebuildIndex(adapter);
    } catch (error) {
      adapter.dispose();
      throw error;
    }
    core = adapter;
    account = vaultId;
  }

  type Handlers = { [C in CommandName]: (params: CommandMap[C]["params"]) => Promise<CommandMap[C]["result"]> };

  const handlers: Handlers = {
    status,

    async enroll({ password }) {
      if (core) throw new CoreError("invalid", "A vault is already open.");
      bounded(password, LIMITS.passwordChars, "The password");
      if (password.length === 0) throw new CoreError("invalid", "Choose a password.");
      const db = await theStore();
      // Never recreate an account silently: a browser that already holds a vault must unlock or recover it.
      if ((await db.readMeta()) !== undefined) throw new CoreError("invalid", "This browser already holds a vault.");
      const made = await wasm.createVault(password, KDF_RECOMMENDED, newDeviceId(), nowSeconds());
      const persisted = made.result.persisted;
      if (persisted.meta.format !== VAULT_FORMAT) {
        made.adapter.dispose();
        throw new CoreError("format", "The vault core wrote an unexpected format.");
      }
      try {
        await db.apply({
          meta: persisted.meta,
          putCollections: persisted.collections,
          putRevisions: persisted.revisions,
          deleteRevisionIds: [],
          enqueue: [],
          dequeue: [],
        });
      } catch (error) {
        made.adapter.dispose();
        throw error;
      }
      adopt(made.adapter, persisted.meta.vaultId);
      return { account: persisted.meta.vaultId, kit: made.result.kit };
    },

    async unlock({ password, secretKey }) {
      if (core) return status();
      bounded(password, LIMITS.passwordChars, "The password");
      const persisted = await (await theStore()).readVault();
      if (!persisted) throw new CoreError("invalid", "This browser holds no vault. Enroll first.");
      const adapter = await wasm.openVault(persisted, password, secretKey?.trim() || undefined);
      if (core) {
        adapter.dispose();
        return status();
      }
      adopt(adapter, persisted.meta.vaultId);
      return status();
    },

    async lock() {
      dropSession();
      return status();
    },

    async query_metadata({ query, limit }) {
      requireCore();
      return search(query, limit ?? LIMITS.searchHits);
    },

    async get_item({ id }) {
      return requireCore().get(id);
    },

    async collections() {
      return requireCore().collections();
    },

    async save_item({ draft, keepSecrets }) {
      const adapter = requireCore();
      bounded(draft.title, LIMITS.titleChars, "The title");
      for (const value of Object.values(draft.secrets)) bounded(value, LIMITS.secretChars, "A secret");
      // The core replaces an item's whole secret set on save, so carried-over secrets are read here, inside the worker.
      const secrets: Record<string, string> = { ...draft.secrets };
      if (draft.id !== undefined) {
        for (const name of keepSecrets ?? []) {
          if (!(name in secrets)) secrets[name] = adapter.reveal(draft.id, name);
        }
      }
      const saved = adapter.save({ ...draft, secrets }, nowSeconds());
      await persist(saved.delta);
      rebuildIndex(adapter);
      return saved.item;
    },

    async delete_item({ id }) {
      const adapter = requireCore();
      const removed = adapter.remove(id, nowSeconds());
      await persist(removed.delta);
      rebuildIndex(adapter);
      return { deleted: true };
    },

    async prepare_reveal({ id, field }) {
      return { value: requireCore().reveal(id, field) };
    },

    async totp({ id }) {
      return requireCore().totp(id, nowSeconds());
    },

    async generate({ options }) {
      return { value: await wasm.generatePassword(options) };
    },

    async acknowledge_revision({ revisionId }) {
      const adapter = requireCore();
      // The core refuses a revision that is not queued, and then nothing is written.
      await persist(adapter.acknowledge(revisionId));
      return { acknowledged: true };
    },
  };

  function describe(error: unknown): { code: string; message: string } {
    if (error instanceof CoreError || error instanceof StoreError) return { code: error.code, message: error.message };
    // Never forward an arbitrary message: it could carry vault content.
    return { code: "internal", message: "The vault worker could not complete that." };
  }

  scope.addEventListener("message", (event) => {
    const request = event.data as WorkerRequest;
    if (typeof request !== "object" || request === null || typeof request.seq !== "number" || !Object.hasOwn(handlers, request.command)) return;
    const run = handlers[request.command] as (params: unknown) => Promise<unknown>;
    void run(request.params ?? {}).then(
      (result) => scope.postMessage({ seq: request.seq, ok: true, result } satisfies WorkerReply),
      (error: unknown) => scope.postMessage({ seq: request.seq, ok: false, ...describe(error) } satisfies WorkerReply),
    );
  });

  scope.postMessage({ ready: true } satisfies WorkerReady);
}
