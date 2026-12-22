// The enrollment worker's error codes, the one error class it throws, and the wording an app supplies for them. The codes
// cross to the UI thread; the sentences are the app's (`EnrollCopy`), never written here.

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

/** Map anything thrown across the wasm boundary to an EnrollError. A trap or out-of-memory is `memory`. */
export function enrollCoded(error: unknown): never {
  if (error instanceof EnrollError) throw error;
  const text = error instanceof Error ? error.message : String(error);
  if (error instanceof WebAssembly.RuntimeError || /out of memory|memory access/i.test(text)) throw new EnrollError("memory");
  const code = /^([a-z_]+):/.exec(text)?.[1];
  throw new EnrollError(code !== undefined && isEnrollErrorCode(code) ? code : "internal");
}
