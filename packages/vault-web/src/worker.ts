// The dedicated crypto and storage worker. It owns the unlocked vault core (and so the keys), the ciphertext store and
// the decrypted search index. The UI thread talks to it only through protocol.ts. Locking is done by the UI terminating
// this worker; `lock` also disposes the core first, so a polite lock zeroes the keys before the thread dies.
//
// The app's worker entry calls `startVaultWorker` with the wasm bindings it loaded and a store backend (IndexedDB in a
// browser). Nothing here imports the wasm module or opens a database by path.
import { type CommandMap, type CommandName, LIMITS, type WorkerReady, type WorkerReply, type WorkerRequest, type WorkerStatus } from "./protocol.js";
import { CoreError, type RecoveryPrepared, type SyncAdapter, type SyncReport, type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { CiphertextStore, type StoreBackend, StoreError } from "./store.js";
import { KDF_RECOMMENDED, type ItemSummary, type PersistDelta, type SearchHit, VAULT_FORMAT } from "./types.js";
import { createSyncFetch, type SyncFetch } from "./sync-fetch.js";
import { normalizeSyncOrigin } from "./enroll/transport.js";
import { type EnrollDatabase, EnrollStoreError, withEnrollStore } from "./enroll/store.js";
import { prfContextOf, type PrfRecord } from "./enroll/types.js";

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
  /** The enrollment database holding the passkey (PRF) record for `unlock_prf`. Opened per read, never kept open. */
  readonly enrollDatabase?: EnrollDatabase;
  /** Custom passkey record reader for tests (used instead of `enrollDatabase` when supplied). */
  readonly readPrf?: () => Promise<PrfRecord | undefined>;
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

  async function hasStoredPrf(): Promise<boolean> {
    if (deps.readPrf) {
      return (await deps.readPrf()) !== undefined;
    }
    if (deps.enrollDatabase) {
      try {
        return await withEnrollStore(deps.enrollDatabase, async (s) => (await s.readPrf()) !== undefined);
      } catch {
        // Fail safe: if the enroll store cannot be read, do not offer empty-vault reset.
        return true;
      }
    }
    return false;
  }

  async function canResetEmpty(): Promise<boolean> {
    if (core !== undefined) return false;
    if (!(await (await theStore()).isLocalEmptyVault())) return false;
    return !(await hasStoredPrf());
  }

  const status = async (): Promise<WorkerStatus> => {
    const meta = await (await theStore()).readMeta();
    const hasVault = meta !== undefined;
    const unlocked = core !== undefined;
    // A damaged record must not hide the vault: it only means no reset is offered.
    const canResetEmptyVault = hasVault && !unlocked ? await canResetEmpty().catch(() => false) : false;
    return {
      hasVault,
      unlocked,
      ...(canResetEmptyVault ? { canResetEmptyVault: true } : {}),
      ...(account ? { account } : {}),
    };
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

  async function requireOrigin(): Promise<string> {
    if (deps.syncOrigin !== undefined) return deps.syncOrigin;
    const stored = (await (await theStore()).readSync()).syncOrigin;
    if (stored === undefined) throw new CoreError("invalid", "Sync is not set up in this build.");
    return stored;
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
   * and its sync state are written in one storage write, whole even when a lock lands during it.
   */
  async function syncStep<R extends SyncReport>(
    adapter: VaultCoreAdapter,
    run: (opened: SyncAdapter, fetch: SyncFetch, now: number) => R,
  ): Promise<R> {
    if (rolledBack) throw new CoreError("rollback", ROLLED_BACK);
    if (passing) throw new CoreError("busy", "A sync is already running.");
    passing = true;
    try {
      const origin = await requireOrigin();
      const opened = await syncFor(adapter, origin);
      // Set once the step has returned: the core has taken the queue, so memory and storage must not diverge.
      let taken = false;
      let report: R;
      try {
        report = await (await theStore()).syncStep(() => {
          if (core !== adapter) throw new CoreError("locked", "The vault is locked.");
          const result = run(opened, makeSyncFetch(origin), nowMs());
          taken = true;
          return result;
        });
      } catch (error) {
        const stale = error instanceof StoreError && error.code === "stale";
        if (core === adapter) {
          if (error instanceof CoreError && error.code === "rollback") rolledBack = true;
          if (taken || stale) dropSession();
        }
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

    async unlock_prf({ output }) {
      try {
        if (!(output instanceof Uint8Array) || output.length !== 32) {
          throw new CoreError("invalid", "The passkey output is not valid.");
        }
        if (core) return status();
        const readRecord = deps.readPrf
          ? deps.readPrf
          : deps.enrollDatabase
            ? () => withEnrollStore(deps.enrollDatabase!, async (s) => {
                if ((await s.readRevoked()) !== undefined) {
                  throw new CoreError("unlock_failed", "This browser was removed from the account.");
                }
                return s.readPrf();
              })
            : undefined;
        if (!readRecord) {
          throw new CoreError("unsupported", "Passkey unlock is not configured in this build.");
        }
        const persisted = await (await theStore()).readVault();
        if (!persisted) throw new CoreError("invalid", "This browser holds no vault. Enroll first.");
        const record = await readRecord();
        if (!record) throw new CoreError("stale_prf", "No passkey unlock is set up for this browser.");
        if (record.account !== persisted.meta.vaultId || record.deviceId !== persisted.meta.deviceId) {
          throw new CoreError("stale_prf", "Passkey unlock is out of date for this vault.");
        }
        const context = prfContextOf(persisted.meta.vaultId, persisted.meta.deviceId, record.credentialId, "vault");
        const adapter = await wasm.openVaultWithPrf(persisted, output, context, record.kdfSalt, record.envelope);
        if (core) {
          adapter.dispose();
          return status();
        }
        adopt(adapter, persisted.meta.vaultId);
        return status();
      } finally {
        if (output instanceof Uint8Array) output.fill(0);
      }
    },

    async lock() {
      dropSession();
      return status();
    },

    async reset_empty_vault() {
      if (!(await canResetEmpty())) return { reset: false };
      return { reset: await (await theStore()).wipeLocalEmptyVault() };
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
      // The core replaces an item's whole secret set on save and reads the kept ones itself, so none reaches this script.
      const saved = adapter.save({ ...draft, keepSecrets: keepSecrets ?? [] }, nowSeconds());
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

    async "sync.prepare_owner_claim"() {
      const adapter = requireCore();
      const db = await theStore();
      const meta = await db.readMeta();
      if (meta === undefined) throw new CoreError("invalid", "No vault is stored in this browser.");
      const records = await db.readSync();
      // Refuse a browser that already joined an account via pairing/recovery or holds an inconsistent sync record.
      if (records.pin !== undefined) {
        const sameRootAtSeq1 =
          records.deviceKeys !== undefined &&
          records.pin.rootDevice === meta.deviceId &&
          records.pin.rosterSeq === 1;
        if (!sameRootAtSeq1) {
          throw new CoreError("invalid", "This browser already belongs to an enrolled vault.");
        }
      } else if (records.deviceKeys !== undefined) {
        throw new CoreError("invalid", "This browser already holds device keys without a roster pin.");
      }
      const prepared = adapter.prepareOwnerClaim(
        records.deviceKeys ? meta.deviceId : undefined,
        records.deviceKeys,
      );
      if (!records.deviceKeys || meta.deviceId !== prepared.deviceId || !records.pin) {
        await db.saveOwnerClaim({ ...meta, deviceId: prepared.deviceId }, prepared.deviceKeys, prepared.pin);
      }
      return {
        account: prepared.account,
        deviceId: prepared.deviceId,
        ownerRootSignKey: prepared.ownerRootSignKey,
        entryJson: prepared.entryJson,
      };
    },

    async "sync.verify_ownership"({ origin }) {
      const adapter = requireCore();
      const normalized = normalizeSyncOrigin(origin);
      if (normalized === undefined) throw new CoreError("invalid", "The sync server address must be a bare https origin.");
      const db = await theStore();
      const meta = await db.readMeta();
      const records = await db.readSync();
      if (meta === undefined || records.deviceKeys === undefined) return { verified: false };
      const verified = adapter.verifyOwnership(meta, records.deviceKeys, normalized, makeSyncFetch(normalized));
      return { verified };
    },

    async "sync.set_origin"({ origin }) {
      const normalized = normalizeSyncOrigin(origin);
      if (normalized === undefined) throw new CoreError("invalid", "The sync server address must be a bare https origin.");
      await (await theStore()).setSyncOrigin(normalized);
      return { origin: normalized };
    },

    async "sync.get_origin"() {
      if (deps.syncOrigin !== undefined) return { origin: deps.syncOrigin };
      const stored = (await (await theStore()).readSync()).syncOrigin ?? null;
      return { origin: stored };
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
    if (error instanceof CoreError || error instanceof StoreError || error instanceof EnrollStoreError) return { code: error.code, message: error.message };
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
