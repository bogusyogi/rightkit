// Typed messages between the UI thread and the crypto worker. This is the whole surface the UI has onto the vault:
// ids, search hits and, for `prepare_reveal`, one field a person asked to see. Key bytes have no message.
import type { ItemDraft, ItemSummary, PasswordOptions, SearchHit, SyncStatus } from "./types.js";

/** Bounds enforced on both sides. Anything larger is refused before it is parsed. */
export const LIMITS = {
  passwordChars: 1024,
  queryChars: 256,
  searchHits: 200,
  indexedItems: 50_000,
  titleChars: 512,
  secretChars: 64 * 1024,
  recoveryChars: 512,
  bundleChars: 16 * 1024 * 1024,
} as const;

export interface WorkerStatus {
  readonly hasVault: boolean;
  readonly unlocked: boolean;
  readonly account?: string;
  /** True when this browser holds an empty, unsynced local vault with no passkey unlock on this device. */
  readonly canResetEmptyVault?: boolean;
}

export interface CommandMap {
  status: { params: Record<string, never>; result: WorkerStatus };
  /** First-time setup. Returns the Emergency Kit once; nothing returned here is stored by the UI. */
  enroll: { params: { password: string }; result: { account: string; kit: string } };
  unlock: { params: { password: string; secretKey?: string }; result: WorkerStatus };
  /** Unlock with a remembered-browser passkey PRF output. The output buffer is transferred and zeroed on every path. */
  unlock_prf: { params: { output: Uint8Array }; result: WorkerStatus };
  lock: { params: Record<string, never>; result: WorkerStatus };
  /** Erase an empty, unsynced local vault when locked and no passkey is stored on this device. Refuses otherwise. */
  reset_empty_vault: { params: Record<string, never>; result: { reset: boolean } };
  /** Search over decrypted titles, user names and origins inside the worker. Results carry ids and row fields only. */
  query_metadata: { params: { query: string; limit?: number }; result: SearchHit[] };
  get_item: { params: { id: string }; result: ItemSummary };
  collections: { params: Record<string, never>; result: { id: string; name: string; items: number }[] };
  /** `keepSecrets` names stored secrets of an existing item to carry over; the core reads them itself, neither the worker nor the UI does. */
  save_item: { params: { draft: ItemDraft; keepSecrets?: readonly string[] }; result: ItemSummary };
  delete_item: { params: { id: string }; result: { deleted: true } };
  /** One secret field, on a deliberate user action. The caller shows it briefly, copies it, drops it. */
  prepare_reveal: { params: { id: string; field: string }; result: { value: string } };
  totp: { params: { id: string }; result: { code: string; validForSeconds: number } };
  generate: { params: { options: PasswordOptions }; result: { value: string } };
  /** The sync layer took a queued revision. Its operation leaves the queue; its row goes once no head needs it. */
  acknowledge_revision: { params: { revisionId: string }; result: { acknowledged: true } };
  /**
   * One sync pass with the server. Refused while another runs, and after a rollback until the vault is locked and
   * unlocked. Needs the vault unlocked and a browser that is a device of the account. `serverRefused` is true only when
   * the server answered a request of this pass with 401 or 403; no answer, a 429 or a 5xx leave it false. `roster` is
   * the signed roster the pass verified, or null; give it to `Revocation.reconcilePass`.
   */
  "sync.pass": { params: Record<string, never>; result: { status: SyncStatus; serverRefused: boolean; roster: string | null } };
  /**
   * Prepare the vault's root signing key and signed root RosterEntry inside Rust core for single-owner claim.
   * Persists the sealed device keys and pin in IndexedDB and returns only public claim data.
   */
  "sync.prepare_owner_claim": {
    params: Record<string, never>;
    result: { account: string; deviceId: string; ownerRootSignKey: string; entryJson: string };
  };
  /** Prove this vault's stored device is enrolled on `origin` via `/v2/device/challenge` + `/v2/device/session`. */
  "sync.verify_ownership": { params: { origin: string }; result: { verified: boolean } };
  /** Pin this browser's sync server origin (bare https origin) in storage for runtime exact-origin enforcement. */
  "sync.set_origin": { params: { origin: string }; result: { origin: string } };
  /** Read the pinned sync server origin, or null if none is configured. */
  "sync.get_origin": { params: Record<string, never>; result: { origin: string | null } };
  /**
   * Recovery into a browser that holds no vault. Stores the record, the header, the device keys and the pin, and only
   * then returns the entry to send. The new recovery code is not returned here: `recovery.finish` returns it.
   */
  "recovery.prepare": {
    params: { account: string; code: string; bundle: string; anchor: string; kitGeneration: number; password: string; kit: string };
    result: { entryJson: string; statementJson: string; newVerifier: string };
  };
  /**
   * Repeatable, with the vault unlocked. `newCode` is there on every call that is `finished`, after a restart too, until
   * `recovery.saved`. `missingKeys` above zero stops it: some items cannot be opened unless another device of the account
   * syncs. `acceptMissing` goes on without them, for a person who has no other device.
   */
  "recovery.finish": {
    params: { acceptMissing?: boolean };
    result: { finished: boolean; missingKeys: number; newCode: string | null };
  };
  /** The person says they have kept the new code. The recovery ends and the code cannot be shown again. */
  "recovery.saved": { params: Record<string, never>; result: { ended: true } };
}

export type CommandName = keyof CommandMap;

export interface WorkerRequest<C extends CommandName = CommandName> {
  readonly seq: number;
  readonly command: C;
  readonly params: CommandMap[C]["params"];
}

export type WorkerReply =
  | { readonly seq: number; readonly ok: true; readonly result: unknown }
  | { readonly seq: number; readonly ok: false; readonly code: string; readonly message: string };

/** Posted once by the worker when it has loaded, so the UI never sends to a worker that failed to start. */
export interface WorkerReady {
  readonly ready: true;
}
