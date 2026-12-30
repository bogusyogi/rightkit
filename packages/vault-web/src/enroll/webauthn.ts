// WebAuthn ceremonies. `navigator.credentials` exists only on the page, so these run on the UI thread. That has one
// consequence this file keeps small: a PRF output is a key-grade secret and passes through UI-thread memory for the
// moment between the authenticator and the client call, which transfers the buffer to the worker and zeroes ours. The
// output is never logged, stored, put in state or used here for anything but being handed over.
//
// Every response is checked locally as well (type, challenge, origin, flags, credential id). These are the checks a
// local-only ceremony can make; they stop an authenticator that ignores `userVerification: "required"` and a stray
// response. For server sign-in the server repeats them and verifies the signature.
import { EnrollError } from "./errors.js";
import type { PrfCreateOptions } from "./protocol.js";
import { b64url, unb64url, unhex } from "./types.js";

const FLAG_UP = 0x01;
const FLAG_UV = 0x04;
const CEREMONY_TIMEOUT_MS = 60_000;

export function webauthnAvailable(): boolean {
  return typeof window !== "undefined" && window.isSecureContext && typeof PublicKeyCredential !== "undefined" && typeof navigator.credentials?.create === "function";
}

interface PrfClientResults { prf?: { enabled?: boolean; results?: { first?: ArrayBuffer } } }

const buf = (u: Uint8Array): ArrayBuffer => u.buffer.slice(u.byteOffset, u.byteOffset + u.byteLength) as ArrayBuffer;

function checkClientData(raw: ArrayBuffer, type: "webauthn.create" | "webauthn.get", challenge: string): void {
  let data: unknown;
  try { data = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(raw)); } catch { throw new EnrollError("unsupported"); }
  const d = data as { type?: unknown; challenge?: unknown; origin?: unknown; crossOrigin?: unknown };
  if (d.type !== type || d.challenge !== challenge || d.origin !== location.origin || d.crossOrigin === true) throw new EnrollError("unsupported");
}

function checkFlags(authData: ArrayBuffer): void {
  const flags = new Uint8Array(authData)[32];
  if (flags === undefined || (flags & FLAG_UP) === 0 || (flags & FLAG_UV) === 0) throw new EnrollError("unsupported");
}

async function ceremony<T>(run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  try {
    return await run(AbortSignal.timeout(CEREMONY_TIMEOUT_MS));
  } catch (error) {
    if (error instanceof EnrollError) throw error;
    const name = (error as { name?: string } | null)?.name;
    if (name === "NotAllowedError" || name === "AbortError" || name === "TimeoutError") throw new EnrollError("cancelled");
    throw new EnrollError("unsupported");
  }
}

/**
 * Create a passkey for remembered-browser unlock. `prf: {}` asks the authenticator to enable the extension. It only says
 * the authenticator can do PRF; the caller must still run `assertPrf` for a real output before anything is stored.
 */
export async function createPrfCredential(options: PrfCreateOptions): Promise<{ credentialId: string }> {
  if (!webauthnAvailable()) throw new EnrollError("unsupported");
  return ceremony(async (signal) => {
    const created = await navigator.credentials.create({
      signal,
      publicKey: {
        rp: { name: options.rpName, id: location.hostname },
        user: { id: buf(unb64url(options.userId)), name: options.userName, displayName: options.userName },
        challenge: buf(unb64url(options.challenge)),
        pubKeyCredParams: [{ type: "public-key", alg: -7 }, { type: "public-key", alg: -257 }],
        authenticatorSelection: { userVerification: "required", residentKey: "discouraged" },
        attestation: "none",
        timeout: CEREMONY_TIMEOUT_MS,
        extensions: { prf: {} } as AuthenticationExtensionsClientInputs,
      },
    });
    if (!(created instanceof PublicKeyCredential) || !(created.response instanceof AuthenticatorAttestationResponse)) throw new EnrollError("unsupported");
    checkClientData(created.response.clientDataJSON, "webauthn.create", options.challenge);
    const authData = created.response.getAuthenticatorData?.();
    if (!authData) throw new EnrollError("unsupported");
    checkFlags(authData);
    if ((created.getClientExtensionResults() as PrfClientResults).prf?.enabled !== true) throw new EnrollError("unsupported");
    return { credentialId: b64url(new Uint8Array(created.rawId)) };
  });
}

/** The 32-byte PRF result in a buffer of ours; the authenticator's copy is zeroed. */
function takeOutput(first: ArrayBuffer | undefined): Uint8Array {
  if (!(first instanceof ArrayBuffer) || first.byteLength !== 32) throw new EnrollError("unsupported");
  const out = new Uint8Array(first.slice(0));
  new Uint8Array(first).fill(0);
  return out;
}

/**
 * One user-verified assertion with the PRF input. Returns the 32-byte output in a buffer the caller must hand to the
 * client's call straight away. Refuses a missing output, a wrong length, a different credential, and a response without
 * user presence and verification.
 */
export async function assertPrf(credentialId: string, prfSaltHex: string): Promise<Uint8Array> {
  return evaluate(credentialId, prfSaltHex);
}

/**
 * Create the recovery passkey and return its PRF output. It is discoverable: recovery happens on a browser that stores
 * no credential id. An authenticator that gives no output at creation is asked once more.
 */
export async function createRecoveryPasskey(options: PrfCreateOptions): Promise<Uint8Array> {
  if (!webauthnAvailable()) throw new EnrollError("unsupported");
  const salt = unhex(options.prfSalt);
  const made = await ceremony(async (signal) => {
    const created = await navigator.credentials.create({
      signal,
      publicKey: {
        rp: { name: options.rpName, id: location.hostname },
        user: { id: buf(unb64url(options.userId)), name: options.userName, displayName: options.userName },
        challenge: buf(unb64url(options.challenge)),
        pubKeyCredParams: [{ type: "public-key", alg: -7 }, { type: "public-key", alg: -257 }],
        authenticatorSelection: { userVerification: "required", residentKey: "required", requireResidentKey: true },
        attestation: "none",
        timeout: CEREMONY_TIMEOUT_MS,
        extensions: { prf: { eval: { first: buf(salt) } } } as AuthenticationExtensionsClientInputs,
      },
    });
    if (!(created instanceof PublicKeyCredential) || !(created.response instanceof AuthenticatorAttestationResponse)) throw new EnrollError("unsupported");
    checkClientData(created.response.clientDataJSON, "webauthn.create", options.challenge);
    const authData = created.response.getAuthenticatorData?.();
    if (!authData) throw new EnrollError("unsupported");
    checkFlags(authData);
    const prf = (created.getClientExtensionResults() as PrfClientResults).prf;
    if (prf?.results?.first !== undefined) return { output: takeOutput(prf.results.first), credentialId: "" };
    if (prf?.enabled !== true) throw new EnrollError("unsupported");
    return { output: undefined, credentialId: b64url(new Uint8Array(created.rawId)) };
  });
  return made.output ?? evaluate(made.credentialId, options.prfSalt);
}

/** The recovery passkey's PRF output, on a browser that knows only the account's salt: the user picks the passkey. */
export async function assertRecoveryPasskey(prfSaltHex: string): Promise<Uint8Array> {
  return evaluate(undefined, prfSaltHex);
}

/** A user-verified assertion with the PRF input, by `credentialId` or, without one, by a discoverable passkey. */
async function evaluate(credentialId: string | undefined, prfSaltHex: string): Promise<Uint8Array> {
  if (!webauthnAvailable()) throw new EnrollError("unsupported");
  const challenge = b64url(crypto.getRandomValues(new Uint8Array(32)));
  const salt = unhex(prfSaltHex);
  return ceremony(async (signal) => {
    const got = await navigator.credentials.get({
      signal,
      publicKey: {
        challenge: buf(unb64url(challenge)),
        rpId: location.hostname,
        allowCredentials: credentialId === undefined ? [] : [{ type: "public-key", id: buf(unb64url(credentialId)) }],
        userVerification: "required",
        timeout: CEREMONY_TIMEOUT_MS,
        extensions: { prf: { eval: { first: buf(salt) } } } as AuthenticationExtensionsClientInputs,
      },
    });
    if (!(got instanceof PublicKeyCredential) || !(got.response instanceof AuthenticatorAssertionResponse)) throw new EnrollError("unsupported");
    if (credentialId !== undefined && b64url(new Uint8Array(got.rawId)) !== credentialId) throw new EnrollError("unsupported");
    checkClientData(got.response.clientDataJSON, "webauthn.get", challenge);
    checkFlags(got.response.authenticatorData);
    return takeOutput((got.getClientExtensionResults() as PrfClientResults).prf?.results?.first);
  });
}
