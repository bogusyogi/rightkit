// The dedicated crypto and storage worker. It owns the unlocked vault core (and so the keys), the ciphertext store and
// the decrypted search index. The UI thread talks to it only through protocol.ts. Locking is done by the UI terminating
// this worker; `lock` also disposes the core first, so a polite lock zeroes the keys before the thread dies.
//
// The app's worker entry calls `startVaultWorker` with the wasm bindings it loaded and a store backend (IndexedDB in a
// browser). Nothing here imports the wasm module or opens a database by path.
import { accountHttp, driveSignUp, recoverBindEmail, recoverBindSession, recoverCfReturned, recoverOpenVault, signInAccount, signInBindEmail, signInJoin, signInProviderBegin, signInSession, signInProviderReturned, signInProve, type AccountHttp, type RecoveryMachineHandle, type RecoveryMachineStatic, type SignInMachineHandle, type SignInMachineStatic,type SignUpMachineHandle, type SignUpReply } from "./signup.js";
import { type CommandMap, type CommandName, LIMITS, type WorkerReady, type WorkerReply, type WorkerRequest, type WorkerStatus } from "./protocol.js";
import { CoreError, refusalCode, type ManageAction, type RestoreReport, type ManageResult, type SyncAdapter, type SyncReport, type VaultCoreAdapter, type VaultWasm } from "./wasm.js";
import { CiphertextStore, type StoreBackend, StoreError } from "./store.js";
import { KDF_RECOMMENDED, type ItemSummary, type PersistDelta, type SearchHit, VAULT_FORMAT } from "./types.js";
import { createSyncFetch, type SyncFetch } from "./sync-fetch.js";
import { type EnrollDatabase, EnrollStoreError, withEnrollStore } from "./enroll/store.js";
import { prfContextOf, type PrfRecord } from "./enroll/types.js";
import { EnrollError } from "./enroll/errors.js";
import type { EnrollWasm, PrfEnrollmentSteps } from "./enroll/wasm.js";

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
  /** Makes the synchronous fetch for an origin. Injected so a test can answer without a network. */
  readonly makeSyncFetch?: (origin: string) => SyncFetch;
  /** Epoch milliseconds for the sync core's clock. Injected so a test can fix it. */
  readonly nowMs?: () => number;
  /** The enrollment database holding the passkey (PRF) record for `unlock_prf`. Opened per read, never kept open. */
  readonly enrollDatabase?: EnrollDatabase;
  readonly signUp?: SignUpWorkerConfig;
  /** Custom passkey record reader for tests (used instead of `enrollDatabase` when supplied). */
  readonly readPrf?: () => Promise<PrfRecord | undefined>;
  /**
   * Turning passkey unlock on from the open vault; needs `enrollDatabase` too. `wasm` is `bindEnrollWasm` over the same
   * loader as `wasm` above, and the names are the enrollment worker's `passkey`.
   */
  readonly passkeyEnrolment?: { readonly wasm: Pick<EnrollWasm, "prfEnrollment">; readonly rpName: string; readonly userLabel: string };
}

/** What sign-up needs from the app. */
export interface SignUpWorkerConfig {
  readonly cloudflareClientId: string;
  readonly redirectUri: string;
  /** The SHA-256 of each part of the sync Worker this build ships, as JSON. */
  readonly workerHashesJson: string;
  /** Injected so a test can answer without a network. */
  readonly http?: AccountHttp;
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
  let machine: SignUpMachineHandle | undefined;
  let signIn: SignInMachineHandle | undefined;
  let recovery: { staticHandle: RecoveryMachineStatic; instance: RecoveryMachineHandle } | undefined;

  // The passkey steps started from the open vault. They hold the root key, so every lock ends them. There is one
  // machine, and `passkeyRun` is the start it serves with the vault that start was made from.
  let passkey: PrfEnrollmentSteps | undefined;
  let passkeyLoading: Promise<PrfEnrollmentSteps> | undefined;
  let passkeyTimer: ReturnType<typeof setTimeout> | undefined;
  let passkeyRun: { readonly id: string; readonly vault: VaultCoreAdapter } | undefined;

  function endPasskey(): void {
    passkeyRun = undefined;
    if (passkeyTimer !== undefined) clearTimeout(passkeyTimer);
    passkeyTimer = undefined;
    passkey?.reset();
  }

  function passkeyMachine(load: () => Promise<PrfEnrollmentSteps>): Promise<PrfEnrollmentSteps> {
    passkeyLoading ??= load().then(
      (made) => (passkey = made),
      (error: unknown) => { passkeyLoading = undefined; throw error; },
    );
    return passkeyLoading;
  }

  function passkeyConfig(): { database: EnrollDatabase; enrolment: NonNullable<VaultWorkerDeps["passkeyEnrolment"]> } {
    const { enrollDatabase: database, passkeyEnrolment: enrolment } = deps;
    if (!database || !enrolment) throw new CoreError("unsupported", "Passkey unlock is not configured in this build.");
    return { database, enrolment };
  }

  /** The steps of start `id`, if it is the one under way. */
  function underWay(id: string): { steps: PrfEnrollmentSteps; vault: VaultCoreAdapter } {
    if (!passkey || passkeyRun?.id !== id) throw new EnrollError("expired");
    return { steps: passkey, vault: passkeyRun.vault };
  }

  async function signInStatic(): Promise<SignInMachineStatic> {
    if (wasm.signInStatic === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
    return wasm.signInStatic();
  }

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
      endPasskey();
    } catch {
      /* the vault below is dropped either way */
    }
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
    const db = await theStore();
    const meta = await db.readMeta();
    const sealed = core === undefined ? undefined : (await db.readSync()).syncOrigin;
    let syncAddress: string | undefined;
    try {
      syncAddress = sealed === undefined ? undefined : core?.openSyncAddress(sealed);
    } catch {
      // A record this vault did not seal is not an address: the sync refuses it too.
    }
    return {
      hasVault: meta !== undefined,
      unlocked: core !== undefined,
      ...(account ? { account } : {}),
      ...(syncAddress === undefined ? {} : { syncAddress }),
      ...(core?.firstDownloadDone() === true ? { firstDownloadDone: true } : {}),
    };
  };

  /** Install an opened core as the session, or drop it if the index cannot be built. */
  /** What the last sync step of the open vault said. */
  let headerSent = false;
  async function manage(adapter: VaultCoreAdapter, action: ManageAction): Promise<ManageResult> {
    const { delta: changes, ...result } = adapter.manage(action, nowSeconds());
    if (changes !== undefined) {
      await persist(changes);
      rebuildIndex(adapter);
    }
    return result;
  }

  let restoring = false;
  async function restore(bytes: Uint8Array, password: string): Promise<RestoreReport> {
    const db = await theStore();
    const made = await wasm.restoreBackup(bytes, password, newDeviceId(), (await db.readMeta()) !== undefined);
    try {
      await db.apply({
        meta: made.persisted.meta,
        putCollections: made.persisted.collections,
        putRevisions: made.persisted.revisions,
        deleteRevisionIds: [],
        enqueue: [],
        dequeue: [],
      });
    } catch (error) {
      made.adapter.dispose();
      throw error;
    }
    adopt(made.adapter, made.persisted.meta.vaultId);
    return made.report;
  }

  /** The core decides whether anything is due and whether it may go now. */
  async function purgeDue(adapter: VaultCoreAdapter): Promise<void> {
    const server = (await (await theStore()).readSync()).syncOrigin !== undefined;
    if (core === adapter) await manage(adapter, { do: "purge_due", server });
  }

  function adopt(adapter: VaultCoreAdapter, vaultId: string): void {
    headerSent = false;
    try {
      rebuildIndex(adapter);
    } catch (error) {
      adapter.dispose();
      throw error;
    }
    core = adapter;
    account = vaultId;
  }

  /** The sealed address as stored. Only the core opens it (P0.4). */
  async function requireAddress(): Promise<string> {
    const stored = (await (await theStore()).readSync()).syncOrigin;
    if (stored === undefined) throw new CoreError("invalid", "Sync is not set up in this build.");
    return stored;
  }

  /** This vault's sync, opened on first use after unlock from the browser's stored records. */
  async function syncFor(adapter: VaultCoreAdapter): Promise<SyncAdapter> {
    if (sync) return sync;
    const db = await theStore();
    const meta = await db.readMeta();
    const records = await db.readSync();
    if (meta === undefined || records.deviceKeys === undefined || records.pin === undefined) {
      throw new CoreError("invalid", "This browser is not a device of an account yet.");
    }
    const opened = adapter.openSync(meta, records.deviceKeys, records.pin, records.syncState, await requireAddress());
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
   * and its sync state are written in one storage write, whole even when a lock lands during it. While the core answers
   * `more`, that write lands first and the step runs again.
   */
  async function syncStep<R extends SyncReport>(
    adapter: VaultCoreAdapter,
    run: (opened: SyncAdapter, fetch: SyncFetch, now: number) => R,
  ): Promise<R> {
    if (rolledBack) throw new CoreError("rollback", ROLLED_BACK);
    if (passing) throw new CoreError("busy", "A sync is already running.");
    passing = true;
    try {
      const opened = await syncFor(adapter);
      // Set once the step has returned: the core has taken the queue, so memory and storage must not diverge.
      let taken = false;
      let report: R;
      try {
        const db = await theStore();
        do {
          report = await db.syncStep(() => {
            if (core !== adapter) throw new CoreError("locked", "The vault is locked.");
            const result = run(opened, makeSyncFetch(opened.origin), nowMs());
            taken = true;
            return result;
          });
          // Written: a later step that fails leaves storage no further behind than any failed step does.
          taken = false;
        } while (report.more === true);
      } catch (error) {
        const stale = error instanceof StoreError && error.code === "stale";
        if (core === adapter) {
          if (error instanceof CoreError && error.code === "rollback") rolledBack = true;
          if (taken || stale) dropSession();
        }
        throw error;
      }
      if (core === adapter) {
        headerSent = report.headerSent;
        rebuildIndex(adapter);
      }
      return report;
    } finally {
      passing = false;
    }
  }

  /** The vault sign-up, sign-in, or recovery made is stored in one write and kept open. */
  async function keepSignedUp(running: Pick<SignUpMachineHandle, "takeVault">, replace = false, onMade = (): void => undefined): Promise<string | undefined> {
    const made = await wasm.takeSignedUp(running);
    if (made === undefined) return undefined;
    onMade();
    try {
      if (core) throw new CoreError("invalid", "A vault is already open.");
      const db = await theStore();
      if (replace) await db.replaceJoined(made.meta, made.deviceKeys, made.pin, made.address);
      else await db.beginJoined(made.meta, made.deviceKeys, made.pin, made.address);
    } catch (error) {
      made.adapter.dispose();
      throw error;
    }
    adopt(made.adapter, made.meta.vaultId);
    return made.newRecoveryCode;
  }

  /**
   * A joined vault's items come by sync. A pass that fails, or cannot run at all, is tried again by the background sync:
   * the vault is open and stored, and the caller still has its answer to give.
   */
  async function firstPasses(adapter: VaultCoreAdapter): Promise<SyncReport | undefined> {
    let last: SyncReport | undefined;
    for (let pass = 0; pass < 2; pass += 1) {
      last = await syncStep(adapter, (opened, fetch, now) => opened.pass(fetch, now)).catch(() => undefined);
      if (last?.status["code"] !== "ok") break;
    }
    return last;
  }

  /** Refused before anything reaches a server: what the server accepts could not be stored here afterwards. */
  async function assertNoVaultHeld(): Promise<void> {
    if ((await (await theStore()).readMeta()) !== undefined) throw new CoreError("conflict", "This browser already holds a vault.");
  }

  /** The first sync of a new vault. The core decides the passes and whether sign-up is done. */
  async function firstSync(running: SignUpMachineHandle, http: AccountHttp): Promise<SignUpReply> {
    const adapter = requireCore();
    await (await theStore()).setSyncOrigin(adapter.syncAddress(running));
    const report = await syncStep(adapter, (opened, fetch, now) => opened.firstSync(running, fetch, now));
    if (report.status["code"] !== "ok") throw new CoreError("sync", "The first sync did not finish. Try again.");
    return driveSignUp(running, { kind: "view" }, http, nowSeconds);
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
      return { account: persisted.meta.vaultId };
    },

    async unlock({ password }) {
      if (core) return status();
      bounded(password, LIMITS.passwordChars, "The password");
      const persisted = await (await theStore()).readVault();
      if (!persisted) throw new CoreError("invalid", "This browser holds no vault. Enroll first.");
      const adapter = await wasm.openVault(persisted, password, nowMs() / 1000);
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

    async prf_begin() {
      endPasskey();
      const adapter = requireCore();
      const run = { id: crypto.randomUUID(), vault: adapter };
      passkeyRun = run;
      const { database, enrolment } = passkeyConfig();
      const db = await theStore();
      const persisted = await db.readVault();
      const { deviceKeys: syncDeviceKeys } = await db.readSync();
      const device = await withEnrollStore(database, (s) => s.readDevice());
      const steps = await passkeyMachine(() => enrolment.wasm.prfEnrollment());
      // A lock or a newer begin during the reads ends this one.
      if (core !== adapter) throw new CoreError("locked", "The vault is locked.");
      if (passkeyRun !== run) throw new EnrollError("cancelled");
      if (!persisted) throw new CoreError("invalid", "This browser holds no vault. Enroll first.");
      const { rpName, userLabel } = enrolment;
      try {
        const options = adapter.beginPasskeyUnlock(steps, { persisted, device, syncDeviceKeys, rpName, userLabel }, nowMs());
        // Drops the held key when the core's window ends, even if no further step arrives.
        passkeyTimer = setTimeout(endPasskey, steps.remainingMs(nowMs()));
        return { ...options, run: run.id };
      } catch (error) {
        endPasskey();
        throw error;
      }
    },

    async prf_register({ run, credentialId, output }) {
      try {
        requireCore();
        const { steps } = underWay(run);
        try {
          return steps.register(credentialId, output, nowMs());
        } catch (error) {
          endPasskey();
          throw error;
        }
      } finally {
        output.fill(0);
      }
    },

    async prf_verify({ run, output }) {
      try {
        requireCore();
        const { database } = passkeyConfig();
        const { steps, vault } = underWay(run);
        let record: PrfRecord;
        try {
          record = steps.verify(output, nowMs());
        } finally {
          endPasskey();
        }
        await withEnrollStore(database, async (s) => {
          if ((await s.readRevoked()) !== undefined) throw new EnrollError("revoked");
          // Only for the vault this start was made from.
          if (core !== vault) throw new CoreError("locked", "The vault is locked.");
          await s.putPrf(record);
        });
        return { enabled: true };
      } finally {
        output.fill(0);
      }
    },

    async prf_abort({ run }) {
      if (passkeyRun?.id === run) endPasskey();
      return { aborted: true };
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
      // The core replaces an item's whole secret set on save and reads the kept ones itself, so none reaches this script.
      const saved = adapter.save({ ...draft, keepSecrets: keepSecrets ?? [] }, nowSeconds());
      await persist(saved.delta);
      rebuildIndex(adapter);
      return saved.item;
    },

    async browse(query) {
      return requireCore().browse(query);
    },

    async recovery_sheet() {
      if (machine === undefined) throw new CoreError("invalid", "There is no sign-up under way.");
      return requireCore().recoverySheet(machine);
    },

    async sign_in_session() {
      signIn?.free();
      signIn = await wasm.signInMachine();
      return signInSession(signIn, deps.signUp?.http ?? accountHttp);
    },

    async sign_in({ email, password, totp }) {
      signIn?.free();
      signIn = await wasm.signInMachine();
      return signInAccount(signIn, email, password, totp, deps.signUp?.http ?? accountHttp);
    },

    async sign_in_provider_begin({ provider, clientId, redirectUri }) {
      return signInProviderBegin(await signInStatic(), provider, clientId, redirectUri);
    },

    async sign_in_provider_returned({ callback, tabKey, sealed }) {
      signIn?.free();
      signIn = await wasm.signInMachine();
      return signInProviderReturned(signIn, await signInStatic(), callback, tabKey, sealed, deps.signUp?.http ?? accountHttp);
    },

    async recovery_passkey_begin() {
      const adapter = requireCore();
      return adapter.recoveryPasskeyBegin((await (await theStore()).readSync()).syncOrigin);
    },

    async recovery_passkey_finish({ output }) {
      try {
        if (!(output instanceof Uint8Array)) throw new CoreError("invalid", "The passkey output is not valid.");
        const adapter = requireCore();
        await persist(adapter.recoveryPasskeyFinish(output, nowSeconds()));
        // Publishes the new wrap now. A pass that fails is tried again by the background sync.
        await syncStep(adapter, (opened, fetch, now) => opened.pass(fetch, now)).catch(() => undefined);
        return { enabled: true };
      } finally {
        if (output instanceof Uint8Array) output.fill(0);
      }
    },

    async recovery_passkey_status() {
      return { enabled: requireCore().recoveryPasskeyEnabled() };
    },

    async sign_in_bind_email({ email, password, totpSeed }) {
      if (signIn === undefined) throw new CoreError("invalid", "Sign in to your account first.");
      return signInBindEmail(signIn, email, password, totpSeed, deps.signUp?.http ?? accountHttp);
    },

    async sign_in_prove({ password }) {
      if (signIn === undefined) throw new CoreError("invalid", "Sign in to your account first.");
      if (core) throw new CoreError("invalid", "A vault is already open.");
      await assertNoVaultHeld();
      const http = deps.signUp?.http ?? accountHttp;
      try {
        await signInProve(signIn, password, http);
        await signInJoin(signIn, password, http);
      } catch (error) {
        const failure = signIn.failure?.();
        if (failure === undefined) throw error;
        throw new CoreError(failure, "The master password step failed.");
      }
      await keepSignedUp(signIn);
      const adapter = requireCore();
      await firstPasses(adapter);
      return { account: account ?? "" };
    },

    async recover_cf_consent() {
      const config = deps.signUp;
      if (config === undefined) throw new CoreError("invalid", "Cloudflare recovery is not set up in this build.");
      if (wasm.recoveryMachine === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      recovery?.instance.free();
      recovery = await wasm.recoveryMachine();
      return JSON.parse(recovery.staticHandle.cfConsent(config.cloudflareClientId, config.redirectUri)) as { url: string; tabKey: string; sealed: string };
    },

    async recover_cf_returned({ query, tabKey, sealed }) {
      const config = deps.signUp;
      if (config === undefined) throw new CoreError("invalid", "Cloudflare recovery is not set up in this build.");
      if (wasm.recoveryMachine === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      recovery ??= await wasm.recoveryMachine();
      await recoverCfReturned(recovery.staticHandle, recovery.instance, query, tabKey, sealed, config.redirectUri, config.http ?? accountHttp);
      const prfSaltHex = recovery.instance.prfSaltHex?.() ?? "";
      return { ok: true, prfSaltHex };
    },

    async change_password({ currentPassword, newPassword }) {
      const adapter = requireCore();
      bounded(currentPassword, LIMITS.passwordChars, "The current password");
      bounded(newPassword, LIMITS.passwordChars, "The new password");
      const hasSync = (await (await theStore()).readSync()).syncOrigin !== undefined;
      if (hasSync) {
        const report = await syncStep(adapter, (opened, fetch, now) => opened.changePassword(currentPassword, newPassword, fetch, now));
        return { changed: true, passwordChanged: report.passwordChanged === true, syncOwed: report.syncOwed === true };
      }
      await persist(adapter.changePasswordLocal(currentPassword, newPassword));
      return { changed: true, passwordChanged: true, syncOwed: false };
    },

    async recovery_code_pending() {
      return { code: requireCore().unshownRecoveryCode() ?? null };
    },

    async recovery_code_saved() {
      await persist(requireCore().recoveryCodeShown());
      return { saved: true };
    },

    async totp_enroll_prepare({ email, issuer }) {
      if (wasm.totpEnrollPrepare === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      return wasm.totpEnrollPrepare(email, issuer);
    },

    async totp_enroll_verify({ seed, code }) {
      if (wasm.totpEnrollVerify === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      return { valid: await wasm.totpEnrollVerify(seed, code, nowSeconds()) };
    },

    async recover_bind_session() {
      if (recovery === undefined) throw new CoreError("invalid", "Prove your Cloudflare account first.");
      return recoverBindSession(recovery.instance, deps.signUp?.http ?? accountHttp);
    },

    async recover_bind_email({ email, password, totpSeed }) {
      if (recovery === undefined) throw new CoreError("invalid", "Prove your Cloudflare account first.");
      return recoverBindEmail(recovery.instance, email, password, totpSeed, deps.signUp?.http ?? accountHttp);
    },

    async recover_local() {
      const proven = recovery?.instance.accountId();
      const held = await (await theStore()).held();
      if (held === undefined) return { held: null };
      return { held: { otherAccount: proven === undefined ? null : held.vaultId !== proven, synced: held.synced, unsent: held.unsent } };
    },

    async recovery_code_active() {
      requireCore();
      return { active: headerSent };
    },

    async forget_vault() {
      if (core) throw new CoreError("invalid", "Lock the vault first.");
      await (await theStore()).wipe();
      return { forgotten: true };
    },

    async recover_complete(params) {
      if (recovery === undefined) throw new CoreError("invalid", "Prove your Cloudflare account first.");
      if (core) throw new CoreError("invalid", "A vault is already open.");
      const http = deps.signUp?.http ?? accountHttp;
      try {
        if (params.replace !== true) await assertNoVaultHeld();
        await recoverOpenVault(recovery.instance, params, params.newPassword, http);
      } finally {
        if (params.method === "prf") params.output.fill(0);
      }
      // The server holds the new password. The new code works only once the vault's header has been sent from here; until
      // then the old one does. A browser that cannot keep the vault never sends it, so its code is not shown.
      const recovered = recovery.instance.accountId();
      let answer = { account: recovered, newRecoveryCode: "", stored: false, codeActive: false };
      let made = false;
      try {
        const newRecoveryCode = await keepSignedUp(recovery.instance, params.replace === true, () => { made = true; }) ?? "";
        const last = await firstPasses(requireCore());
        answer = { account: recovered, newRecoveryCode, stored: true, codeActive: last?.headerSent === true };
      } catch (error) {
        if (!made) throw error;
      }
      recovery.instance.free();
      recovery = undefined;
      return answer;
    },

    async signup({ action, checkpoint }) {
      const config = deps.signUp;
      if (config === undefined) throw new CoreError("invalid", "Sign-up is not set up in this build.");
      machine ??= await wasm.startSignUp(config.cloudflareClientId, config.redirectUri, config.workerHashesJson, checkpoint);
      const http = config.http ?? accountHttp;
      if (action.kind === "first_sync") return firstSync(machine, http);
      const reply = await driveSignUp(machine, action, http, nowSeconds);
      await keepSignedUp(machine);
      return reply;
    },

    async import_preview({ source, bytes, folder, folders }) {
      const adapter = requireCore();
      try {
        return adapter.importPreview(source, bytes, folder, folders);
      } finally {
        bytes.fill(0);
      }
    },
    async check_up() {
      return requireCore().checkUp(nowSeconds());
    },
    async export_backup({ password }) {
      bounded(password, LIMITS.passwordChars, "The password");
      const adapter = requireCore();
      return (await theStore()).onWhole(() => adapter.exportBackup(password, nowSeconds()));
    },
    async restore_backup({ bytes, password }) {
      if (core || restoring) throw new CoreError("invalid", core ? "A vault is already open." : "A backup is already being restored.");
      bounded(password, LIMITS.passwordChars, "The password");
      restoring = true;
      try {
        return await restore(bytes, password);
      } finally {
        restoring = false;
      }
    },
    async import_file({ source, bytes, folder, folders }) {
      const adapter = requireCore();
      try {
        const { report, delta: changes } = adapter.importFile(source, bytes, folder, nowSeconds(), folders);
        await persist(changes);
        rebuildIndex(adapter);
        return report;
      } finally {
        bytes.fill(0);
      }
    },

    async delete_item({ id }) {
      const adapter = requireCore();
      const removed = adapter.remove(id, nowSeconds());
      await persist(removed.delta);
      rebuildIndex(adapter);
      return { deleted: true };
    },

    async trash() {
      const adapter = requireCore();
      await purgeDue(adapter);
      return adapter.trash(nowSeconds());
    },

    async manage({ action }) {
      const adapter = requireCore();
      if (action.do !== "rename_folder") return manage(adapter, action);
      return manage(adapter, { ...action, server: (await (await theStore()).readSync()).syncOrigin !== undefined });
    },

    async item_forms() {
      return wasm.itemForms();
    },

    async item_form({ id }) {
      return requireCore().itemForm(id);
    },

    async password_strength({ password, about }) {
      return wasm.passwordStrength(password, about);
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

    async "sync.pass"() {
      // The core reports `auth` for an unanswered sign-in too, so only an answer of 401 or 403 counts as the server's refusal.
      let serverRefused = false;
      const report = await syncStep(requireCore(), (opened, send, now) =>
        opened.pass((post, path, bearer, body) => {
          const reply = send(post, path, bearer, body);
          if (reply?.status === 401 || reply?.status === 403) serverRefused = true;
          return reply;
        }, now));
      await purgeDue(requireCore());
      return { status: report.status, serverRefused, roster: report.roster, problem: report.problem_code ?? null };
    },
  };

  function describe(error: unknown): { code: string; message: string; field?: string } {
    if (error instanceof CoreError && error.field !== undefined) return { code: error.code, message: error.message, field: error.field };
    if (error instanceof CoreError || error instanceof StoreError || error instanceof EnrollStoreError) return { code: error.code, message: error.message };
    if (error instanceof EnrollError) return { code: error.code, message: error.text ?? error.code };
    // The sign-in, sign-up and recovery machines throw the core's own refusals.
    const refused = refusalCode(error);
    if (refused !== undefined) return { code: refused, message: "The vault core refused the request." };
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
