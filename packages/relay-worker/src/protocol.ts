import { blake3 } from "@noble/hashes/blake3.js";

export const Frame = {
  serverChallenge: 0,
  clientAuth: 1,
  serverConfirmsAuth: 2,
  serverDeniesAuth: 3,
  clientDatagram: 4,
  clientDatagramBatch: 5,
  relayDatagram: 6,
  relayDatagramBatch: 7,
  endpointGone: 8,
  ping: 9,
  pong: 10,
  status: 13,
} as const;

export const Status = { healthy: 0, sameEndpointConnected: 1, rateLimited: 2 } as const;

export const KEY_BYTES = 32;
export const MAX_FRAME_BYTES = 64 * 1024 + 1;
const SIGNATURE_BYTES = 64;
const CHALLENGE_CONTEXT = new TextEncoder().encode("iroh-relay handshake v1 challenge signature");

export type Version = "iroh-relay-v1" | "iroh-relay-v2";

export function pickVersion(offered: string | null): Version | null {
  const names = (offered ?? "").split(",").map((name) => name.trim());
  if (names.includes("iroh-relay-v2")) return "iroh-relay-v2";
  if (names.includes("iroh-relay-v1")) return "iroh-relay-v1";
  return null;
}

export function hex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) out += byte.toString(16).padStart(2, "0");
  return out;
}

export function unhex(text: string, length: number): Uint8Array | null {
  if (text.length !== length * 2 || !/^[0-9a-f]+$/.test(text)) return null;
  return Uint8Array.from({ length }, (_, i) => Number.parseInt(text.slice(i * 2, i * 2 + 2), 16));
}

export function frame(type: number, ...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(1 + parts.reduce((sum, part) => sum + part.length, 0));
  out[0] = type;
  let at = 1;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

export function denial(reason: string): Uint8Array {
  const text = new TextEncoder().encode(reason).subarray(0, 127);
  return frame(Frame.serverDeniesAuth, Uint8Array.of(text.length), text);
}

export interface ClientAuth {
  key: Uint8Array;
  signature: Uint8Array;
}

export function readClientAuth(bytes: Uint8Array): ClientAuth | null {
  if (bytes.length !== 1 + KEY_BYTES + 1 + SIGNATURE_BYTES) return null;
  if (bytes[0] !== Frame.clientAuth || bytes[1 + KEY_BYTES] !== SIGNATURE_BYTES) return null;
  return { key: bytes.slice(1, 1 + KEY_BYTES), signature: bytes.slice(2 + KEY_BYTES) };
}

export async function verify(key: Uint8Array, signature: Uint8Array, message: Uint8Array): Promise<boolean> {
  try {
    const imported = await crypto.subtle.importKey("raw", key, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, imported, signature, message);
  } catch {
    return false;
  }
}

export function challengeMessage(challenge: Uint8Array): Uint8Array {
  return blake3(challenge, { context: CHALLENGE_CONTEXT });
}
