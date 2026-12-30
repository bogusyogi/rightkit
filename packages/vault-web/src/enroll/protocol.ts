// Typed messages between the UI thread and the enrollment worker (worker.ts). A second worker, not the vault's: it checks
// the signed roster for this browser's revocation and keeps the passkey record. It never holds an unlocked vault for the UI.
//
// What crosses here, in the clear, from the person: the master password (once, to `prf_begin`) and a PRF output (to
// `prf_register`, `prf_verify`) which the worker zeroes. What comes back never includes a key.
import type { RosterState } from "./types.js";

export interface EnrollStatus {
  /** A revocation marker is present. The UI shows the revoked screen and never the unlock form. */
  readonly revoked: boolean;
  /** This browser holds a vault header. */
  readonly hasVault: boolean;
  /** This browser holds a device record. */
  readonly enrolled: boolean;
  /** A passkey record exists. `credentialId` and `prfSalt` are public inputs for the unlock ceremony. */
  readonly prf: { readonly present: boolean; readonly credentialId?: string; readonly prfSalt?: string };
}

export interface PrfCreateOptions {
  readonly rpName: string;
  readonly userId: string; // base64url, 16 random bytes
  readonly userName: string;
  readonly challenge: string; // base64url
  readonly prfSalt: string; // hex
}

export interface EnrollCommandMap {
  status: { params: Record<string, never>; result: EnrollStatus };

  // Roster, lock and revoke. `entriesJson` is the signed roster the sync layer fetched; the worker trusts nothing in it
  // that the pinned chain does not verify.
  reconcile_roster: { params: { entriesJson: string }; result: { state: RosterState | "not_enrolled"; rosterSeq?: number } };
  /** After a revocation: finish any interrupted erase, then drop the marker so the browser can be set up again. */
  ack_revoked: { params: Record<string, never>; result: EnrollStatus };

  // Passkey (WebAuthn PRF) remembered browser.
  prf_begin: { params: { password: string }; result: PrfCreateOptions };
  prf_register: { params: { credentialId: string; output: Uint8Array }; result: { verifyChallenge: string } };
  prf_verify: { params: { output: Uint8Array }; result: { enabled: true } };
  prf_abort: { params: Record<string, never>; result: EnrollStatus };
  prf_remove: { params: Record<string, never>; result: EnrollStatus };
}

export type EnrollCommandName = keyof EnrollCommandMap;

export interface EnrollRequest<C extends EnrollCommandName = EnrollCommandName> { readonly seq: number; readonly command: C; readonly params: EnrollCommandMap[C]["params"] }

export type EnrollReply =
  | { readonly seq: number; readonly ok: true; readonly result: unknown }
  | { readonly seq: number; readonly ok: false; readonly code: string; readonly message: string };

/** Posted once by the worker when it has loaded, so the UI never sends to a worker that failed to start. */
export interface EnrollReady { readonly enrollReady: true }
