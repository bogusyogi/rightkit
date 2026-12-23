// The enrollment worker's error codes, the one error class it throws, and the wording an app supplies for them. The codes
// cross to the UI thread; the sentences are the app's (`EnrollCopy`), never written here.

import { VaultCallError } from "../client.js";

export const ENROLL_ERROR_CODES = [
  "pair_mismatch", "pair_burned", "pair_order", "roster_invalid", "bundle_invalid", "rollback",
  "unlock_failed", "secret_key_needed", "kdf_out_of_range", "kdf_unsupported", "recovery_invalid", "stale_prf",
  "relay", "expired", "revoked", "unsupported", "cancelled", "invalid", "memory", "format", "internal",
] as const;

export type EnrollErrorCode = (typeof ENROLL_ERROR_CODES)[number];

export const isEnrollErrorCode = (code: string): code is EnrollErrorCode => (ENROLL_ERROR_CODES as readonly string[]).includes(code);

/** The wording the app supplies. The UI may show these and never the core's own text. */
export interface EnrollCopy {
  /** One sentence per error code. */
  readonly codes: Readonly<Record<EnrollErrorCode, string>>;
  /** Browser storage failed or refused. */
  readonly storageUnavailable: string;
  readonly storageBlocked: string;
  /** The enrollment worker did not start in this browser. */
  readonly workerUnavailable: string;
  /** Joining or recovering into a browser that already holds a vault. */
  readonly hasVault: string;
  /** A pairing invitation that does not parse. */
  readonly invitationInvalid: string;
  /** Passkey set-up on a browser that holds no vault. */
  readonly noVault: string;
}

/** An error the enrollment worker reports. `text`, when set, is a sentence written for this exact case. */
export class EnrollError extends Error {
  constructor(
    readonly code: EnrollErrorCode,
    readonly text?: string,
  ) {
    super(text ?? code);
    this.name = "EnrollError";
  }
}

/** A worker error carries a sentence only for an exact case. A longer text is not one of ours. */
const MAX_SENTENCE_CHARS = 200;

/**
 * The sentence for any enrollment error that reached the page. `vaultError`, when given, words the vault worker's errors,
 * for a flow that calls both workers.
 */
export function describeEnrollError(copy: EnrollCopy, vaultError?: (error: unknown) => string): (error: unknown) => string {
  return (error) => {
    if (vaultError && error instanceof VaultCallError) return vaultError(error);
    // Thrown on this thread (the passkey ceremonies): `message` is the bare code unless a sentence was given.
    if (error instanceof EnrollError) return error.text ?? copy.codes[error.code];
    const code = (error as { code?: unknown } | null | undefined)?.code;
    if (typeof code === "string" && isEnrollErrorCode(code)) {
      const text = (error as { message?: unknown }).message;
      return typeof text === "string" && text !== "" && text.length <= MAX_SENTENCE_CHARS ? text : copy.codes[code];
    }
    if (code === "unavailable") return copy.storageUnavailable;
    if (code === "blocked") return copy.storageBlocked;
    return copy.codes.internal;
  };
}

/** Map anything thrown across the wasm boundary to an EnrollError. A trap or out-of-memory is `memory`. */
export function enrollCoded(error: unknown): never {
  if (error instanceof EnrollError) throw error;
  const text = error instanceof Error ? error.message : String(error);
  if (error instanceof WebAssembly.RuntimeError || /out of memory|memory access/i.test(text)) throw new EnrollError("memory");
  const code = /^([a-z_]+):/.exec(text)?.[1];
  throw new EnrollError(code !== undefined && isEnrollErrorCode(code) ? code : "internal");
}
