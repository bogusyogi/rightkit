// Typed messages between the UI thread and the crypto worker. This is the whole surface the UI has onto the vault:
// ids, search hits and, for `prepare_reveal`, one field a person asked to see. Key bytes have no message.
import type { ItemDraft, ItemSummary, PasswordOptions, SearchHit } from "./types";

/** Bounds enforced on both sides. Anything larger is refused before it is parsed. */
export const LIMITS = {
  passwordChars: 1024,
  queryChars: 256,
  searchHits: 200,
  indexedItems: 50_000,
  titleChars: 512,
  secretChars: 64 * 1024,
} as const;

export interface WorkerStatus {
  readonly hasVault: boolean;
  readonly unlocked: boolean;
  readonly account?: string;
}

export interface CommandMap {
  status: { params: Record<string, never>; result: WorkerStatus };
  /** First-time setup. Returns the Emergency Kit once; nothing returned here is stored by the UI. */
  enroll: { params: { password: string }; result: { account: string; kit: string } };
  unlock: { params: { password: string; secretKey?: string }; result: WorkerStatus };
  lock: { params: Record<string, never>; result: WorkerStatus };
  /** Search over decrypted titles, user names and origins inside the worker. Results carry ids and row fields only. */
  query_metadata: { params: { query: string; limit?: number }; result: SearchHit[] };
  get_item: { params: { id: string }; result: ItemSummary };
  collections: { params: Record<string, never>; result: { id: string; name: string; items: number }[] };
  /** `keepSecrets` names stored secrets of an existing item to carry over; the worker reads them from the core, the UI never does. */
  save_item: { params: { draft: ItemDraft; keepSecrets?: readonly string[] }; result: ItemSummary };
  delete_item: { params: { id: string }; result: { deleted: true } };
  /** One secret field, on a deliberate user action. The caller shows it briefly, copies it, drops it. */
  prepare_reveal: { params: { id: string; field: string }; result: { value: string } };
  totp: { params: { id: string }; result: { code: string; validForSeconds: number } };
  generate: { params: { options: PasswordOptions }; result: { value: string } };
  /** The sync layer took a queued revision. Its operation leaves the queue; its row goes once no head needs it. */
  acknowledge_revision: { params: { revisionId: string }; result: { acknowledged: true } };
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
