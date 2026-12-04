import { toArrayBuffer } from '../base64.js';
import { DOMAIN } from './limits.js';

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: false });
const HEX = /^(?:[0-9a-f]{2})*$/;

/**
 * The canonical encoding of rightkit-vault-sync (codec.rs `Enc`): a domain label, then length-prefixed
 * fields. Integers are big endian; every length is a u64. The worker rebuilds the signed bytes with it so
 * it can check what a device signed without holding any key.
 */
export class Enc {
  private readonly parts: Uint8Array[] = [];

  constructor(domain: string) {
    this.str(domain);
  }

  bytes(field: Uint8Array): this {
    this.u64(field.length);
    this.parts.push(field);
    return this;
  }

  str(field: string): this {
    return this.bytes(encoder.encode(field));
  }

  u8(v: number): this {
    this.parts.push(Uint8Array.of(v));
    return this;
  }

  u64(v: number): this {
    if (!Number.isSafeInteger(v) || v < 0) throw new RangeError('u64 out of range');
    const b = new Uint8Array(8);
    new DataView(b.buffer).setBigUint64(0, BigInt(v));
    this.parts.push(b);
    return this;
  }

  finish(): Uint8Array {
    const total = this.parts.reduce((n, p) => n + p.length, 0);
    const out = new Uint8Array(total);
    let at = 0;
    for (const p of this.parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  }
}

/** Reads what `Enc` wrote. Every method returns null on truncated input instead of throwing. */
export class Dec {
  private at = 0;

  constructor(private readonly data: Uint8Array) {}

  private take(n: number): Uint8Array | null {
    if (n < 0 || this.at + n > this.data.length) return null;
    const out = this.data.subarray(this.at, this.at + n);
    this.at += n;
    return out;
  }

  u8(): number | null {
    return this.take(1)?.[0] ?? null;
  }

  u64(): number | null {
    const b = this.take(8);
    if (!b) return null;
    const v = new DataView(b.buffer, b.byteOffset, 8).getBigUint64(0);
    return v <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(v) : null;
  }

  bytes(): Uint8Array | null {
    const n = this.u64();
    return n === null ? null : this.take(n);
  }

  str(): string | null {
    const b = this.bytes();
    if (!b) return null;
    try {
      return decoder.decode(b);
    } catch {
      return null;
    }
  }

  done(): boolean {
    return this.at === this.data.length;
  }
}

export async function sha256(data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', toArrayBuffer(data)));
}

export function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

/** Lower-case hex only (the serde form of rightkit-vault-sync). Null on odd length, other characters or a wrong length. */
export function fromHex(text: unknown, expectedBytes?: number): Uint8Array | null {
  if (typeof text !== 'string' || !HEX.test(text)) return null;
  if (expectedBytes !== undefined && text.length !== expectedBytes * 2) return null;
  const out = new Uint8Array(text.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(text.slice(i * 2, i * 2 + 2), 16);
  return out;
}

export function equalBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a[i]! ^ b[i]!;
  return diff === 0;
}

/** Chain link: H(domain, prev, seq, envelope_hash) (client.rs `chain_link`). */
export async function chainLink(prev: Uint8Array, seq: number, envelopeHash: Uint8Array): Promise<Uint8Array> {
  return sha256(new Enc(DOMAIN.chain).bytes(prev).u64(seq).bytes(envelopeHash).finish());
}

/** Device id: the first 16 bytes of H(domain, sign_key, enc_key), as hex (identity.rs `DeviceId::derive`). */
export async function deriveDeviceId(signKey: Uint8Array, encKey: Uint8Array): Promise<string> {
  const digest = await sha256(new Enc(DOMAIN.deviceId).bytes(signKey).bytes(encKey).finish());
  return toHex(digest.subarray(0, 16));
}
