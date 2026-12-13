import { toArrayBuffer } from '../base64.js';

/**
 * Ed25519 verification through WebCrypto. Workers has shipped `Ed25519` (and the older `NODE-ED25519`
 * name) in workerd; a runtime without either reports `null` from `verifyEd25519` and the v2 routes then
 * reject authenticated writes when the runtime lacks Ed25519 (REQUIRE_ED25519 defaults true; only a trimmed, lowercased "false" turns it off).
 * Clients still verify everything again; see README, "Signature checks".
 */
type Variant = 'Ed25519' | 'NODE-ED25519';

/** A valid compressed point (y = 1, the identity), used only to probe what the runtime supports. */
const PROBE = Uint8Array.of(1, ...new Array<number>(31).fill(0));

function algorithm(variant: Variant): { name: string; namedCurve?: string } {
  return variant === 'Ed25519' ? { name: 'Ed25519' } : { name: 'NODE-ED25519', namedCurve: 'Ed25519' };
}

let detected: Promise<Variant | null> | undefined;

function detect(): Promise<Variant | null> {
  detected ??= (async (): Promise<Variant | null> => {
    for (const variant of ['Ed25519', 'NODE-ED25519'] as const) {
      try {
        await crypto.subtle.importKey('raw', toArrayBuffer(PROBE), algorithm(variant), false, ['verify']);
        return variant;
      } catch {
        // Not supported under this name; try the next one.
      }
    }
    return null;
  })();
  return detected;
}

/** True when this runtime can verify Ed25519 signatures. */
export async function ed25519Available(): Promise<boolean> {
  return (await detect()) !== null;
}

/**
 * Verify `signature` over `message` with the 32-byte public key. Returns null when the runtime has no
 * Ed25519 (the caller records and does not refuse), false for a bad key or signature.
 */
export async function verifyEd25519(publicKey: Uint8Array, message: Uint8Array, signature: Uint8Array): Promise<boolean | null> {
  const variant = await detect();
  if (variant === null) return null;
  if (publicKey.length !== 32 || signature.length !== 64) return false;
  try {
    const key = await crypto.subtle.importKey('raw', toArrayBuffer(publicKey), algorithm(variant), false, ['verify']);
    return await crypto.subtle.verify(algorithm(variant), key, toArrayBuffer(signature), toArrayBuffer(message));
  } catch {
    return false;
  }
}
