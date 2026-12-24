// Fetches one file out of a zip archive, checks it against its pinned SHA-256 and writes it atomically to each target.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { inflateRawSync } from "node:zlib";

const sha256 = (buffer) => createHash("sha256").update(buffer).digest("hex");

export function zipMember(zip, name) {
  let eocd = -1;
  for (let i = zip.length - 22; i >= Math.max(0, zip.length - 65557); i--) {
    if (zip.readUInt32LE(i) === 0x06054b50) { eocd = i; break; }
  }
  if (eocd < 0) throw new Error("archive has no zip directory");
  const count = zip.readUInt16LE(eocd + 10);
  let p = zip.readUInt32LE(eocd + 16);
  for (let n = 0; n < count; n++) {
    if (zip.readUInt32LE(p) !== 0x02014b50) throw new Error("corrupt zip directory");
    const method = zip.readUInt16LE(p + 10);
    const size = zip.readUInt32LE(p + 20);
    const nameLength = zip.readUInt16LE(p + 28);
    const extra = zip.readUInt16LE(p + 30);
    const comment = zip.readUInt16LE(p + 32);
    const local = zip.readUInt32LE(p + 42);
    const entry = zip.toString("utf8", p + 46, p + 46 + nameLength);
    if (entry === name) {
      const start = local + 30 + zip.readUInt16LE(local + 26) + zip.readUInt16LE(local + 28);
      const data = zip.subarray(start, start + size);
      if (method === 0) return data;
      if (method === 8) return inflateRawSync(data);
      throw new Error(`unsupported zip method ${method}`);
    }
    p += 46 + nameLength + extra + comment;
  }
  throw new Error(`${name} is not in the archive`);
}

/** Resolves to false when every target already matches the pin. `mismatch` is appended to a pin failure. */
export async function fetchPinnedAsset({ url, archiveSha256, member, memberSha256, targets, mismatch = "", log = console.log, warn = console.warn, fetcher = fetch }) {
  if (targets.every((path) => existsSync(path) && sha256(readFileSync(path)) === memberSha256)) return false;
  const response = await fetcher(url, { redirect: "follow" }).catch((error) => { throw new Error(`download failed: ${error.message}`); });
  if (!response.ok) throw new Error(`download failed: HTTP ${response.status} from ${url}`);
  const archive = Buffer.from(await response.arrayBuffer());
  const got = sha256(archive);
  const data = zipMember(archive, member);
  if (sha256(data) !== memberSha256) throw new Error(`${member} SHA-256 mismatch (archive ${got})${mismatch && `\n  ${mismatch}`}`);
  if (got !== archiveSha256) warn(`archive SHA-256 ${got} differs from the pin ${archiveSha256}; the file matches its pin, so it is used. Review the package and its licence.`);
  for (const target of targets) {
    mkdirSync(dirname(target), { recursive: true });
    const temporary = `${target}.tmp`;
    writeFileSync(temporary, data);
    renameSync(temporary, target);
    log(`wrote ${target}`);
  }
  return true;
}
