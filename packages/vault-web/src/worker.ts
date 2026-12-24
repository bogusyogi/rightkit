// The dedicated crypto and storage worker. It owns the unlocked vault core (and so the keys), the ciphertext store and
// the decrypted search index. The UI thread talks to it only through protocol.ts. Locking is done by the UI terminating
// this worker; `lock` also disposes the core first, so a polite lock zeroes the keys before the thread dies.
//
// The app's worker entry calls `startVaultWorker` with the wasm bindings it loaded and a store backend (IndexedDB in a
// browser). Nothing here imports the wasm module or opens a database by path.
import { type CommandMap, type CommandName, LIMITS, type WorkerReady, type WorkerReply, type WorkerRequest, type WorkerStatus } from "./protocol.js";
import { CoreError, type RecoveryPrepared, type SyncAdapter, type SyncReport, type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { CiphertextStore, type StoreBackend, StoreError, staleError } from "./store.js";
import { KDF_RECOMMENDED, type ItemSummary, type PersistDelta, type SearchHit, VAULT_FORMAT } from "./types.js";
import { createSyncFetch, type SyncFetch } from "./sync-fetch.js";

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
  /** The sync server's origin, `https://host`. Without one the sync and recovery commands refuse. */
  readonly syncOrigin?: string;
  /** Makes the synchronous fetch for an origin. Injected so a test can answer without a network. */
  readonly makeSyncFetch?: (origin: string) => SyncFetch;
  /** Epoch milliseconds for the sync core's clock. Injected so a test can fix it. */
  readonly nowMs?: () => number;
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
  const nowMs = deps.nowMs ?? (() => Date.now());
  const makeSyncFetch = deps.makeSyncFetch ?? ((origin: string) => createSyncFetch(origin));

  let store: CiphertextStore | undefined;
  let core: VaultCoreAdapter | undefined;
  let account: string | undefined;
  let index: IndexRow[] = [];
  // The sync session of the open vault, opened on first use. A rollback latches until the vault is locked and unlocked.
  let sync: SyncAdapter | undefined;
  let rolledBack = false;
  let passing = false;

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
    const liveSync = sync;
    core = undefined;
    sync = undefined;
    rolledBack = false;
    try {
      liveSync?.dispose();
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

  function requireOrigin(): string {
    if (deps.syncOrigin === undefined) throw new CoreError("invalid", "Sync is not set up in this build.");
    return deps.syncOrigin;
  }

  /** This vault's sync, opened on first use after unlock from the browser's stored records. */
  async function syncFor(adapter: VaultCoreAdapter, origin: string): Promise<SyncAdapter> {
    if (sync) return sync;
    const db = await theStore();
    const meta = await db.readMeta();
    const records = await db.readSync();
    if (meta === undefined || records.deviceKeys === undefined || records.pin === undefined) {
      throw new CoreError("invalid", "This browser is not a device of an account yet.");
    }
    const opened = adapter.openSync(meta, records.deviceKeys, records.pin, records.syncState, origin);
    if (core !== adapter) {
      opened.dispose();
      throw new CoreError("locked", "The vault is locked.");
    }
    sync = opened;
    return opened;
  }

  const ROLLED_BACK = "The device list is older than one already seen. Lock and unlock the vault to try again.";

  /**
   * One sync step: one at a time, and a rollback stops the rest until the vault is locked and unlocked. The step's result
   * and its sync state are written in one storage write. A lock that lands before that write discards the step; one that
   * lands during it still leaves a write that is whole, since the state and the vault always go together.
   */
  async function syncStep<R extends SyncReport>(
    adapter: VaultCoreAdapter,
    run: (opened: SyncAdapter, fetch: SyncFetch, now: number) => R,
  ): Promise<R> {
    if (rolledBack) throw new CoreError("rollback", ROLLED_BACK);
    if (passing) throw new CoreError("busy", "A sync is already running.");
    passing = true;
    try {
      const origin = requireOrigin();
      const opened = await syncFor(adapter, origin);
      // Before the pass, so that a core which missed another tab's write sends and takes nothing.
      const current = await (await theStore()).isCurrent();
      if (core !== adapter) throw new CoreError("locked", "The vault is locked.");
      if (!current) {
        dropSession();
        throw staleError();
      }
      let report: R;
      try {
        report = run(opened, makeSyncFetch(origin), nowMs());
      } catch (error) {
        if (error instanceof CoreError && error.code === "rollback" && core === adapter) rolledBack = true;
        throw error;
      }
      if (core !== adapter) throw new CoreError("locked", "The vault locked during the sync.");
      try {
        await (await theStore()).commitSync(report.persisted, report.state);
      } catch (error) {
        // As with `persist`: the core has already taken the queue, so memory and storage must not diverge.
        if (core === adapter) dropSession();
        throw error;
      }
      if (core === adapter) rebuildIndex(adapter);
      return report;
    } finally {
      passing = false;
    }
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

    async "sync.pass"() {
      // The core reports `auth` for an unanswered sign-in too, so only an answer of 401 or 403 counts as the server's refusal.
      let serverRefused = false;
      const report = await syncStep(requireCore(), (opened, fetch, now) =>
        opened.pass((post, path, bearer, body) => {
          const reply = fetch(post, path, bearer, body);
          if (reply?.status === 401 || reply?.status === 403) serverRefused = true;
          return reply;
        }, now));
      return { status: report.status, serverRefused, roster: report.roster };
    },

    async "recovery.prepare"({ account: recoveredAccount, code, bundle, anchor, kitGeneration, password, kit }) {
      if (core) throw new CoreError("invalid", "A vault is already open.");
      bounded(password, LIMITS.passwordChars, "The password");
      bounded(code, LIMITS.recoveryChars, "The recovery code");
      bounded(kit, LIMITS.recoveryChars, "The Emergency Kit");
      bounded(bundle, LIMITS.bundleChars, "The recovery data");
      const db = await theStore();
      const started = await wasm.startRecovery(code, recoveredAccount);
      let prepared: RecoveryPrepared;
      try {
        started.acceptBundle(bundle, anchor, kitGeneration);
        prepared = started.prepare(password, kit);
      } finally {
        started.dispose();
      }
      // Written before this returns, so the entry is sent only for a browser that can finish.
      await db.beginRecovery(prepared.meta, prepared.deviceKeys, prepared.pin, prepared.record);
      return { entryJson: prepared.entryJson, statementJson: prepared.statementJson, newVerifier: prepared.newVerifier };
    },

    async "recovery.finish"({ acceptMissing }) {
      const adapter = requireCore();
      const record = (await (await theStore()).readSync()).recoveryRecord;
      if (record === undefined) throw new CoreError("invalid", "No recovery is in progress on this browser.");
      const report = await syncStep(adapter, (opened, fetch, now) => opened.finishRecovery(record, acceptMissing === true, fetch, now));
      return { finished: report.finished, missingKeys: report.missingKeys, newCode: report.newRecoveryCode };
    },

    async "recovery.saved"() {
      requireCore();
      await (await theStore()).endRecovery();
      return { ended: true };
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
