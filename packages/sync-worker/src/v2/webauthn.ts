import { decodeBase64Url, toArrayBuffer } from '../base64.js';
import { equalBytes, fromHex, sha256 } from './codec.js';
import { encodeBase64Url } from './public.js';

/**
 * WebAuthn assertion verification with WebCrypto, for the recovery sign-in with an independent authenticator.
 * The authenticator's public key, its relying-party id and the exact origin were registered by an authenticated device
 * (POST /v2/recovery/register); nothing here is taken from the assertion or the request to decide what to trust.
 * Checked: the credential id, clientDataJSON type, challenge (the one this worker issued, single use) and origin,
 * `crossOrigin` not set, authenticatorData rpIdHash, user presence and user verification flags, the signature over
 * authenticatorData || SHA-256(clientDataJSON) (ES256 or RS256), and a signature counter that does not go back.
 * Not checked: attestation (the key was registered by a signed-in device, not by an attestation ceremony).
 */

export interface StoredCredential {
  id: string;
  /** SubjectPublicKeyInfo, base64url (what `AuthenticatorAttestationResponse.getPublicKey()` returns). */
  publicKey: string;
  alg: -7 | -257;
  rpId: string;
  origin: string;
  signCount: number;
}

export interface Assertion {
  id: string;
  clientDataJSON: string;
  authenticatorData: string;
  signature: string;
}

const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: false });

function ecdsaParams(): { name: string; namedCurve: string } {
  return { name: 'ECDSA', namedCurve: 'P-256' };
}

function rsaParams(): { name: string; hash: string } {
  return { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' };
}

/** True when `publicKey` imports for `alg`. Used at registration so a bad key is refused then, not at sign-in. */
export async function importable(alg: number, spki: Uint8Array): Promise<boolean> {
  try {
    await crypto.subtle.importKey('spki', toArrayBuffer(spki), alg === -7 ? ecdsaParams() : rsaParams(), false, ['verify']);
    return true;
  } catch {
    return false;
  }
}

/** ASN.1 DER ECDSA signature to the raw r || s that WebCrypto verifies. Null for anything not exactly that. */
function derToRaw(der: Uint8Array): Uint8Array | null {
  let i = 0;
  if (der[i++] !== 0x30) return null;
  let len = der[i++];
  if (len === undefined) return null;
  if (len === 0x81) {
    len = der[i++];
    if (len === undefined) return null;
  }
  if (i + len !== der.length) return null;
  const integer = (): Uint8Array | null => {
    if (der[i++] !== 0x02) return null;
    const l = der[i++];
    if (l === undefined || l === 0 || i + l > der.length) return null;
    let v = der.subarray(i, i + l);
    i += l;
    while (v.length > 0 && v[0] === 0) v = v.subarray(1);
    if (v.length > 32) return null;
    const out = new Uint8Array(32);
    out.set(v, 32 - v.length);
    return out;
  };
  const r = integer();
  const s = integer();
  if (!r || !s || i !== der.length) return null;
  const raw = new Uint8Array(64);
  raw.set(r, 0);
  raw.set(s, 32);
  return raw;
}

/**
 * Verify one assertion against one stored credential and the issued challenge (hex). Returns the new signature counter
 * on success and null on any failure (the caller answers one uniform error).
 */
export async function verifyAssertion(cred: StoredCredential, challengeHex: string, a: Assertion): Promise<number | null> {
  try {
    if (a.id !== cred.id) return null;
    const clientBytes = decodeBase64Url(a.clientDataJSON);
    const authData = decodeBase64Url(a.authenticatorData);
    const signature = decodeBase64Url(a.signature);
    const challenge = fromHex(challengeHex, 32);
    if (!clientBytes || !authData || !signature || !challenge) return null;

    const client: unknown = JSON.parse(decoder.decode(clientBytes));
    if (typeof client !== 'object' || client === null) return null;
    const c = client as Record<string, unknown>;
    if (c.type !== 'webauthn.get' || c.challenge !== encodeBase64Url(challenge) || c.origin !== cred.origin) return null;
    if (c.crossOrigin === true) return null;

    if (authData.length < 37) return null;
    if (!equalBytes(authData.subarray(0, 32), await sha256(new TextEncoder().encode(cred.rpId)))) return null;
    const flags = authData[32]!;
    if ((flags & 0x01) === 0 || (flags & 0x04) === 0) return null; // user present and user verified
    const counter = new DataView(authData.buffer, authData.byteOffset + 33, 4).getUint32(0);
    // A counter that is used (either side non-zero) must rise; zero throughout means the authenticator keeps none.
    if ((counter !== 0 || cred.signCount !== 0) && counter <= cred.signCount) return null;

    const signed = new Uint8Array(authData.length + 32);
    signed.set(authData, 0);
    signed.set(await sha256(clientBytes), authData.length);

    const spki = decodeBase64Url(cred.publicKey);
    if (!spki) return null;
    let ok: boolean;
    if (cred.alg === -7) {
      const raw = derToRaw(signature);
      if (!raw) return null;
      const key = await crypto.subtle.importKey('spki', toArrayBuffer(spki), ecdsaParams(), false, ['verify']);
      ok = await crypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, key, toArrayBuffer(raw), toArrayBuffer(signed));
    } else {
      const key = await crypto.subtle.importKey('spki', toArrayBuffer(spki), rsaParams(), false, ['verify']);
      ok = await crypto.subtle.verify('RSASSA-PKCS1-v1_5', key, toArrayBuffer(signature), toArrayBuffer(signed));
    }
    return ok ? counter : null;
  } catch {
    return null;
  }
}
