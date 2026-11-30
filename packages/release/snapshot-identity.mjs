import { sealedRun } from "./snapshot-git.mjs";

export const SOURCE_IDENTITY_FILE = ".rightkit-source-identity.json";
export const SOURCE_IDENTITY_SCHEMA = "rightkit.source-identity.v1";
const MARKERS = new Set(["Cargo.toml", "Package.swift", "package.json"]);
const CHUNK = 200;

export function identityDirectories(entries) {
  const dirs = new Set([""]);
  for (const e of entries) {
    const i = e.path.lastIndexOf("/");
    if (MARKERS.has(i < 0 ? e.path : e.path.slice(i + 1))) dirs.add(i < 0 ? "" : e.path.slice(0, i));
  }
  return [...dirs].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

export function sourceIdentityBytes({ checkout, commit, entries, run = sealedRun }) {
  if (!/^[0-9a-f]{40}$/.test(String(commit))) throw new Error(`the source identity needs a 40-hex SHA-1 commit id, not ${JSON.stringify(commit)}`);
  const dirs = identityDirectories(entries);
  const trees = {};
  for (let i = 0; i < dirs.length; i += CHUNK) {
    const chunk = dirs.slice(i, i + CHUNK);
    const r = run(checkout, ["rev-parse", ...chunk.map((d) => (d === "" ? `${commit}^{tree}` : `${commit}:${d}`))]);
    if (r.error || r.status !== 0) throw new Error(`git rev-parse of the commit's trees failed: ${r.error ? r.error.message : String(r.stderr ?? "").trim() || `exit ${r.status}`}`);
    const ids = String(r.stdout ?? "").split("\n").filter(Boolean);
    if (ids.length !== chunk.length || !ids.every((id) => /^[0-9a-f]{40}$/.test(id))) throw new Error(`git rev-parse answered ${ids.length} tree ids for ${chunk.length} directories`);
    chunk.forEach((d, k) => { trees[d] = ids[k]; });
  }
  return Buffer.from(`${JSON.stringify({ schema: SOURCE_IDENTITY_SCHEMA, commit, trees }, null, 2)}\n`, "utf8");
}
