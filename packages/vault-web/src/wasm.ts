// The JS <-> WebAssembly boundary of the vault core. The app loads the generated wasm-bindgen package and passes its
// bindings in (`bindVaultWasm`); this package never imports the module by path. The core does every cryptographic
// operation and keeps every key in wasm linear memory. This file converts between the package's JSON and bytes surface
// and the typed adapter below, validates what comes back, and enforces the memory ceiling.
import { BoundaryError, decodeDelta, decodePersisted, encodeForCore, parseFromCore } from "./envelope-json.js";
import type { SyncFetch } from "./sync-fetch.js";
import {
  isEnvelope,
  isRecord,
  isSyncPin,
  isSyncText,
  isVaultMeta,
  KDF_BOUNDS,
  type Envelope,
  type ItemDraft,
  type ItemSummary,
  type KdfParams,
  type PasswordOptions,
  type PersistDelta,
  type PersistedVault,
  type SyncPin,
  type SyncStatus,
  VAULT_FORMAT,
  type VaultMeta,
} from "./types.js";

/** The boundary version. The app's wasm build must report the same number, or the vault is refused. */
export const WASM_ABI_VERSION = 6;

/** Ceiling on the wasm heap, in bytes. The Argon2id working set at the recommended cost is 64 MiB; the rest is the vault. */
export const WASM_HEAP_CEILING_BYTES = 256 * 1024 * 1024;

/** The most revisions a client opens. A larger vault is refused rather than half-loaded. */
export const MAX_REVISIONS = 50_000;

export type CoreErrorCode =
  | "unlock_failed" | "secret_key_needed" | "stale_prf" | "unsupported" | "kdf_out_of_range" | "kdf_unsupported" | "format"
  | "locked" | "unknown" | "invalid" | "conflict" | "memory" | "abi" | "internal"
  | "pair_order" | "recovery_invalid" | "bundle_invalid" | "roster_invalid" | "rollback" | "sync" | "busy";

/** An error from the vault core or this boundary. The message is a fixed string; it never carries vault content. */
export class CoreError extends Error {
  constructor(
    readonly code: CoreErrorCode,
    message: string,
  ) {
    super(message);
    this.name = "CoreError";
  }
}

/** The surface of one `VaultCore` instance, as the generated package exports it. */
export interface VaultCoreHandle {
  list(): string;
  get(itemId: string): string;
  reveal(itemId: string, field: string): string;
  totp(itemId: string, nowSeconds: number): string;
  save(draftJson: string, nowSeconds: number): string;
  remove(itemId: string, nowSeconds: number): string;
  acknowledge(revisionId: string): string;
  collections(): string;
  importRevision(bytes: Uint8Array, nowSeconds: number): string;
  exportRevision(itemId: string, revisionId: string): Uint8Array;
  prepareOwnerClaim?(existingDeviceId: string | undefined, existingDeviceKeysJson: string | undefined): string;
  heapBytes(): number;
  free(): void;
}

/** The static half of the `VaultCore` class: the two ways a core is made. */
export interface VaultCoreStatic {
  create(password: string, kdfJson: string, deviceId: string, nowSeconds: number): { core: VaultCoreHandle; resultJson: string };
  open(persistedJson: string, password: string, secretKeyKit: string | undefined): VaultCoreHandle;
}

/** The surface of one `VaultSync` instance: this browser's sync with the account's server. */
export interface VaultSyncHandle {
  pass(core: VaultCoreHandle, fetch: SyncFetch, nowMs: number): string;
  finishRecovery(core: VaultCoreHandle, record: string, acceptMissing: boolean, fetch: SyncFetch, nowMs: number): string;
  free(): void;
}

export interface VaultSyncStatic {
  open(
    core: VaultCoreHandle,
    metaJson: string,
    deviceKeysJson: string,
    pinJson: string,
    state: string | undefined,
    origin: string,
  ): VaultSyncHandle;
  verifyOwnership?(
    core: VaultCoreHandle,
    metaJson: string,
    deviceKeysJson: string,
    origin: string,
    fetch: SyncFetch,
  ): boolean;
}

/** The surface of one `RecoveryNew` instance: a recovery of an account into a browser that holds no vault. */
export interface RecoveryHandle {
  acceptBundle(bundleJson: string, anchor: string, kitGeneration: number): string;
  prepare(password: string, secretKeyKit: string): string;
  free(): void;
}

export interface RecoveryStatic {
  start(code: string, account: string): RecoveryHandle;
}

/** The exports the app passes in: the generated package's namespace, after its `init()` has run. */
export interface WasmBindings {
  abi_version(): number;
  kdf_capacity_kib(): number;
  generate_password(optionsJson: string): string;
  VaultCore: VaultCoreStatic;
  VaultSync: VaultSyncStatic;
  RecoveryNew: RecoveryStatic;
  vault_open_with_prf(persistedJson: string, prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): VaultCoreHandle;
}

/** One sync step's answer: the status to show, the sync state and the whole vault, for one storage write. */
export interface SyncReport {
  readonly status: SyncStatus;
  /** The signed roster this pass verified, as `reconcile_roster`'s `entriesJson`. Null when the pass verified none. */
  readonly roster: string | null;
  readonly state: string;
  readonly persisted: Omit<PersistedVault, "queue">;
}

/** One step of finishing a recovery. */
export interface RecoveryReport extends SyncReport {
  /** The old code's device is replaced by the new one and the new code is registered. */
  readonly finished: boolean;
  /** Collection keys that cannot be opened now, because the device that gave them was removed. */
  readonly missingKeys: number;
  /** The new code, once finished. The same on every repeat with the same record. */
  readonly newRecoveryCode: string | null;
}

/** One vault's sync with the server. Opened on first use after unlock; dispose it with the vault. */
export interface SyncAdapter {
  pass(fetch: SyncFetch, nowMs: number): SyncReport;
  /** Repeatable. The record must stay until the person has the new code. `acceptMissing` goes on without `missingKeys`. */
  finishRecovery(record: string, acceptMissing: boolean, fetch: SyncFetch, nowMs: number): RecoveryReport;
  dispose(): void;
}

/** What `prepare` returns, stored before the entry is sent. The new code is stored only sealed, inside `record`. */
export interface RecoveryPrepared {
  readonly entryJson: string;
  readonly statementJson: string;
  readonly newRecoveryCode: string;
  readonly newVerifier: string;
  readonly meta: VaultMeta;
  readonly deviceKeys: Envelope;
  readonly pin: SyncPin;
  readonly record: string;
}

/** One recovery. Dispose it once `prepare` has returned. */
export interface RecoveryAdapter {
  acceptBundle(bundleJson: string, anchor: string, kitGeneration: number): void;
  prepare(password: string, secretKeyKit: string): RecoveryPrepared;
  dispose(): void;
}

export interface SaveResult {
  readonly item: ItemSummary;
  readonly delta: PersistDelta;
}
export interface RemoveResult {
  readonly delta: PersistDelta;
}
export interface ImportResult {
  readonly outcome: "attached" | "detached" | "already_known";
  readonly delta: PersistDelta;
}
export interface CreateResult {
  /** The Secret Key kit, shown once. */
  readonly kit: string;
  /** The new header, collections and revision rows. A new vault has no queue. */
  readonly persisted: Omit<PersistedVault, "queue">;
}
export interface OwnerClaimPrepared {
  readonly account: string;
  readonly deviceId: string;
  readonly ownerRootSignKey: string;
  readonly entryJson: string;
  readonly deviceKeys: Envelope;
  readonly pin: SyncPin;
}

/**
 * The typed adapter every consumer of the vault core uses. One instance is one unlocked vault. It lives in the worker,
 * never leaves it, and `dispose()` frees the wasm instance, which zeroes the keys.
 */
export interface VaultCoreAdapter {
  list(): ItemSummary[];
  get(itemId: string): ItemSummary;
  /** One secret field of one item. The only call that returns a secret value; the core refuses the names it uses itself. */
  reveal(itemId: string, field: string): string;
  totp(itemId: string, nowSeconds: number): { code: string; validForSeconds: number };
  save(draft: ItemDraft & { readonly keepSecrets?: readonly string[] }, nowSeconds: number): SaveResult;
  remove(itemId: string, nowSeconds: number): RemoveResult;
  /** The server took a queued revision: returns the delta that dequeues it and deletes its row when no head needs it. */
  acknowledge(revisionId: string): PersistDelta;
  collections(): { id: string; name: string; items: number }[];
  importRevision(bytes: Uint8Array, nowSeconds: number): ImportResult;
  exportRevision(itemId: string, revisionId: string): Uint8Array;
  /** This vault's sync for this browser: its device keys, roster pin and saved state. `origin` is `https://host`. */
  openSync(meta: VaultMeta, deviceKeys: Envelope, pin: SyncPin, state: string | undefined, origin: string): SyncAdapter;
  /** Prepare the vault's root signing key + signed root RosterEntry inside Rust core for single-owner claim. */
  prepareOwnerClaim(existingDeviceId?: string, existingDeviceKeys?: Envelope): OwnerClaimPrepared;
  /** Prove this vault's stored device is enrolled on `origin` via a real device sign-in challenge. */
  verifyOwnership(meta: VaultMeta, deviceKeys: Envelope, origin: string, fetch: SyncFetch): boolean;
  heapBytes(): number;
  dispose(): void;
}

/** The module-level operations, bound to one loader. */
export interface VaultWasm {
  createVault(password: string, kdf: KdfParams, deviceId: string, nowSeconds: number): Promise<{ adapter: VaultCoreAdapter; result: CreateResult }>;
  openVault(persisted: PersistedVault, password: string, secretKeyKit: string | undefined): Promise<VaultCoreAdapter>;
  /** Open the stored vault with a remembered-browser passkey PRF output. Zeroes `output` on every path. */
  openVaultWithPrf(persisted: PersistedVault, output: Uint8Array, contextJson: string, kdfSaltHex: string, envelope: Envelope): Promise<VaultCoreAdapter>;
  generatePassword(options: PasswordOptions): Promise<string>;
  startRecovery(code: string, account: string): Promise<RecoveryAdapter>;
}

/**
 * Whether this build can run the recorded Argon2id cost. If not, refuse. The cost is never lowered to fit: a vault made
 * with a larger memory cost must be opened on a device that can pay it.
 */
export function assertKdfSupported(params: KdfParams, capacityKib: number): void {
  const inRange =
    params.memoryKib >= KDF_BOUNDS.minMemoryKib && params.memoryKib <= KDF_BOUNDS.maxMemoryKib &&
    params.iterations >= KDF_BOUNDS.minIterations && params.iterations <= KDF_BOUNDS.maxIterations &&
    params.lanes >= KDF_BOUNDS.minLanes && params.lanes <= KDF_BOUNDS.maxLanes;
  if (!inRange) throw new CoreError("kdf_out_of_range", "This vault asks for key derivation settings outside the supported range.");
  if (params.memoryKib > capacityKib) {
    throw new CoreError("kdf_unsupported", "This browser cannot allocate the memory this vault's key derivation needs. Use another browser or device.");
  }
}

/** Map a thrown value to a `CoreError`. The core's errors arrive as `code: message`; a trap arrives as a RuntimeError. */
export function coded(error: unknown): never {
  if (error instanceof CoreError) throw error;
  const text = error instanceof Error ? error.message : String(error);
  if (error instanceof WebAssembly.RuntimeError || /memory/i.test(text)) {
    throw new CoreError("memory", "The browser ran out of memory for the vault.");
  }
  if (error instanceof BoundaryError) throw new CoreError("internal", "The vault core returned something unreadable.");
  const match = /^([a-z_]+):\s*(.*)$/s.exec(text);
  const code = match?.[1] as CoreErrorCode | undefined;
  throw new CoreError(code ?? "internal", code ? (match?.[2] ?? "") : "The vault core refused the request.");
}

function parse<T>(json: string): T {
  try {
    return parseFromCore(json) as T;
  } catch {
    throw new CoreError("internal", "The vault core returned something unreadable.");
  }
}

function guard<T>(core: VaultCoreHandle, work: () => T): T {
  try {
    const out = work();
    if (core.heapBytes() > WASM_HEAP_CEILING_BYTES) throw new CoreError("memory", "The vault is larger than this browser build will hold.");
    return out;
  } catch (error) {
    return coded(error);
  }
}

/** The `delta` field of a parsed result, decoded. A boundary failure is the core's `internal` error. */
function delta(raw: unknown): PersistDelta {
  try {
    if (!isRecord(raw)) throw new BoundaryError("no delta");
    return decodeDelta(raw["delta"]);
  } catch {
    throw new CoreError("internal", "The vault core returned something unreadable.");
  }
}

/** A parsed result that is itself a delta (acknowledge), decoded. */
function wholeDelta(raw: unknown): PersistDelta {
  try {
    return decodeDelta(raw);
  } catch {
    throw new CoreError("internal", "The vault core returned something unreadable.");
  }
}

function unreadable(): CoreError {
  return new CoreError("internal", "The vault core returned something unreadable.");
}

/** A sync step's answer, with the vault decoded. A missing or misshapen field is the core's `internal` error. */
function syncReport(raw: unknown): SyncReport {
  if (!isRecord(raw)) throw unreadable();
  const status = raw["status"];
  const state = raw["state"];
  const roster = raw["roster"];
  if (!isRecord(status) || typeof state !== "string" || (roster !== null && typeof roster !== "string")) throw unreadable();
  return { status, roster, state, persisted: decodePersisted(raw["persisted"]) };
}

function wrapSync(handle: VaultSyncHandle, core: VaultCoreHandle): SyncAdapter {
  return {
    pass: (fetch, nowMs) => guard(core, () => syncReport(parse<unknown>(handle.pass(core, fetch, nowMs)))),
    finishRecovery: (record, acceptMissing, fetch, nowMs) => guard(core, () => {
      const raw = parse<unknown>(handle.finishRecovery(core, record, acceptMissing, fetch, nowMs));
      const report = syncReport(raw);
      if (!isRecord(raw)) throw unreadable();
      const { finished, missingKeys, newRecoveryCode: code } = raw;
      if (typeof finished !== "boolean" || typeof missingKeys !== "number") throw unreadable();
      // A finished recovery without its code would leave an account whose code nobody saw.
      if (finished && typeof code !== "string") throw unreadable();
      return { ...report, finished, missingKeys, newRecoveryCode: finished && typeof code === "string" ? code : null };
    }),
    dispose: () => handle.free(),
  };
}

/** The records a recovery's `prepare` returns, each checked for the shape storage will accept. */
function recoveryPrepared(raw: unknown): RecoveryPrepared {
  if (!isRecord(raw)) throw unreadable();
  const { entryJson, statementJson, newRecoveryCode, newVerifier, meta, deviceKeys, pin, record } = raw;
  if (
    typeof entryJson !== "string" || typeof statementJson !== "string" || typeof newRecoveryCode !== "string" ||
    typeof newVerifier !== "string" || !isVaultMeta(meta) || !isEnvelope(deviceKeys) || !isSyncPin(pin) || !isSyncText(record)
  ) {
    throw unreadable();
  }
  return { entryJson, statementJson, newRecoveryCode, newVerifier, meta, deviceKeys, pin, record };
}

function wrapRecovery(handle: RecoveryHandle): RecoveryAdapter {
  return {
    acceptBundle: (bundleJson, anchor, kitGeneration) => {
      try {
        handle.acceptBundle(bundleJson, anchor, kitGeneration);
      } catch (error) {
        coded(error);
      }
    },
    prepare: (password, secretKeyKit) => {
      try {
        return recoveryPrepared(parseFromCore(handle.prepare(password, secretKeyKit)));
      } catch (error) {
        return coded(error);
      }
    },
    dispose: () => handle.free(),
  };
}

function wrap(core: VaultCoreHandle, sync: VaultSyncStatic): VaultCoreAdapter {
  return {
    list: () => guard(core, () => parse<ItemSummary[]>(core.list())),
    get: (id) => guard(core, () => parse<ItemSummary>(core.get(id))),
    reveal: (id, field) => guard(core, () => core.reveal(id, field)),
    totp: (id, now) => guard(core, () => parse<{ code: string; validForSeconds: number }>(core.totp(id, now))),
    save: (draft, now) => guard(core, () => {
      const raw = parse<{ item: ItemSummary }>(core.save(encodeForCore(draft), now));
      return { item: raw.item, delta: delta(raw) };
    }),
    remove: (id, now) => guard(core, () => ({ delta: delta(parse<unknown>(core.remove(id, now))) })),
    acknowledge: (revisionId) => guard(core, () => wholeDelta(parse<unknown>(core.acknowledge(revisionId)))),
    collections: () => guard(core, () => parse<{ id: string; name: string; items: number }[]>(core.collections())),
    importRevision: (bytes, now) => guard(core, () => {
      const raw = parse<{ outcome: ImportResult["outcome"] }>(core.importRevision(bytes, now));
      return { outcome: raw.outcome, delta: delta(raw) };
    }),
    exportRevision: (item, revision) => guard(core, () => core.exportRevision(item, revision)),
    openSync: (meta, deviceKeys, pin, state, origin) => guard(core, () =>
      wrapSync(sync.open(core, JSON.stringify(meta), JSON.stringify(deviceKeys), JSON.stringify(pin), state, origin), core)),
    prepareOwnerClaim: (existingDeviceId, existingDeviceKeys) => guard(core, () => {
      if (typeof core.prepareOwnerClaim !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      const raw = parse<unknown>(
        core.prepareOwnerClaim(existingDeviceId, existingDeviceKeys ? JSON.stringify(existingDeviceKeys) : undefined),
      );
      if (!isRecord(raw)) throw unreadable();
      const { account, deviceId, ownerRootSignKey, entryJson, deviceKeys, pin } = raw;
      if (
        typeof account !== "string" || typeof deviceId !== "string" ||
        typeof ownerRootSignKey !== "string" || !/^[0-9a-f]{64}$/.test(ownerRootSignKey) ||
        typeof entryJson !== "string" || !isEnvelope(deviceKeys) || !isSyncPin(pin)
      ) {
        throw unreadable();
      }
      return { account, deviceId, ownerRootSignKey, entryJson, deviceKeys, pin };
    }),
    verifyOwnership: (meta, deviceKeys, origin, fetch) => guard(core, () => {
      if (typeof sync.verifyOwnership !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return sync.verifyOwnership(core, JSON.stringify(meta), JSON.stringify(deviceKeys), origin, fetch);
    }),
    heapBytes: () => core.heapBytes(),
    dispose: () => core.free(),
  };
}

function checkSize(persisted: PersistedVault): void {
  if (persisted.revisions.length > MAX_REVISIONS) {
    throw new CoreError("memory", "This vault has more records than the web client will open.");
  }
}

/**
 * Run a loader once, on first use, and keep its bindings. A module whose `abi_version()` differs from `WASM_ABI_VERSION`
 * is refused, and a failed load is not kept, so the next call tries again.
 */
export function loadedBindings<T extends WasmBindings>(load: () => Promise<T>): () => Promise<T> {
  let ready: Promise<T> | undefined;
  return () => {
    ready ??= (async () => {
      const loaded = await load();
      if (loaded.abi_version() !== WASM_ABI_VERSION) throw new CoreError("abi", "The vault core and this web build do not match.");
      return loaded;
    })();
    ready.catch(() => {
      ready = undefined;
    });
    return ready;
  };
}

/**
 * Bind the vault operations to a loader. The loader runs once, on first use: it instantiates the module (the app's
 * `init()`) and returns its bindings. A module whose ABI differs from `WASM_ABI_VERSION` is refused.
 */
export function bindVaultWasm(load: () => Promise<WasmBindings>): VaultWasm {
  const bindings = loadedBindings(load);
  return {
    async createVault(password, kdf, deviceId, nowSeconds) {
      const wasm = await bindings();
      try {
        assertKdfSupported(kdf, wasm.kdf_capacity_kib());
        const made = wasm.VaultCore.create(password, JSON.stringify(kdf), deviceId, nowSeconds);
        const raw = parse<{ kit: string; persisted: unknown }>(made.resultJson);
        return { adapter: wrap(made.core, wasm.VaultSync), result: { kit: raw.kit, persisted: decodePersisted(raw.persisted) } };
      } catch (error) {
        return coded(error);
      }
    },
    async openVault(persisted, password, secretKeyKit) {
      const wasm = await bindings();
      try {
        if (persisted.meta.format !== VAULT_FORMAT) throw new CoreError("format", "The stored vault has an unknown format.");
        checkSize(persisted);
        assertKdfSupported(persisted.meta.kdf, wasm.kdf_capacity_kib());
        return wrap(wasm.VaultCore.open(encodeForCore(persisted), password, secretKeyKit), wasm.VaultSync);
      } catch (error) {
        return coded(error);
      }
    },
    async openVaultWithPrf(persisted, output, contextJson, kdfSaltHex, envelope) {
      try {
        if (output.length !== 32) throw new CoreError("invalid", "The passkey output is not valid.");
        const wasm = await bindings();
        if (persisted.meta.format !== VAULT_FORMAT) throw new CoreError("format", "The stored vault has an unknown format.");
        checkSize(persisted);
        return wrap(
          wasm.vault_open_with_prf(encodeForCore(persisted), output, contextJson, kdfSaltHex, JSON.stringify(envelope)),
          wasm.VaultSync,
        );
      } catch (error) {
        return coded(error);
      } finally {
        output.fill(0);
      }
    },
    async generatePassword(options) {
      const wasm = await bindings();
      try {
        return wasm.generate_password(JSON.stringify(options));
      } catch (error) {
        return coded(error);
      }
    },
    async startRecovery(code, account) {
      const wasm = await bindings();
      try {
        return wrapRecovery(wasm.RecoveryNew.start(code, account));
      } catch (error) {
        return coded(error);
      }
    },
  };
}
