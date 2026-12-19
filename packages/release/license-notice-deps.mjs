import { createHash } from "node:crypto";

const sha256 = (value) => createHash("sha256").update(value).digest("hex");

/**
 * SHA-256 of third-party Cargo packages only (entries with a `source` field).
 * Workspace / path members (including the app itself) carry no `source`, so bumping
 * the app's own version never changes this digest.
 */
export function thirdPartyCargoDepsDigest(lockText) {
  const text = String(lockText ?? "").replace(/\r\n/g, "\n");
  const rows = [];
  const re = /^\[\[package\]\]\s*$/gm;
  let match;
  while ((match = re.exec(text))) {
    const end = text.indexOf("\n[", match.index + 1);
    const block = text.slice(match.index, end < 0 ? text.length : end);
    const field = (key) => new RegExp(`^${key}\\s*=\\s*"([^"]*)"`, "m").exec(block)?.[1] ?? "";
    const source = field("source");
    if (!source) continue;
    rows.push(`${field("name")}\0${field("version")}\0${source}\0${field("checksum")}`);
  }
  if (!rows.length && !/^\[\[package\]\]\s*$/m.test(text)) return sha256(text);
  rows.sort();
  return sha256(`cargo-third-party/1\n${rows.join("\n")}\n`);
}

/**
 * SHA-256 of the resolved third-party `packages:` block in `pnpm-lock.yaml`,
 * ignoring `importers:` (where the app's own version and workspace metadata sit).
 */
export function thirdPartyPnpmDepsDigest(lockText) {
  const text = String(lockText ?? "").replace(/\r\n/g, "\n");
  const lines = text.split("\n");
  const start = lines.findIndex((line) => /^packages:\s*$/.test(line));
  if (start < 0) return sha256(text);
  const section = [];
  for (let i = start + 1; i < lines.length; i += 1) {
    const line = lines[i];
    if (/^[A-Za-z0-9_-]+:/.test(line)) break;
    section.push(line);
  }
  while (section.length && section.at(-1).trim() === "") section.pop();
  return sha256(`pnpm-third-party/1\n${section.join("\n")}\n`);
}
