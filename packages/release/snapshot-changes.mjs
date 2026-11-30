import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

export const MAX_PATHS = 5000;
export const MAX_PREFIXES = 2000;
const LINK_MODE = "120000";

const slash = (p) => String(p ?? "").split(/[\\/]+/).filter(Boolean).join("/");
const prefixOf = (rel) => rel.split("/").slice(0, 2).join("/");

export function createChangeLedger({ maxPaths = MAX_PATHS, maxPrefixes = MAX_PREFIXES } = {}) {
  let changed = new Set(); let renamed = new Set(); let collapsed = false; let unknown = false;
  const collapse = () => {
    const next = new Set();
    for (const p of [...changed, ...renamed]) next.add(prefixOf(p));
    changed = new Set(); renamed = next; collapsed = true;
    if (renamed.size > maxPrefixes) { unknown = true; renamed = new Set(); }
  };
  return {
    touch(type, rel) {
      if (unknown) return;
      const p = slash(rel);
      if (!p) { if (type !== "change") { unknown = true; changed = new Set(); renamed = new Set(); } return; }
      if (collapsed) { renamed.add(prefixOf(p)); if (renamed.size > maxPrefixes) { unknown = true; renamed = new Set(); } return; }
      (type === "change" ? changed : renamed).add(p);
      if (changed.size + renamed.size > maxPaths) collapse();
    },
    list() { return unknown ? null : { changed: [...changed].sort(), renamed: [...renamed].sort() }; },
    get unknown() { return unknown; },
  };
}

export function blobOid(bytes, objectFormat = "sha1") {
  return createHash(objectFormat === "sha256" ? "sha256" : "sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex");
}

export function entriesToRecheck(entries, changes, { platform = process.platform } = {}) {
  const fold = platform === "win32" || platform === "darwin" ? (s) => s.toLowerCase() : (s) => s;
  const exact = new Set((changes?.changed ?? []).map((p) => fold(slash(p))));
  const roots = (changes?.renamed ?? []).map((p) => fold(slash(p)));
  const rootSet = new Set(roots);
  const under = (p) => { if (rootSet.has(p)) return true; let at = p.lastIndexOf("/"); while (at > 0) { if (rootSet.has(p.slice(0, at))) return true; at = p.lastIndexOf("/", at - 1); } return false; };
  return entries.filter((e) => { const p = fold(e.path); return exact.has(p) || under(p); });
}

export function treeStandsAfterChanges({ dir, entries, changes, objectFormat = null, platform = process.platform, read = (f) => fs.readFileSync(f), lstat = (f) => fs.lstatSync(f) }) {
  if (!changes || !Array.isArray(changes.changed) || !Array.isArray(changes.renamed)) return { ok: false, why: "what changed is not known" };
  if (!Array.isArray(entries) || entries.length === 0) return { ok: false, why: "the commit has no files to compare" };
  const named = new Set(entriesToRecheck(entries, changes, { platform }));
  const stats = new Map();
  for (const e of entries) {
    let st = null; try { st = lstat(path.join(dir, ...e.path.split("/"))); } catch { st = null; }
    stats.set(e, st);
    if (!st || st.nlink > 1) named.add(e);
  }
  const touched = entries.filter((e) => named.has(e));
  if (touched.length === entries.length) return { ok: false, why: "every file of the commit may have changed: that is a whole-tree hash" };
  for (const e of touched) {
    if (e.mode === LINK_MODE) return { ok: false, why: `${e.path} is a link` };
    const file = path.join(dir, ...e.path.split("/"));
    const st = stats.get(e);
    if (!st) { try { lstat(file); } catch (error) { return { ok: false, why: `${e.path}: ${error?.code ?? "cannot be read"}` }; } return { ok: false, why: `${e.path}: cannot be read` }; }
    if (!st.isFile() || st.isSymbolicLink?.()) return { ok: false, why: `${e.path} is not a regular file` };
    let bytes; try { bytes = read(file); } catch (error) { return { ok: false, why: `${e.path}: ${error?.code ?? "cannot be read"}` }; }
    if (blobOid(bytes, objectFormat ?? (String(e.oid).length === 64 ? "sha256" : "sha1")) !== e.oid) return { ok: false, why: `${e.path} is not the commit's bytes` };
  }
  return { ok: true, checked: touched.length };
}
