// Enrollment constants, shapes and validators (pairing, recovery sign-in, the roster pin, the passkey record). Nothing here
// does cryptography: every transcript, signature, key wrap and PRF derivation is made and checked by the Rust core in
// WebAssembly. This file only bounds what crosses the relay and names what is stored.
import type { Envelope, SyncPin } from "../types.js";
import type { RosterVerdict } from "./wasm.js";

export const ENROLL_LIMITS = {
  /** A relay mailbox message body, after JSON, in characters. The sealed bundle is the largest. */
  relayBodyChars: 512 * 1024,
  /** Whole response bodies, in bytes. A longer body is cut off and refused, never parsed. */
  responseBytes: 2 * 1024 * 1024,
  rosterEntries: 4096,
  /** A pairing session is abandoned after this long, on either side of the relay. */
  pairTtlMs: 10 * 60_000,
  pollMs: 1500,
  requestTimeoutMs: 15_000,
  codeDigits: 6,
  /** How long the master password may sit in an unlocked-for-PRF core before it is dropped. */
  prfWindowMs: 2 * 60_000,
} as const;

export interface PrfContext {
  readonly version: 1;
  readonly account: string;
  readonly deviceId: string;
  readonly credentialId: string;
  readonly purpose: "vault" | "canary";
}

export const prfContextOf = (account: string, deviceId: string, credentialId: string, purpose: PrfContext["purpose"]): string =>
  JSON.stringify({ version: 1, account, deviceId, credentialId, purpose } satisfies PrfContext);

/** Account ids and device ids are opaque names in the same alphabet the ciphertext store accepts. */
export const isName = (v: unknown): v is string => typeof v === "string" && v.length > 0 && v.length <= 128 && /^[A-Za-z0-9_.:-]+$/.test(v);
export const isHexOf = (v: unknown, bytes: number): v is string => typeof v === "string" && v.length === bytes * 2 && /^[0-9a-f]+$/.test(v);
export const isHexAny = (v: unknown, maxChars: number): v is string => typeof v === "string" && v.length <= maxChars && v.length % 2 === 0 && /^[0-9a-f]*$/.test(v);

export const hex = (bytes: Uint8Array): string => Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
export function unhex(text: string): Uint8Array {
  if (!isHexAny(text, text.length)) throw new Error("not hex");
  const out = new Uint8Array(text.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = Number.parseInt(text.slice(i * 2, i * 2 + 2), 16);
  return out;
}
export const b64url = (bytes: Uint8Array): string => {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
};
export function unb64url(text: string): Uint8Array {
  if (!/^[A-Za-z0-9_-]*$/.test(text) || text.length > 4096) throw new Error("not base64url");
  const pad = "=".repeat((4 - (text.length % 4)) % 4);
  return Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/") + pad), (c) => c.charCodeAt(0));
}

// ---------------------------------------------------------------------------------------------------------------
// Pairing invitation. The approving device shows it as text or a QR code. It names a relay mailbox and holds a one-use
// secret that only keeps strangers and spam out of the mailbox. It is NOT what makes pairing safe: the short code is.
// ---------------------------------------------------------------------------------------------------------------

/** The format tag at the head of an invitation. Part of the wire format: changing it breaks every pairing in flight. */
export const INVITATION_TAG = "RPI1";

/** This browser's device keys, sealed under the account root key by the core. Plaintext keys are never stored. */
export interface RosterPin {
  readonly rootDevice: string;
  readonly rosterSeq: number;
  readonly rosterHash: string;
  readonly generation: number;
}

export interface DeviceRecord {
  readonly account: string;
  readonly deviceId: string;
  readonly keys: Envelope;
  readonly pin: RosterPin;
  readonly enrolledAt: number;
}

/**
 * The remembered-browser record: the credential id, the two salts and the envelope. The PRF output and the wrapping key
 * derived from it are never stored. `context` is what the wrap key and the envelope are bound to.
 */
export interface PrfRecord {
  readonly version: 1;
  readonly account: string;
  readonly deviceId: string;
  readonly credentialId: string; // base64url
  readonly prfSalt: string; // hex, 32 bytes, the WebAuthn `eval.first` input
  readonly kdfSalt: string; // hex, 32 bytes, the HKDF salt
  readonly envelope: Envelope;
  readonly createdAt: number;
}

/** Written before anything is wiped, and kept. A browser with this marker never offers to unlock that vault. */
export interface RevokedMarker { readonly at: number; readonly rosterSeq: number; readonly rosterHash: string; readonly account: string; readonly deviceId: string }

export type RosterState = RosterVerdict["state"];
