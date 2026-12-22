// Typed messages between the UI thread and the enrollment worker (worker.ts). A second worker, not the vault's: it holds
// pairing and recovery sessions, runs the network calls of enrollment and never holds an unlocked vault for the UI.
//
// What crosses here, in the clear, from the person: a password and a Secret Key (once, to `pair_finish` or `prf_begin`), a
// recovery code (once, to `recover_code`), the typed short code, and a PRF output (to `prf_register`, `prf_verify`) which
// the worker zeroes. What comes back never includes a key.
import type { PairStep, RosterState } from "./types.js";

export interface EnrollStatus {
  /** A revocation marker is present. The UI shows the revoked screen and never the unlock form. */
  readonly revoked: boolean;
  /** This browser holds a vault header. */
  readonly hasVault: boolean;
  /** This browser holds sealed device keys and a roster pin (it joined by pairing or recovery). */
  readonly enrolled: boolean;
  readonly pair: { readonly step: PairStep; readonly code?: string; readonly deviceId?: string; readonly error?: string };
  readonly recover: { readonly step: "idle" | "signed_in" };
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

  // Pairing, browser = new device.
  pair_start: { params: { invitation: string }; result: EnrollStatus };
  /** One relay read. The UI repeats it every ENROLL_LIMITS.pollMs. Never blocks. */
  pair_poll: { params: Record<string, never>; result: EnrollStatus };
  pair_confirm: { params: { typed: string }; result: EnrollStatus };
  pair_finish: { params: { password: string; secretKey: string }; result: { account: string } };
  pair_cancel: { params: Record<string, never>; result: EnrollStatus };

  // Recovery.
  recover_code: { params: { account: string; code: string }; result: EnrollStatus };
  recover_cancel: { params: Record<string, never>; result: EnrollStatus };
  /** Signed in with the code: fetches the recovery bundle (public ciphertext and roster) for `recovery.prepare`. */
  recover_bundle: { params: Record<string, never>; result: { bundle: string } };
  /** Sends the entry prepared by `recovery.prepare` to the server, then ends the sign-in. */
  recover_send: { params: { entryJson: string; statementJson: string; newVerifier: string }; result: { sent: true } };
  /** Whether this browser holds an unfinished recovery record. Read from the vault store; the UI resumes it after unlock. */
  recovery_pending: { params: Record<string, never>; result: { pending: boolean } };

  // Roster, lock and revoke. `entriesJson` is the signed roster the sync layer fetched; the worker trusts nothing in it
  // that the pinned chain does not verify.
  reconcile_roster: { params: { entriesJson: string }; result: { state: RosterState | "not_enrolled"; rosterSeq?: number } };
  /** After a revocation: finish any interrupted erase, then drop the marker so the browser can be set up again. */
  ack_revoked: { params: Record<string, never>; result: EnrollStatus };

  // Passkey (WebAuthn PRF) remembered browser.
  prf_begin: { params: { password: string; secretKey: string }; result: PrfCreateOptions };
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
