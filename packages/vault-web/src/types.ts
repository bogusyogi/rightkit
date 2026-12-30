// The vault's record format as the browser sees it. Every rule here mirrors rightkit-password-vault (format /3); the
// Rust core compiled to WebAssembly is the only implementation of the cryptography. This file names the constants and
// shapes the TypeScript side validates, so a value that does not match them is refused before it is read or written.

/** Vault file format written by the core. */
export const VAULT_FORMAT = "rightkit-password-vault/3";

/** Argon2id cost. The bounds are the core's `KdfParams::validate`; a record outside them is refused, never clamped. */
export interface KdfParams {
  readonly memoryKib: number;
  readonly iterations: number;
  readonly lanes: number;
}
export const KDF_BOUNDS = {
  minMemoryKib: 64 * 1024,
  maxMemoryKib: 1024 * 1024,
  minIterations: 2,
  maxIterations: 16,
  minLanes: 1,
  maxLanes: 16,
} as const;
/** `KdfParams::recommended()`: 64 MiB, 3 passes, 4 lanes. */
export const KDF_RECOMMENDED: KdfParams = { memoryKib: 64 * 1024, iterations: 3, lanes: 4 };

/** XChaCha20-Poly1305 envelope, hex-encoded: `n` is the nonce, `c` the ciphertext with its tag. */
export interface Envelope {
  readonly n: string;
  readonly c: string;
}

/** Ceiling on one sealed revision, in bytes. A larger record is refused, never stored or read. */
export const MAX_ENVELOPE_BYTES = 1024 * 1024;
/** Ceiling on the parents a revision names. */
export const MAX_PARENTS = 64;
/** Ceiling on the retired collection keys a collection record carries. */
export const MAX_OLD_KEYS = 4096;
const MAX_ID_CHARS = 128;
const MAX_CURSOR_CHARS = 512;

export const ITEM_KINDS = ["login", "passkey", "api_credential", "ssh_key", "card", "note", "identity", "password", "record"] as const;
export type ItemKind = (typeof ITEM_KINDS)[number];

/** What the UI may see of an item. Secret values are only returned by `reveal`. */
export interface ItemSummary {
  readonly id: string;
  readonly collection: string;
  readonly kind: ItemKind;
  readonly title: string;
  readonly username: string | null;
  readonly origins: readonly string[];
  readonly fields: Readonly<Record<string, string>>;
  readonly secretFields: readonly string[];
  /** The item can make a one-time code (`totp`). */
  readonly hasCode: boolean;
  readonly revision: string;
  readonly updatedAt: number;
  /** The record type, when the item names one. */
  readonly template?: string;
}

export interface ItemDraft {
  readonly id?: string;
  readonly collection: string;
  readonly kind: ItemKind;
  /** The record type of a new item. An item keeps its type, so an edit names none. */
  readonly template?: string;
  readonly title: string;
  readonly username?: string;
  readonly origins: readonly string[];
  readonly fields: Readonly<Record<string, string>>;
  /** The complete secret set of the item. The core replaces the stored set with it. */
  readonly secrets: Readonly<Record<string, string>>;
}

/** One search hit: an id plus the few non-secret fields a list row shows. */
export interface SearchHit {
  readonly id: string;
  readonly kind: ItemKind;
  readonly title: string;
  readonly username: string | null;
  readonly origin: string | null;
}

export interface PasswordOptions {
  readonly length?: number;
  readonly lower?: boolean;
  readonly upper?: boolean;
  readonly digits?: boolean;
  readonly symbols?: boolean;
}

// ---------------------------------------------------------------------------------------------------------------
// What storage may hold. Nothing in these types is plaintext: ids, public header fields, sealed bytes and counters.
// ---------------------------------------------------------------------------------------------------------------

/**
 * The stored vault: `file` is the whole sealed format 3 file (base64), with its manifest and integrity value. The other
 * fields repeat what is public in it. `recoveryWrap` is the root key wrapped for the printed recovery code,
 * `passkeyWrap` for the recovery passkey.
 */
export interface VaultMeta {
  readonly format: string;
  readonly suite: number;
  readonly vaultId: string;
  readonly kdf: KdfParams;
  readonly saltHex: string;
  readonly deviceId: string;
  readonly file: string;
  readonly recoveryWrap?: string;
  readonly passkeyWrap?: string;
}

/** Ceiling on the base64 text of the stored vault file. */
export const MAX_FILE_CHARS = 64 * 1024 * 1024;

/** A collection: opaque id, the collection key wrapped under the root key (current and retired epochs), the name sealed. */
export interface StoredCollection {
  readonly id: string;
  readonly epoch: number;
  readonly key: Envelope;
  readonly oldKeys: readonly { readonly epoch: number; readonly key: Envelope }[];
  readonly name: Envelope;
}

/** One revision as the core's `RevisionEnvelope::to_bytes` writes it. The bytes are opaque ciphertext here. */
export interface StoredRevision {
  readonly revisionId: string;
  readonly itemId: string;
  readonly collectionId: string;
  readonly epoch: number;
  readonly tombstone: boolean;
  /** Vault revision ids of the parents. Ids only, as in the core's envelope. */
  readonly parents: readonly string[];
  readonly bytes: Uint8Array;
}

/** A change waiting for the sync layer. It names the revision whose row holds the bytes it will send. */
export interface PendingOp {
  readonly opId: string;
  readonly revisionId: string;
  readonly attempts: number;
  readonly createdAt: number;
}

export interface SyncCursor {
  readonly scope: string;
  readonly cursor: string;
}

/** Everything the core needs to open a vault, read from storage: header, collections, revision rows and the queue. */
export interface PersistedVault {
  readonly meta: VaultMeta;
  readonly collections: readonly StoredCollection[];
  readonly revisions: readonly StoredRevision[];
  readonly queue: readonly PendingOp[];
}

/**
 * What a core operation changed, to be written in one storage transaction. `dequeue` names operations the sync layer
 * acknowledged; their revisions are in `deleteRevisionIds` only when no head needs them any more.
 */
export interface PersistDelta {
  readonly meta?: VaultMeta;
  readonly putCollections: readonly StoredCollection[];
  readonly putRevisions: readonly StoredRevision[];
  readonly deleteRevisionIds: readonly string[];
  readonly enqueue: readonly PendingOp[];
  readonly dequeue: readonly string[];
}

// ---------------------------------------------------------------------------------------------------------------
// Shape guards. A record passes only with exactly the fields named here, so a plaintext field added by mistake is
// refused at the door, both when it is written and when it is read back.
// ---------------------------------------------------------------------------------------------------------------

export const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** An id the core issued: letters, digits and `_ - . :`, bounded. */
export const isId = (v: unknown): v is string =>
  typeof v === "string" && v.length > 0 && v.length <= MAX_ID_CHARS && /^[A-Za-z0-9_.:-]+$/.test(v);

const isHex = (v: unknown): v is string =>
  typeof v === "string" && v.length <= MAX_ENVELOPE_BYTES * 2 && /^(?:[0-9a-f]{2})*$/i.test(v);

const hasOnly = (v: Record<string, unknown>, keys: readonly string[]): boolean =>
  Object.keys(v).every((k) => keys.includes(k));

const isSafeCount = (v: unknown): v is number => Number.isSafeInteger(v);

export function isEnvelope(v: unknown): v is Envelope {
  return isRecord(v) && hasOnly(v, ["n", "c"]) && isHex(v["n"]) && isHex(v["c"]);
}

function isKdf(v: unknown): v is KdfParams {
  return isRecord(v) && hasOnly(v, ["memoryKib", "iterations", "lanes"]) && isSafeCount(v["memoryKib"]) &&
    isSafeCount(v["iterations"]) && isSafeCount(v["lanes"]);
}

export function isVaultMeta(v: unknown): v is VaultMeta {
  return isRecord(v) && hasOnly(v, ["format", "suite", "vaultId", "kdf", "saltHex", "deviceId", "file", "recoveryWrap", "passkeyWrap"]) &&
    typeof v["format"] === "string" && isSafeCount(v["suite"]) && isId(v["vaultId"]) && isId(v["deviceId"]) && isKdf(v["kdf"]) &&
    isHex(v["saltHex"]) && typeof v["file"] === "string" && v["file"].length <= MAX_FILE_CHARS && /^[A-Za-z0-9+/]+={0,2}$/.test(v["file"]) &&
    ["recoveryWrap", "passkeyWrap"].every((k) => v[k] === undefined || (typeof v[k] === "string" && v[k].length <= 4096));
}

export function isStoredCollection(v: unknown): v is StoredCollection {
  return isRecord(v) && hasOnly(v, ["id", "epoch", "key", "oldKeys", "name"]) && isId(v["id"]) &&
    isSafeCount(v["epoch"]) && isEnvelope(v["key"]) && isEnvelope(v["name"]) &&
    Array.isArray(v["oldKeys"]) && v["oldKeys"].length <= MAX_OLD_KEYS &&
    v["oldKeys"].every((o) => isRecord(o) && hasOnly(o, ["epoch", "key"]) && isSafeCount(o["epoch"]) && isEnvelope(o["key"]));
}

export function isStoredRevision(v: unknown): v is StoredRevision {
  return isRecord(v) && hasOnly(v, ["revisionId", "itemId", "collectionId", "epoch", "tombstone", "parents", "bytes"]) &&
    isId(v["revisionId"]) && isId(v["itemId"]) && isId(v["collectionId"]) && isSafeCount(v["epoch"]) &&
    typeof v["tombstone"] === "boolean" && Array.isArray(v["parents"]) &&
    v["parents"].length <= MAX_PARENTS && v["parents"].every(isId) &&
    v["bytes"] instanceof Uint8Array && v["bytes"].byteLength <= MAX_ENVELOPE_BYTES;
}

export function isPendingOp(v: unknown): v is PendingOp {
  return isRecord(v) && hasOnly(v, ["opId", "revisionId", "attempts", "createdAt"]) && isId(v["opId"]) &&
    isId(v["revisionId"]) && isSafeCount(v["attempts"]) && isSafeCount(v["createdAt"]);
}

export function isSyncCursor(v: unknown): v is SyncCursor {
  return isRecord(v) && hasOnly(v, ["scope", "cursor"]) && isId(v["scope"]) &&
    typeof v["cursor"] === "string" && v["cursor"].length <= MAX_CURSOR_CHARS;
}

// ---------------------------------------------------------------------------------------------------------------
// The sync records: what keeps a browser a device of the account. The device keys are a sealed envelope, the pin is
// public roster position, and the sync state and recovery record are text the core produced under the root key.
// ---------------------------------------------------------------------------------------------------------------

/** Ceiling on one stored sync text (the sync state or a recovery record), in characters. */
export const MAX_SYNC_TEXT_CHARS = 16 * 1024 * 1024;

/** The roster position this browser verified when it joined (the core's `PinWire`). */
export interface SyncPin {
  readonly rootDevice: string;
  readonly rosterSeq: number;
  readonly rosterHash: string;
  readonly generation: number;
}

/** The core's status object for a sync step, passed through to the UI unchanged. */
export type SyncStatus = Readonly<Record<string, unknown>>;

/**
 * The status codes a sync caller must act on. `self_revoked` and `server_contradicts_roster` are the core's verdict after it
 * re-read the signed roster. `auth` is unverified: the server refused this device, or sign-in failed, with or without an
 * answer, so `syncRefusal` names it only when the `sync.pass` result's `serverRefused` is true.
 */
export type SyncRefusal = "self_revoked" | "server_contradicts_roster" | "auth";

/** The refusal named by a `sync.pass` result, or undefined. Only `status.code` and `serverRefused` are read. */
export function syncRefusal(pass: { readonly status: SyncStatus; readonly serverRefused: boolean }): SyncRefusal | undefined {
  const code = pass.status["code"];
  if (code === "self_revoked" || code === "server_contradicts_roster") return code;
  return code === "auth" && pass.serverRefused ? code : undefined;
}

export function isSyncPin(v: unknown): v is SyncPin {
  return isRecord(v) && hasOnly(v, ["rootDevice", "rosterSeq", "rosterHash", "generation"]) && isId(v["rootDevice"]) &&
    isSafeCount(v["rosterSeq"]) && isHex(v["rosterHash"]) && isSafeCount(v["generation"]);
}

export const isSyncText = (v: unknown): v is string => typeof v === "string" && v.length <= MAX_SYNC_TEXT_CHARS;
