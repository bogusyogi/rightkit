// The JS <-> WebAssembly boundary of the vault core. The app loads the generated wasm-bindgen package and passes its
// bindings in (`bindVaultWasm`); this package never imports the module by path. The core does every cryptographic
// operation and keeps every key in wasm linear memory. This file converts between the package's JSON and bytes surface
// and the typed adapter below, validates what comes back, and enforces the memory ceiling.
import { BoundaryError, decodeDelta, decodePersisted, encodeForCore, parseFromCore } from "./envelope-json.js";
import type { RecoveryMachineHandle, RecoveryMachineStatic, RecoverySheetBindings, RecoverySheetData, SignInMachineHandle, SignInMachineStatic, SignUpMachineHandle, SignUpMachineStatic } from "./signup.js";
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
  type ItemKind,
  VAULT_FORMAT,
  type VaultMeta,
} from "./types.js";
import type { PrfCreateOptions } from "./enroll/protocol.js";
import type { PrfEnrollmentSteps, PrfUnlockedInput } from "./enroll/wasm.js";

/** The boundary version. The app's wasm build must report the same number, or the vault is refused. */
export const WASM_ABI_VERSION = 15;

/** Ceiling on the wasm heap, in bytes. The Argon2id working set at the recommended cost is 64 MiB; the rest is the vault. */
export const WASM_HEAP_CEILING_BYTES = 256 * 1024 * 1024;

/** The most revisions a client opens. A larger vault is refused rather than half-loaded. */
export const MAX_REVISIONS = 50_000;

/** What the core's own refusals start with (`error.rs`). */
const CORE_CODES = [
  "unlock_failed", "stale_prf", "unsupported", "kdf_out_of_range", "kdf_unsupported", "format", "locked", "unknown", "invalid",
  "conflict", "memory", "internal", "pair_mismatch", "pair_burned", "pair_order", "sign_in", "throttled", "expired",
  "recovery_invalid", "recovery_code_missing", "recovery_codes_differ", "bundle_invalid", "roster_invalid", "rollback", "sync",
  "folder_synced", "field_invalid", "vault_exists", "backup_invalid", "password_required",
] as const;

/** Why the master password step of a sign-in failed (`SignInMachine.failure`). */
export type SignInFailure = "wrong_master_password" | "sign_in_ended" | "too_many_attempts" | "server_unreachable" | "server_refused";

export type CoreErrorCode = (typeof CORE_CODES)[number] | "abi" | "busy" | SignInFailure;

/** An error from the vault core or this boundary. The message is a fixed string; it never carries vault content. */
export class CoreError extends Error {
  /** The name of the field a `field_invalid` refused. Never its value. */
  field?: string;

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
  collections(): string;
  importRevision(bytes: Uint8Array, nowSeconds: number): string;
  exportRevision(itemId: string, revisionId: string): Uint8Array;
  importFile?(source: string, bytes: Uint8Array, folder: string | undefined, nowSeconds: number, folders?: string): string;
  importPreview?(source: string, bytes: Uint8Array, folder: string | undefined, folders: string | undefined): string;
  checkUp?(nowSeconds: number): string;
  exportBackup?(password: string, nowSeconds: number): BackupFile;
  firstDownloadDone?(): boolean;
  browse?(queryJson: string): string;
  trash?(nowSeconds: number): string;
  itemForm?(itemId: string): string;
  manage?(actionJson: string, nowSeconds: number): string;
  openSyncAddress(sealed: string): string;
  changePasswordLocal?(currentPassword: string, newPassword: string): string;
  recoveryPasskeyBegin?(sealedAddress: string | undefined): string;
  recoveryPasskeyFinish?(output: Uint8Array, nowSeconds: number): string;
  recoveryPasskeyStatus?(): boolean;
  unshownRecoveryCode?(): string | undefined;
  recoveryCodeShown?(): string;
  heapBytes(): number;
  free(): void;
}

/** The static half of the `VaultCore` class: the two ways a core is made. */
export interface VaultCoreStatic {
  create(password: string, kdfJson: string, deviceId: string, nowSeconds: number): { core: VaultCoreHandle; resultJson: string };
  /** `open`, keeping when the password was given: passkey unlock can be turned on just after it without asking again. */
  openAt(persistedJson: string, password: string, nowSeconds: number): VaultCoreHandle;
  restoreBackup?(bytes: Uint8Array, password: string, deviceId: string, vaultPresent: boolean): { core: VaultCoreHandle; persisted: string; report: string };
}

/** A backup to save, as the core made it. The desktop opens the same file. */
export interface BackupFile {
  readonly bytes: Uint8Array;
  readonly name: string;
  readonly attachmentsLeftOut: number;
}

export interface RestoreReport {
  readonly account: string;
  /** When the backup was made, in Unix seconds. */
  readonly createdAt: number;
  readonly items: number;
  readonly inTrash: number;
  readonly folders: number;
  readonly attachmentsLeftOut: number;
}

/** A row by its place in the file, and a fixed reason. No value from the file. */
export interface ImportRow {
  readonly row: string;
  readonly reason: string;
}

export interface ImportPreview {
  readonly counts: readonly { readonly kind: ItemKind; readonly count: number }[];
  readonly already_present: number;
  readonly other_content: number;
  readonly unreadable: number;
  readonly failed: number;
  readonly duplicates: readonly ImportRow[];
  readonly refused: readonly ImportRow[];
}

/** An item that needs attention: of `weak`, `reused` and `old`. */
export interface CheckUpItem {
  readonly id: string;
  readonly issues: readonly ("weak" | "reused" | "old")[];
}

export type ImportFolders = "keep" | "flatten";

/** The surface of one `VaultSync` instance: this browser's sync with the account's server. */
export interface VaultSyncHandle {
  pass(core: VaultCoreHandle, fetch: SyncFetch, nowMs: number): string;
  changePassword?(core: VaultCoreHandle, currentPassword: string, newPassword: string, fetch: SyncFetch, nowMs: number): string;
  /** The pinned `https://host` this sync may call. */
  origin(): string;
  free(): void;
}

export interface VaultSyncStatic {
  open(
    core: VaultCoreHandle,
    metaJson: string,
    deviceKeysJson: string,
    pinJson: string,
    state: string | undefined,
    sealedAddress: string,
  ): VaultSyncHandle;
}

/** The exports the app passes in: the generated package's namespace, after its `init()` has run. */
export interface WasmBindings {
  abi_version(): number;
  kdf_capacity_kib(): number;
  generate_password(optionsJson: string): string;
  item_forms?(): string;
  password_strength?(password: string, about: string[]): string;
  VaultCore: VaultCoreStatic;
  VaultSync: VaultSyncStatic;
  SignUpMachine?: SignUpMachineStatic;
  SignInMachine?: SignInMachineStatic;
  RecoveryMachine?: RecoveryMachineStatic;
  recovery_sheet?: RecoverySheetBindings["recovery_sheet"];
  recovery_sheet_pdf?: RecoverySheetBindings["recovery_sheet_pdf"];
  totp_enroll_prepare?(email: string, issuer: string): string;
  totp_enroll_verify?(seed: string, code: string, nowSeconds: number): boolean;
  vault_open_with_prf(persistedJson: string, prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): VaultCoreHandle;
}

/** One sync step's answer: the status to show, the sync state and the whole vault, for one storage write. */
export type SyncProblem = "storage_withdrawn" | "storage_unavailable" | "device_removed" | "device_refused";

export interface SyncReport {
  readonly status: SyncStatus;
  /** The signed roster this pass verified, as `reconcile_roster`'s `entriesJson`. Null when the pass verified none. */
  readonly roster: string | null;
  /** Why syncing stopped, where the person can do something about it. */
  readonly problem_code?: SyncProblem | null;
  readonly state: string;
  readonly persisted: Omit<PersistedVault, "queue">;
  /** The server has everything that is here. */
  readonly sent: boolean;
  /** The server has the vault's header as it is here: a new recovery code works from then on. */
  readonly headerSent: boolean;
  /** The core has more to do: store this answer, then run the same step again. */
  readonly more?: boolean;
  readonly passwordChanged?: boolean;
  /** The password changed and the server has not yet been given everything. */
  readonly syncOwed?: boolean;
}

/** One vault's sync with the server. Opened on first use after unlock; dispose it with the vault. */
export interface SyncAdapter {
  readonly origin: string;
  pass(fetch: SyncFetch, nowMs: number): SyncReport;
  /** Sign-up's first sync. The core runs its passes and marks `machine` done when everything was sent. */
  firstSync(machine: SignUpMachineHandle, fetch: SyncFetch, nowMs: number): SyncReport;
  changePassword(currentPassword: string, newPassword: string, fetch: SyncFetch, nowMs: number): SyncReport;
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
  /** The new header record. */
  readonly persisted: Omit<PersistedVault, "queue">;
}

/** The vault sign-up made: its core, its header record and the two sync records, to store in one write. */
export interface SignedUpVault {
  readonly adapter: VaultCoreAdapter;
  readonly meta: VaultMeta;
  readonly deviceKeys: Envelope;
  readonly pin: SyncPin;
  readonly address?: string;
  readonly newRecoveryCode?: string;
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
  totp(itemId: string, nowSeconds: number): TotpCode;
  save(draft: ItemDraft & { readonly keepSecrets?: readonly string[] }, nowSeconds: number): SaveResult;
  remove(itemId: string, nowSeconds: number): RemoveResult;
  collections(): { id: string; name: string; items: number }[];
  importRevision(bytes: Uint8Array, nowSeconds: number): ImportResult;
  exportRevision(itemId: string, revisionId: string): Uint8Array;
  /** The recovery sheet of the sign-up under way, from this open vault. */
  recoverySheet(machine: SignUpMachineHandle): Promise<RecoverySheetData>;
  /** The vault screen's list. Counting and matching are the core's. */
  browse(query: BrowseQuery): BrowsePage;
  trash(nowSeconds: number): Trash;
  itemForm(itemId: string): ItemForm;
  /** `delta` is absent when nothing changed. */
  manage(action: ManageAction, nowSeconds: number): ManageResult & { delta?: PersistDelta };
  /** Import another manager's export. `delta` is written in one transaction. */
  importFile(source: string, bytes: Uint8Array, folder: string | undefined, nowSeconds: number, folders?: ImportFolders): { report: ImportFileReport; delta: PersistDelta };
  /** What `importFile` would do; nothing is written. */
  importPreview(source: string, bytes: Uint8Array, folder: string | undefined, folders?: ImportFolders): ImportPreview;
  checkUp(nowSeconds: number): readonly CheckUpItem[];
  /** The master password is checked first. */
  exportBackup(password: string, nowSeconds: number): BackupFile;
  firstDownloadDone(): boolean;
  /** This vault's sync for this browser: its device keys, roster pin and saved state. `origin` is `https://host`. */
  openSync(meta: VaultMeta, deviceKeys: Envelope, pin: SyncPin, state: string | undefined, sealedAddress: string): SyncAdapter;
  /** The sealed address sign-up's first sync goes to, to store before the sync is opened. */
  syncAddress(machine: SignUpMachineHandle): string;
  /** The address behind a stored sealed one, to show it. */
  openSyncAddress(sealed: string): string;
  changePasswordLocal(currentPassword: string, newPassword: string): PersistDelta;
  /** WebAuthn create options for a recovery passkey. The core refuses a vault that does not sync. */
  recoveryPasskeyBegin(sealedAddress: string | undefined): RecoveryPasskeyOptions;
  recoveryPasskeyFinish(output: Uint8Array, nowSeconds: number): PersistDelta;
  recoveryPasskeyEnabled(): boolean;
  /** A password reset's new recovery code the person has not confirmed seeing. */
  unshownRecoveryCode(): string | undefined;
  recoveryCodeShown(): PersistDelta;
  /** Start `steps` from this open vault. The core refuses `password_required` unless the password opened it just now. */
  beginPasskeyUnlock(steps: PrfEnrollmentSteps, input: PrfUnlockedInput, nowMs: number): PrfCreateOptions;
  heapBytes(): number;
  dispose(): void;
}

/** What the core asks the page to create a recovery passkey with. */
export interface RecoveryPasskeyOptions {
  readonly rpName: string;
  readonly userId: string;
  readonly userName: string;
  readonly challenge: string;
  readonly prfSalt: string;
}

/** An item's current one-time code. `period`: how long each code lasts, in seconds. */
export interface TotpCode {
  readonly code: string;
  readonly validForSeconds: number;
  readonly period: number;
}

export interface TrashRow {
  readonly id: string;
  readonly kind: ItemKind;
  readonly title: string;
  readonly username: string | null;
  readonly origin: string | null;
  /** Unix seconds. */
  readonly trashedAt: number;
  /** Whole days until it is deleted for good, rounded up. */
  readonly daysLeft: number;
}

export interface Trash {
  /** How long an item stays before it is deleted for good. */
  readonly retentionDays: number;
  readonly rows: readonly TrashRow[];
}

export type ManageAction =
  | { readonly do: "trash" | "restore"; readonly id: string }
  | { readonly do: "empty_trash" }
  /** The worker asks this itself. */
  | { readonly do: "purge_due"; readonly server: boolean }
  | { readonly do: "add_folder"; readonly name: string }
  /** A device that already holds the folder keeps the name it has. */
  /** `server` is the worker's to say, whatever the page sends: a synced vault's folder keeps its name. */
  | { readonly do: "rename_folder"; readonly id: string; readonly name: string; readonly server?: boolean }
  | { readonly do: "move"; readonly id: string; readonly folder: string };

export interface ManageResult {
  /** The items the action changed or deleted. */
  readonly items: readonly string[];
  /** The folder an `add_folder` made. */
  readonly folder: string | null;
  /** Items an `empty_trash` left, because two devices changed them at once. */
  readonly kept: number;
}

export type FieldInput =
  | "text" | "multiline" | "date" | "month" | "url" | "email" | "phone" | "number" | "country" | "reference"
  | "secret" | "card_number" | "card_expiry" | "pin" | "one_time_seed";

export interface FormField {
  /** The key of the value: in the draft's `secrets` when `secret`, in `fields` otherwise. */
  readonly name: string;
  /** The owner's own label; null for a field of the vault, which the app words. */
  readonly label: string | null;
  readonly input: FieldInput;
  readonly secret: boolean;
  readonly required: boolean;
  /** What a Generate control makes; absent where there is none. */
  readonly generate?: "password" | "pin" | "username";
}

/** Which fields an item type has, in the order an editor shows them. */
export interface ItemForm {
  readonly template: string;
  readonly kind: ItemKind;
  readonly username: boolean;
  readonly websites: boolean;
  readonly addresses: boolean;
  readonly custom_fields: boolean;
  readonly editable: boolean;
  readonly fields: readonly FormField[];
}

export type WeakReason =
  | "too_short" | "few_character_classes" | "common_password" | "keyboard_pattern" | "sequence" | "repetition"
  | "low_variety" | "contains_account_name";

export interface PasswordStrength {
  /** 0 to 4. */
  readonly score: number;
  /** Check-up would report it. */
  readonly weak: boolean;
  readonly reasons: readonly WeakReason[];
  /** Whether the vault would take it as a master password. */
  readonly master: boolean;
}

export interface BrowseQuery {
  readonly text?: string;
  readonly kind?: ItemKind;
  readonly collection?: string;
  /** How many matches to pass over. */
  readonly offset?: number;
  /** Rows at most: 200 without one, and never more. */
  readonly limit?: number;
}

export interface BrowseRow {
  readonly id: string;
  readonly kind: ItemKind;
  readonly title: string;
  readonly username: string | null;
  readonly origin: string | null;
  readonly collection: string;
  readonly updatedAt: number;
  /** The record type, when the item names one. */
  readonly template?: string;
}

export interface BrowsePage {
  readonly total: number;
  /** Items in the trash. They are in none of the other numbers. */
  readonly trashed: number;
  /** `kind: null` is the list without a type filter. */
  readonly tabs: readonly { readonly kind: ItemKind | null; readonly count: number }[];
  readonly folders: readonly { readonly id: string; readonly name: string; readonly count: number }[];
  readonly rows: readonly BrowseRow[];
  readonly more: number;
}

/** What an import did. No value from the file is in it. */
export interface ImportFileReport {
  readonly saved: number;
  readonly skipped: number;
  readonly failed: readonly string[];
  readonly rejected: number;
}

/** The module-level operations, bound to one loader. */
export interface VaultWasm {
  createVault(password: string, kdf: KdfParams, deviceId: string, nowSeconds: number): Promise<{ adapter: VaultCoreAdapter; result: CreateResult }>;
  /** `nowSeconds` is when the password was given. */
  openVault(persisted: PersistedVault, password: string, nowSeconds: number): Promise<VaultCoreAdapter>;
  /** A backup as a new vault. The core refuses when `vaultPresent`. */
  restoreBackup(bytes: Uint8Array, password: string, deviceId: string, vaultPresent: boolean): Promise<{ adapter: VaultCoreAdapter; persisted: Omit<PersistedVault, "queue">; report: RestoreReport }>;
  /** Open the stored vault with a remembered-browser passkey PRF output. Zeroes `output` on every path. */
  openVaultWithPrf(persisted: PersistedVault, output: Uint8Array, contextJson: string, kdfSaltHex: string, envelope: Envelope): Promise<VaultCoreAdapter>;
  generatePassword(options: PasswordOptions): Promise<string>;
  itemForms(): Promise<readonly ItemForm[]>;
  passwordStrength(password: string, about: readonly string[]): Promise<PasswordStrength>;
  startSignUp(clientId: string, redirectUri: string, workerHashesJson: string, checkpoint: string | undefined): Promise<SignUpMachineHandle>;
  signInMachine(): Promise<SignInMachineHandle>;
  signInStatic?(): Promise<SignInMachineStatic>;
  recoveryMachine?(): Promise<{ staticHandle: RecoveryMachineStatic; instance: RecoveryMachineHandle }>;
  totpEnrollPrepare?(email: string, issuer: string): Promise<{ seed: string; uri: string }>;
  totpEnrollVerify?(seed: string, code: string, nowSeconds: number): Promise<boolean>;
  /** The vault `machine` just made or joined, once, or undefined. `address` is set for a joined one. */
  takeSignedUp(machine: Pick<SignUpMachineHandle, "takeVault">): Promise<SignedUpVault | undefined>;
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
/** The code of a refusal the core threw outside a guarded call, or nothing. Its text is not passed on. */
export function refusalCode(error: unknown): CoreErrorCode | undefined {
  if (error instanceof WebAssembly.RuntimeError) return "memory";
  const code = error instanceof Error ? /^([a-z_]+):/.exec(error.message)?.[1] : undefined;
  return CORE_CODES.find((known) => known === code);
}

export function coded(error: unknown): never {
  if (error instanceof CoreError) throw error;
  const text = error instanceof Error ? error.message : String(error);
  if (error instanceof WebAssembly.RuntimeError || /memory/i.test(text)) {
    throw new CoreError("memory", "The browser ran out of memory for the vault.");
  }
  if (error instanceof BoundaryError) throw new CoreError("internal", "The vault core returned something unreadable.");
  const match = /^([a-z_]+):\s*(.*)$/s.exec(text);
  const code = match?.[1] as CoreErrorCode | undefined;
  const refused = new CoreError(code ?? "internal", code ? (match?.[2] ?? "") : "The vault core refused the request.");
  const field = (error as { field?: unknown } | null)?.field;
  if (typeof field === "string") refused.field = field;
  throw refused;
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
  const flag = <K extends string>(name: string, key: K): { [P in K]?: boolean } =>
    typeof raw[name] === "boolean" ? ({ [key]: raw[name] } as { [P in K]?: boolean }) : {};
  return {
    status,
    roster,
    state,
    persisted: decodePersisted(raw["persisted"]),
    sent: raw["sent"] === true,
    headerSent: raw["header_sent"] === true,
    problem_code: (raw["problem_code"] ?? null) as SyncProblem | null,
    ...flag("more", "more"),
    ...flag("password_changed", "passwordChanged"),
    ...flag("sync_owed", "syncOwed"),
  };
}

function wrapSync(handle: VaultSyncHandle, core: VaultCoreHandle): SyncAdapter {
  return {
    origin: handle.origin(),
    pass: (fetch, nowMs) => guard(core, () => syncReport(parse<unknown>(handle.pass(core, fetch, nowMs)))),
    firstSync: (machine, fetch, nowMs) => guard(core, () => syncReport(parse<unknown>(machine.firstSync(core, handle, fetch, nowMs)))),
    changePassword: (currentPassword, newPassword, fetch, nowMs) => guard(core, () => {
      if (typeof handle.changePassword !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return syncReport(parse<unknown>(handle.changePassword(core, currentPassword, newPassword, fetch, nowMs)));
    }),
    dispose: () => handle.free(),
  };
}

function wrap(core: VaultCoreHandle, wasm: WasmBindings): VaultCoreAdapter {
  const sync = wasm.VaultSync;
  return {
    beginPasskeyUnlock: (steps, input, nowMs) => steps.beginUnlocked(core, input, nowMs),
    recoverySheet: async (machine) => guard(core, () => {
      const { recovery_sheet, recovery_sheet_pdf } = wasm;
      if (recovery_sheet === undefined || recovery_sheet_pdf === undefined) {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      const { view } = JSON.parse(machine.view()) as { view: { email: string } };
      const code = machine.recoveryCode(core);
      return { code, text: recovery_sheet(view.email, code).text, pdf: recovery_sheet_pdf(view.email, code) };
    }),
    list: () => guard(core, () => parse<ItemSummary[]>(core.list())),
    get: (id) => guard(core, () => parse<ItemSummary>(core.get(id))),
    reveal: (id, field) => guard(core, () => core.reveal(id, field)),
    totp: (id, now) => guard(core, () => parse<TotpCode>(core.totp(id, now))),
    save: (draft, now) => guard(core, () => {
      const raw = parse<{ item: ItemSummary }>(core.save(encodeForCore(draft), now));
      return { item: raw.item, delta: delta(raw) };
    }),
    remove: (id, now) => guard(core, () => ({ delta: delta(parse<unknown>(core.remove(id, now))) })),
    collections: () => guard(core, () => parse<{ id: string; name: string; items: number }[]>(core.collections())),
    importRevision: (bytes, now) => guard(core, () => {
      const raw = parse<{ outcome: ImportResult["outcome"] }>(core.importRevision(bytes, now));
      return { outcome: raw.outcome, delta: delta(raw) };
    }),
    exportRevision: (item, revision) => guard(core, () => core.exportRevision(item, revision)),
    browse: (query) => guard(core, () => {
      if (typeof core.browse !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return parse<BrowsePage>(core.browse(JSON.stringify(query)));
    }),
    itemForm: (id) => guard(core, () => {
      if (typeof core.itemForm !== "function") throw new CoreError("abi", "The vault core and this web build do not match.");
      return parse<ItemForm>(core.itemForm(id));
    }),
    trash: (now) => guard(core, () => {
      if (typeof core.trash !== "function") throw new CoreError("abi", "The vault core and this web build do not match.");
      return parse<Trash>(core.trash(now));
    }),
    manage: (action, now) => guard(core, () => {
      if (typeof core.manage !== "function") throw new CoreError("abi", "The vault core and this web build do not match.");
      const raw = parse<ManageResult & { delta: unknown }>(core.manage(JSON.stringify(action), now));
      const { items, folder, kept } = raw;
      return { items, folder, kept, ...(raw.delta === null ? {} : { delta: delta(raw) }) };
    }),
    importPreview: (source, bytes, folder, folders) => guard(core, () => {
      if (typeof core.importPreview !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return parse<ImportPreview>(core.importPreview(source, bytes, folder, folders));
    }),
    checkUp: (now) => guard(core, () => {
      if (typeof core.checkUp !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return parse<CheckUpItem[]>(core.checkUp(now));
    }),
    exportBackup: (password, now) => guard(core, () => {
      if (typeof core.exportBackup !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      const { bytes, name, attachmentsLeftOut } = core.exportBackup(password, now);
      return { bytes, name, attachmentsLeftOut };
    }),
    firstDownloadDone: () => guard(core, () => core.firstDownloadDone?.() === true),
    importFile: (source, bytes, folder, now, folders) => guard(core, () => {
      if (typeof core.importFile !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      const raw = parse<ImportFileReport>(core.importFile(source, bytes, folder, now, folders));
      const { saved, skipped, failed, rejected } = raw;
      return { report: { saved, skipped, failed, rejected }, delta: delta(raw) };
    }),
    openSync: (meta, deviceKeys, pin, state, address) => guard(core, () =>
      wrapSync(sync.open(core, JSON.stringify(meta), JSON.stringify(deviceKeys), JSON.stringify(pin), state, address), core)),
    syncAddress: (machine) => guard(core, () => machine.syncAddress(core)),
    openSyncAddress: (sealed) => guard(core, () => core.openSyncAddress(sealed)),
    changePasswordLocal: (currentPassword, newPassword) => guard(core, () => {
      if (typeof core.changePasswordLocal !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return wholeDelta(parse<unknown>(core.changePasswordLocal(currentPassword, newPassword)));
    }),
    recoveryPasskeyBegin: (address) => guard(core, () => {
      if (typeof core.recoveryPasskeyBegin !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return parse<RecoveryPasskeyOptions>(core.recoveryPasskeyBegin(address));
    }),
    recoveryPasskeyFinish: (output, now) => guard(core, () => {
      if (typeof core.recoveryPasskeyFinish !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return wholeDelta(parse<unknown>(core.recoveryPasskeyFinish(output, now)));
    }),
    recoveryPasskeyEnabled: () => guard(core, () => {
      if (typeof core.recoveryPasskeyStatus !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return core.recoveryPasskeyStatus();
    }),
    unshownRecoveryCode: () => guard(core, () => core.unshownRecoveryCode?.()),
    recoveryCodeShown: () => guard(core, () => {
      if (typeof core.recoveryCodeShown !== "function") {
        throw new CoreError("abi", "The vault core and this web build do not match.");
      }
      return wholeDelta(parse<unknown>(core.recoveryCodeShown()));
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
        return { adapter: wrap(made.core, wasm), result: { persisted: decodePersisted(parse<unknown>(made.resultJson)) } };
      } catch (error) {
        return coded(error);
      }
    },
    async openVault(persisted, password, nowSeconds) {
      const wasm = await bindings();
      try {
        if (persisted.meta.format !== VAULT_FORMAT) throw new CoreError("format", "The stored vault has an unknown format.");
        checkSize(persisted);
        assertKdfSupported(persisted.meta.kdf, wasm.kdf_capacity_kib());
        return wrap(wasm.VaultCore.openAt(encodeForCore(persisted), password, nowSeconds), wasm);
      } catch (error) {
        return coded(error);
      }
    },
    async restoreBackup(bytes, password, deviceId, vaultPresent) {
      const wasm = await bindings();
      try {
        if (wasm.VaultCore.restoreBackup === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
        const made = wasm.VaultCore.restoreBackup(bytes, password, deviceId, vaultPresent);
        const persisted = decodePersisted(parse<unknown>(made.persisted));
        return { adapter: wrap(made.core, wasm), persisted, report: parse<RestoreReport>(made.report) };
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
          wasm,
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
    async itemForms() {
      const wasm = await bindings();
      if (wasm.item_forms === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      try {
        return parse<ItemForm[]>(wasm.item_forms());
      } catch (error) {
        return coded(error);
      }
    },
    async passwordStrength(password, about) {
      const wasm = await bindings();
      if (wasm.password_strength === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      try {
        return parse<PasswordStrength>(wasm.password_strength(password, [...about]));
      } catch (error) {
        return coded(error);
      }
    },
    async signInMachine() {
      const { SignInMachine } = await bindings();
      if (SignInMachine === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      return new SignInMachine();
    },
    async signInStatic() {
      const { SignInMachine } = await bindings();
      if (SignInMachine === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      return SignInMachine;
    },
    async recoveryMachine() {
      const { RecoveryMachine } = await bindings();
      if (RecoveryMachine === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      return { staticHandle: RecoveryMachine, instance: new RecoveryMachine() };
    },
    async totpEnrollPrepare(email, issuer) {
      const { totp_enroll_prepare } = await bindings();
      if (totp_enroll_prepare === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      try {
        const parsed = parse<unknown>(totp_enroll_prepare(email, issuer));
        if (!isRecord(parsed) || typeof parsed["seed"] !== "string" || typeof parsed["uri"] !== "string") throw unreadable();
        return { seed: parsed["seed"], uri: parsed["uri"] };
      } catch (error) {
        return coded(error);
      }
    },
    async totpEnrollVerify(seed, code, nowSeconds) {
      const { totp_enroll_verify } = await bindings();
      if (totp_enroll_verify === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      try {
        return totp_enroll_verify(seed, code, nowSeconds);
      } catch (error) {
        return coded(error);
      }
    },
    async takeSignedUp(machine) {
      const wasm = await bindings();
      const made = machine.takeVault();
      if (made === undefined) return undefined;
      const adapter = wrap(made.core as VaultCoreHandle, wasm);
      try {
        const persisted = decodePersisted(parse<unknown>(made.persisted));
        const deviceKeys = parse<unknown>(made.deviceKeys);
        const pin = parse<unknown>(made.pin);
        if (!isEnvelope(deviceKeys) || !isSyncPin(pin)) throw unreadable();
        const address = (made as { address?: unknown }).address;
        const newRecoveryCode = (made as { newRecoveryCode?: unknown }).newRecoveryCode;
        return {
          adapter,
          meta: persisted.meta,
          deviceKeys,
          pin,
          ...(typeof address === "string" ? { address } : {}),
          ...(typeof newRecoveryCode === "string" ? { newRecoveryCode } : {}),
        };
      } catch (error) {
        adapter.dispose();
        throw error;
      }
    },
    async startSignUp(clientId, redirectUri, workerHashesJson, checkpoint) {
      const wasm = await bindings();
      if (wasm.SignUpMachine === undefined) throw new CoreError("abi", "The vault core and this web build do not match.");
      return new wasm.SignUpMachine(clientId, redirectUri, workerHashesJson, checkpoint);
    },
  };
}
