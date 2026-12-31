/**
 * Client sync as the vault engine serves it (`vault.sync.*`, and the conflict calls `vault.conflicts` and `vault.resolve`):
 * the typed client, the one severity used for a sync status, and what the person may do now. Nothing here holds a key:
 * the engine owns the device keys, the roster and every check.
 */
import { EngineError, type EngineCall } from "./engine.js";
import type { PairingMessage, JoinBundle } from "./pairing.js";

export type SyncCommand =
  | "vault.sync.status"
  | "vault.sync.now"
  | "vault.sync.devices"
  | "vault.sync.pair_begin"
  | "vault.sync.pair_confirm"
  | "vault.sync.revoke"
  | "vault.sync.configure"
  | "vault.sync.set_token"
  | "vault.sync.join_begin"
  | "vault.sync.join_offer"
  | "vault.sync.join_confirm"
  | "vault.sync.join_countersign"
  | "vault.sync.join_finish"
  | "vault.conflicts"
  | "vault.resolve";

/**
 * Why sync is in the state it is in. `rollback`, `fork`, `self_revoked` and `server_contradicts_roster` are findings
 * about the server or this device; the rest are routine. A newer engine may add codes, so `code` is typed as a string.
 */
export type SyncCode =
  | "ok" | "starting" | "backoff" | "offline" | "auth" | "server_refused" | "inconsistent" | "error"
  | "rollback" | "fork" | "self_revoked" | "server_contradicts_roster"
  | "not_configured" | "locked" | "key_store" | "state" | "settings" | "pairing" | "pair_not_ready" | "invalid" | "secret_key_needed";

export interface SyncStatus {
  /** False when no sync server is configured: sync is off. */
  configured: boolean;
  state: "off" | "starting" | "syncing" | "idle" | "backoff" | "halted" | "error";
  code: string;
  message: string;
  /** A local problem that did not stop sync (a change waiting to be queued, a key that did not load). */
  problem?: string | null;
  host?: string | null;
  /** Whether a sync token is stored in the system key store. The token itself is never returned. */
  token_present?: boolean;
  account?: string;
  device_id?: string;
  member?: boolean;
  /** Unix seconds. */
  last_sync_at?: number | null;
  retry_at?: number | null;
  head_seq?: number;
  pinned_seq?: number;
  pending_ops?: number;
  conflicts?: number;
  /** Conflicts where one side is a delete: the vault cannot show these as two versions. */
  delete_conflicts?: number;
  refused_ops?: number;
  rotation_owed?: number;
  /** A removed device still knows the vault's root key until the vault is next unlocked with the master password. */
  root_rotation_owed?: boolean;
  active_devices?: number;
  deferred_exports?: number;
  diverged_exports?: number;
  dropped_exports?: number;
  import_waiting?: number;
  import_refused?: number;
  /** Items this device has no content for: the server emptied the last version it could take. Another device may have it. */
  missing_items?: { collection: string; item: string }[];
  rejected_ops?: number;
  roster_refused?: number;
  wraps_refused?: number;
  roster_contention?: boolean;
  pairing?: boolean;
  /** Attachment files still waiting to sync, and a problem with them if any. */
  files?: { waiting: number; problem: string | null };
}

export interface SyncDevice {
  id: string;
  this_device: boolean;
  root: boolean;
  /** A recovery device, enrolled by the recovery code rather than by another device. */
  recovery: boolean;
  enrolled_seq: number;
  approved_by: string;
  status: "active" | "revoked";
  revoked_by: string | null;
  revoked_seq: number | null;
}

/** The non-secret view of one version of an item in a conflict. */
export interface ConflictSummary {
  title: string;
  username: string | null;
}

export interface ConflictHead {
  /** The vault's revision id: what `vault.resolve` takes as the winner. */
  revision: string;
  parents: string[];
  epoch: number;
  /** Unix seconds. */
  updated_at: number;
  tombstone: boolean;
  /** Non-secret view; null for a deletion. */
  summary: ConflictSummary | null;
}

/** One field across the heads of a conflict, as the engine compared them. */
export interface ConflictField {
  name: string;
  /** `item` is a part of the item itself (title, folder and so on); `field` is one of its named fields. */
  place: "item" | "field";
  secret: boolean;
  changed: boolean;
  /** One per head, in the order of `heads`, null where a head has none. Never present for a secret. */
  values?: unknown[];
}

export interface VaultConflict {
  id: string;
  collection: string;
  heads: ConflictHead[];
  /** Absent from an older engine. */
  fields?: ConflictField[];
}

export interface PairDone {
  enrolled: string;
  granted_keys: number;
  step?: "done";
  relay?: boolean;
  bundle?: JoinBundle;
}

export interface PairPoll extends Partial<Omit<PairDone, "step">> {
  session: string;
  step: "waiting_request" | "waiting_reveal" | "code" | "waiting_countersignature" | "done";
  code?: string | null;
}

export interface JoinBegin {
  session: string;
  request: PairingMessage;
  device_id: string;
  relay: boolean;
  expires_in: number;
}

export interface JoinOffer {
  session: string;
  pending?: boolean;
  reveal?: PairingMessage;
  code?: string;
}

export interface JoinCountersign {
  session: string;
  pending?: boolean;
  countersignature?: string;
}

export interface JoinFinish {
  session: string;
  pending?: boolean;
  accepted?: boolean;
  joined?: boolean;
  unlocked?: boolean;
  account?: string;
}

/** The typed sync calls over an injected engine call. */
export function createSyncClient(call: EngineCall<SyncCommand>) {
  return {
    status: () => call<SyncStatus>("vault.sync.status"),
    /** One pass now. Answers the status after it. A halted sync (rollback, fork, revoked) does not run. */
    now: () => call<SyncStatus>("vault.sync.now"),
    devices: async () => (await call<{ devices: SyncDevice[] }>("vault.sync.devices")).devices,
    /**
     * The devices, or `"off"` when this device has no sync server: a normal state, not a fault. Every other refusal,
     * including `sync_off` for any other reason, is thrown.
     */
    devicesOrOff: async (): Promise<SyncDevice[] | "off"> => {
      try {
        return (await call<{ devices: SyncDevice[] }>("vault.sync.devices")).devices;
      } catch (e) {
        if (e instanceof EngineError && e.code === "sync_off" && (await call<SyncStatus>("vault.sync.status")).code === "not_configured") return "off";
        throw e;
      }
    },
    /** Pairing, approver side. 1: the new device's request in, the offer to carry back out. */
    pairBegin: (request: PairingMessage) => call<{ session: string; offer: PairingMessage; expires_in: number; relay: false }>("vault.sync.pair_begin", { request }),
    /** 2: the new device's reveal in, the short code to show out. Both screens must show the same code. */
    pairReveal: (session: string, reveal: PairingMessage) => call<{ session: string; code: string }>("vault.sync.pair_confirm", { session, reveal }),
    /** 3: the code the person read off the new device. Answers the draft for the new device to countersign. */
    pairCode: (session: string, code: string) => call<{ session: string; draft: PairingMessage }>("vault.sync.pair_confirm", { session, code }),
    /** 4: the new device's countersignature (hex). The device is enrolled and the answer holds the sealed `bundle` to carry back. */
    pairFinish: (session: string, countersignature: string) => call<PairDone>("vault.sync.pair_confirm", { session, countersignature }),
    /** Pairing through the sync server instead of by hand: opens a slot and answers the invitation text for the new device. */
    pairInvite: () => call<{ session: string; invitation: string; expires_in: number; relay: true }>("vault.sync.pair_begin", {}),
    /** Relay pairing: takes the new device's messages and sends this device's. `code` is the digits to show while `step` is `code`. */
    pairPoll: (session: string) => call<PairPoll>("vault.sync.pair_confirm", { session, poll: true }),
    /** Sets the sync host (a bare DNS name), or clears it with an empty one. */
    configure: (host: string) => call<SyncStatus>("vault.sync.configure", { host }),
    /** Stores the sync token in the system key store, or clears it with an empty one. Write-only: the engine never returns it. */
    setToken: (token: string) => call<{ token_present: boolean }>("vault.sync.set_token", { token }),
    join: {
      /** This device is the new one. With an `invitation` the messages go through the sync server; without one the person carries them. */
      begin: (input: { account?: string; invitation?: string; host?: string }) => call<JoinBegin>("vault.sync.join_begin", input),
      /** The approver's offer in (or polled from the relay when absent): the reveal to send back and the code to compare. */
      offer: (session: string, offer?: PairingMessage) => call<JoinOffer>("vault.sync.join_offer", offer ? { session, offer } : { session }),
      /** The digits the person read off the approving device. Three wrong ones end the session. */
      confirm: (session: string, code: string) => call<{ session: string; confirmed: boolean }>("vault.sync.join_confirm", { session, code }),
      /** The approver's draft in (or polled when absent): the countersignature to send back. */
      countersign: (session: string, draft?: PairingMessage) => call<JoinCountersign>("vault.sync.join_countersign", draft ? { session, draft } : { session }),
      /** The roster and sealed bundle in (or polled when absent). */
      accept: (session: string, bundle?: JoinBundle) => call<JoinFinish>("vault.sync.join_finish", bundle ? { session, roster: bundle.roster, sealed_bundle: bundle.sealed } : { session }),
      /** The password opens the vault; the engine then writes the vault and signs this device in. */
      finish: (session: string, password: string) => call<JoinFinish>("vault.sync.join_finish", { session, password }),
    },
    /**
     * The master password is always sent: without its keys the removed device would keep its access, and the engine
     * answers `password_required` with the words to show.
     */
    revoke: (device: string, password: string) =>
      call<{ revoked: string; rotated_collections: number }>("vault.sync.revoke", { device, password }),
    conflicts: async () => (await call<{ conflicts: VaultConflict[] }>("vault.conflicts")).conflicts,
    /** Keep `revision`'s content; the merge names every head as a parent. Never chosen for the person. */
    resolve: (id: string, revision: string) => call<{ resolved: boolean; item: unknown | null }>("vault.resolve", { id, revision }),
  };
}

export type SyncClient = ReturnType<typeof createSyncClient>;

/** Codes that are findings about the server or this device, not routine delays. */
export const SYNC_BAD_CODES: readonly string[] = ["rollback", "fork", "self_revoked", "server_contradicts_roster", "inconsistent", "state", "key_store", "settings", "auth"];

/** The one severity a sync status is shown with: `bad` is a finding, `ok` an up-to-date sync, `idle` anything else. */
export type SyncSeverity = "ok" | "bad" | "idle";

/**
 * Severity of a sync status. A finding wins over the state: a halted or errored sync, or one of `SYNC_BAD_CODES`, is `bad`
 * even when the state is `off` (the stricter of the two copies that existed). `ok` only when the state is `idle`.
 */
export function syncSeverity(status: SyncStatus | undefined): SyncSeverity {
  if (!status) return "idle";
  if (status.state === "halted" || status.state === "error" || SYNC_BAD_CODES.includes(status.code)) return "bad";
  if (status.state === "off") return "idle";
  return status.state === "idle" ? "ok" : "idle";
}

/**
 * Whether "sync now" may be asked. Not while a request is in flight, not with sync off, and not while halted, except for
 * `server_contradicts_roster`, which a pass can clear.
 */
export function syncNowAllowed(status: SyncStatus, busy: boolean): boolean {
  if (busy || status.state === "off") return false;
  return !(status.state === "halted" && status.code !== "server_contradicts_roster");
}

/** When the next try is due, shown only while sync is backing off. Unix seconds. */
export const syncRetryAt = (status: SyncStatus): number | undefined =>
  status.state === "backoff" && status.retry_at ? status.retry_at : undefined;

/** The state a status line names: undefined before the first answer and while sync is off. */
export const syncShownState = (status: SyncStatus | undefined): Exclude<SyncStatus["state"], "off"> | undefined =>
  !status || status.state === "off" ? undefined : status.state;

/** Whether this device can be removed from here: an active one that is not this one. */
export const canRevokeDevice = (device: Pick<SyncDevice, "status" | "this_device">): boolean =>
  device.status === "active" && !device.this_device;

export type SyncIssueId =
  | "not_member" | "conflicts" | "delete_conflicts" | "deferred_exports" | "diverged_exports" | "rotation_owed" | "rejected_ops" | "refused" | "missing_items";

export interface SyncIssue {
  id: SyncIssueId;
  count: number;
}

/** What a status asks the person to look at, in the order to show it. Nothing while sync is off. */
export function syncIssues(status: SyncStatus | undefined): SyncIssue[] {
  if (!status || status.state === "off") return [];
  const counted: [SyncIssueId, number][] = [
    ["not_member", status.member === false ? 1 : 0],
    ["conflicts", status.conflicts ?? 0],
    ["delete_conflicts", status.delete_conflicts ?? 0],
    ["deferred_exports", status.deferred_exports ?? 0],
    ["diverged_exports", status.diverged_exports ?? 0],
    ["rotation_owed", status.rotation_owed ?? 0],
    ["rejected_ops", status.rejected_ops ?? 0],
    ["refused", (status.refused_ops ?? 0) + (status.import_refused ?? 0)],
    ["missing_items", status.missing_items?.length ?? 0],
  ];
  return counted.filter(([, count]) => count).map(([id, count]) => ({ id, count }));
}
