// The base64 JSON boundary of the vault core. JSON has no byte type, so the core reads and writes every revision's
// `bytes` as base64 text. Two rules keep this boundary narrow:
//
// * Encoding converts a `Uint8Array` wherever one appears. Only revision bytes are byte arrays in what the browser
//   sends the core, so nothing else is converted.
// * Decoding converts only the known envelope byte fields: `bytes` of a revision row in `putRevisions` or `revisions`.
//   It walks those paths explicitly. A key called `bytes` anywhere else stays exactly what the core wrote.
//
// Every decoded text is length-bounded and shape-checked before it becomes bytes. Anything that does not decode throws
// `BoundaryError`, which names no content.
import { isRecord, MAX_ENVELOPE_BYTES, type PersistDelta, type PersistedVault } from "./types.js";

/** A value from the core, or a value for it, that is not in the shape this boundary expects. */
export class BoundaryError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "BoundaryError";
  }
}

/** Base64 of one maximum-size envelope, with padding, plus slack. Longer text is refused before it is decoded. */
export const MAX_BASE64_CHARS = Math.ceil(MAX_ENVELOPE_BYTES / 3) * 4 + 4;

const BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

/** Bytes to standard base64 with padding. Chunked so a large array never becomes one argument list. */
export function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

/** Standard base64 text to bytes. Refuses text that is too long or not strictly base64. */
export function fromBase64(text: string): Uint8Array {
  if (text.length > MAX_BASE64_CHARS || !BASE64.test(text)) {
    throw new BoundaryError("A byte field is not valid base64.");
  }
  let binary: string;
  try {
    binary = atob(text);
  } catch {
    throw new BoundaryError("A byte field is not valid base64.");
  }
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

/** JSON for the core. Every `Uint8Array` is written as base64; nothing else is changed. */
export function encodeForCore(value: unknown): string {
  return JSON.stringify(value, (_key, v: unknown) => (v instanceof Uint8Array ? toBase64(v) : v));
}

/** Parse the core's JSON text. The result is untyped until the caller decodes its known byte fields. */
export function parseFromCore(json: string): unknown {
  try {
    return JSON.parse(json) as unknown;
  } catch {
    throw new BoundaryError("The vault core returned text that is not JSON.");
  }
}

/** One revision row: its `bytes` text becomes bytes. Any other field is copied as it was. */
export function decodeRevisionRow(row: unknown): unknown {
  if (!isRecord(row) || typeof row["bytes"] !== "string") {
    throw new BoundaryError("A revision row has no byte field.");
  }
  return { ...row, bytes: fromBase64(row["bytes"]) };
}

function decodeRows(rows: unknown, what: string): unknown[] {
  if (!Array.isArray(rows)) throw new BoundaryError(`The ${what} list is missing.`);
  return rows.map(decodeRevisionRow);
}

/**
 * A delta from the core with its revision bytes decoded. The rest of the delta is passed on unchanged; the store checks
 * every record's shape before it writes anything.
 */
export function decodeDelta(raw: unknown): PersistDelta {
  if (!isRecord(raw)) throw new BoundaryError("The vault core returned no delta.");
  return { ...raw, putRevisions: decodeRows(raw["putRevisions"], "revision") } as unknown as PersistDelta;
}

/**
 * A stored vault from the core's `create` (it has no queue yet) with its revision rows' bytes decoded. The shape is
 * checked by the store before any write.
 */
export function decodePersisted(raw: unknown): Omit<PersistedVault, "queue"> {
  if (!isRecord(raw)) throw new BoundaryError("The vault core returned no stored vault.");
  return { ...raw, revisions: decodeRows(raw["revisions"], "revision") } as unknown as Omit<PersistedVault, "queue">;
}
