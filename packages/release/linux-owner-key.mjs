// The Linux owner-key check (ruling K12, bogusyogi/orthic#48). While the Linux build is in development,
// rightkit-control trusts development keys on Linux (LINUX_DEVELOPMENT_KEYS, one per cloud lane) so cloud
// runs can open the owner door without the owner's machines. No Linux release may carry any of them, and
// every Linux release must carry the owner's real key. Both are 65-byte uncompressed P-256 public keys, compiled into the app as one contiguous run
// of bytes, so the check reads the shipped bytes themselves: it does not trust a build flag or a note.
import { readFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";

export const LINUX_OWNER_KEY_SCHEMA = "rightkit.linux-owner-key/2";
const KEY_HEX = /^04[0-9a-f]{128}$/;

export class LinuxOwnerKeyError extends Error {
  constructor(message) {
    super(message);
    this.name = "LinuxOwnerKeyError";
  }
}

/** Reads and validates the key record (`linux-owner-key.json` beside this file unless `file` is given). */
export function readLinuxOwnerKeys({ file = new URL("./linux-owner-key.json", import.meta.url), fs = { readFileSync } } = {}) {
  let record;
  try {
    record = JSON.parse(String(fs.readFileSync(file)));
  } catch (error) {
    throw new LinuxOwnerKeyError(`linux owner key: the record cannot be read: ${error.message}`);
  }
  if (record?.schema !== LINUX_OWNER_KEY_SCHEMA) throw new LinuxOwnerKeyError(`linux owner key: the record's schema is ${JSON.stringify(record?.schema)}, expected ${LINUX_OWNER_KEY_SCHEMA}`);
  const listed = record.development;
  if (!Array.isArray(listed)) throw new LinuxOwnerKeyError("linux owner key: the record's development keys are not a list");
  for (const entry of listed) {
    if (typeof entry?.lane !== "string" || !entry.lane.trim()) throw new LinuxOwnerKeyError("linux owner key: a development key does not name its lane");
    if (!KEY_HEX.test(entry.key ?? "")) throw new LinuxOwnerKeyError(`linux owner key: ${entry.lane}'s development key is not a 65-byte uncompressed P-256 key in hex`);
  }
  if (new Set(listed.map((entry) => entry.key)).size !== listed.length) throw new LinuxOwnerKeyError("linux owner key: a development key is listed twice");
  if (record.owner !== null && !KEY_HEX.test(record.owner ?? "")) throw new LinuxOwnerKeyError("linux owner key: the record's owner key is not a 65-byte uncompressed P-256 key in hex (or null)");
  if (listed.some((entry) => entry.key === record.owner)) throw new LinuxOwnerKeyError("linux owner key: the owner key is a development key");
  return {
    development: listed.map((entry) => ({ lane: entry.lane, bytes: Buffer.from(entry.key, "hex") })),
    owner: record.owner === null ? null : Buffer.from(record.owner, "hex"),
  };
}

/**
 * The refusals for one Linux release, given the bytes it ships (`parts`: `{ name, bytes }`). Empty means the
 * release may go out: no part carries a development key, and some part carries the owner's key.
 */
export function linuxOwnerKeyFindings(parts, keys = readLinuxOwnerKeys()) {
  const findings = [];
  for (const part of parts) {
    for (const key of keys.development) {
      if (part.bytes.indexOf(key.bytes) !== -1) findings.push(`${part.name} carries a Linux development key (${key.lane}); a Linux release must not (K12, bogusyogi/orthic#48)`);
    }
  }
  if (keys.owner === null) {
    findings.push("the owner's real Linux key has not been recorded (linux-owner-key.json \"owner\" is null), so no Linux release can go out; the owner makes the key and it replaces the development keys in rightkit-control (K12, bogusyogi/orthic#48)");
  } else if (!parts.some((part) => part.bytes.indexOf(keys.owner) !== -1)) {
    findings.push("no shipped file carries the owner's real Linux key, so the release would not open the owner door with it; build against a rightkit-control that has it (K12, bogusyogi/orthic#48)");
  }
  return findings;
}

/** Throws a `LinuxOwnerKeyError` naming every refusal, or returns when the release may go out. */
export function requireLinuxOwnerKey(parts, keys = readLinuxOwnerKeys()) {
  const findings = linuxOwnerKeyFindings(parts, keys);
  if (findings.length) throw new LinuxOwnerKeyError(`linux owner key: refused:\n- ${findings.join("\n- ")}`);
}

/** The parts of a packed `.tar.gz`: its uncompressed bytes as one part (a tar keeps each file's bytes contiguous). */
export function tarGzParts(name, bytes) {
  return [{ name, bytes: gunzipSync(bytes) }];
}
