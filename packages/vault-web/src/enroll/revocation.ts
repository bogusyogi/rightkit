// Lock and remote-revoke handling for a sync layer to call. The verification and the wipe run in the enrollment worker
// against the pinned roster; this file is the UI-thread side and holds the rules that decide when a lock is taken.
//
// The rules, from the staged sync design (rightkit-vault-sync README, "Refusals"):
//  - A revocation is believed only from the signed roster. A server that says "device_revoked" causes a re-read of the
//    roster and nothing else. If the re-read fails, the vault is locked (reversible) and NOT wiped.
//  - On a verified revocation: the marker is written, the keys and the passkey record are erased, the vault ciphertext is
//    wiped, the vault is locked and every other tab is told to lock. The marker keeps the browser from unlocking.
//  - A roster that omits this device, or is older than the pin, is a refusal (`roster_invalid`, `rollback`): no wipe.
import type { EnrollClient } from "./client.js";
import type { RosterState } from "./types.js";

export type Reconciled = RosterState | "not_enrolled";

/** The answer of the worker's roster check: the state, and the roster position when there is one. */
export interface ReconcileReply { readonly state: Reconciled; readonly rosterSeq?: number }

export interface Revocation {
  /** Subscribe to "this browser was revoked". Returns the unsubscribe function. */
  onRevoked(listener: () => void): () => void;
  /**
   * Check a signed roster (`entriesJson`, a JSON array of entries) against the pin. `lock` is the
   * session lock. A roster that does not verify rejects; the caller treats that as "unknown", never as "fine" and never
   * as "revoked".
   */
  reconcileRoster(entriesJson: string, lock: (reason?: string) => void): Promise<Reconciled>;
  /**
   * After a sync pass, with the pass's `roster`. Null means the pass verified none: nothing is checked ("unchecked"). A
   * roster this browser cannot check is "unverified", and nothing is wiped on it.
   */
  reconcilePass(roster: string | null, lock: (reason?: string) => void): Promise<Reconciled | "unchecked" | "unverified">;
  /**
   * The server answered `device_revoked` (or a 401/403 on a device that should be active). Do not wipe on its word: lock,
   * re-read the roster through `fetchRosterJson`, and reconcile. If the roster cannot be fetched or verified, stay locked.
   */
  serverSaysRevoked(fetchRosterJson: () => Promise<string>, lock: (reason?: string) => void): Promise<Reconciled | "unverified">;
}

/** The revocation handling, over the worker's `reconcile_roster` call: give the enroll client, or the call itself. */
export function createRevocation(source: Pick<EnrollClient, "call"> | ((entriesJson: string) => Promise<ReconcileReply>)): Revocation {
  const reconcile = typeof source === "function" ? source : (entriesJson: string) => source.call("reconcile_roster", { entriesJson });
  const listeners = new Set<() => void>();

  const reconcileRoster = async (entriesJson: string, lock: (reason?: string) => void): Promise<Reconciled> => {
    const out = await reconcile(entriesJson);
    if (out.state === "revoked") {
      lock();
      for (const l of listeners) l();
    }
    return out.state;
  };

  return {
    onRevoked(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    reconcileRoster,
    async reconcilePass(roster, lock) {
      if (roster === null) return "unchecked";
      try {
        return await reconcileRoster(roster, lock);
      } catch {
        return "unverified";
      }
    },
    async serverSaysRevoked(fetchRosterJson, lock) {
      lock();
      try {
        return await reconcileRoster(await fetchRosterJson(), lock);
      } catch {
        return "unverified";
      }
    },
  };
}
