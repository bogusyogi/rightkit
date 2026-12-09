// G34: a published crate's packaged contents are frozen at its version. crates.io keeps each version's files forever, so a change to a
// file `cargo package` ships, made while the crate keeps a version the feed records as published (registry.cargo), leaves main and the
// registry disagreeing at one version number: package verify builds dependents against the registry's copy, not main's (2026-12-09:
// seven crates under rightkit-agent-server sat on main with changed contents under published versions, so its verify could not
// build; bogusyogi/rightkit#2174, bogusyogi/orthic#36). G29 (published-manifest.mjs) covers the RightKit requirements a root
// [workspace.dependencies] change moves; this rule covers every file in the crate's own folder that the package carries.
// Dependency-free: reads only Cargo.toml text and path names (the preflight runs with no node_modules).

import { packageIdentity } from "./published-manifest.mjs";

const SECTION = /^\s*\[([^\]]+)\]\s*(?:#.*)?$/;

/** The `include` and `exclude` arrays of a Cargo.toml's [package] section (null when absent); arrays may span lines. */
export function packageGlobs(text) {
  const lines = String(text ?? "").split(/\r?\n/);
  const out = { include: null, exclude: null };
  let section = null;
  for (let i = 0; i < lines.length; i++) {
    const head = SECTION.exec(lines[i]); if (head) { section = head[1].trim(); continue; }
    if (section !== "package") continue;
    const m = /^\s*(include|exclude)\s*=\s*(\[.*)$/.exec(lines[i]);
    if (!m) continue;
    let body = m[2];
    while (!/\]\s*(?:#.*)?$/.test(body.replace(/"[^"]*"/g, "")) && i + 1 < lines.length) body += `\n${lines[++i]}`;
    out[m[1]] = [...body.matchAll(/"([^"]*)"|'([^']*)'/g)].map((g) => g[1] ?? g[2]);
  }
  return out;
}

/** A gitignore-style pattern, as Cargo reads `include`/`exclude`, as a predicate on a crate-relative path (or any of its folders). */
export function globMatcher(pattern) {
  let p = pattern.trim();
  const anchored = p.startsWith("/") || p.replace(/\/$/, "").includes("/");
  p = p.replace(/^\//, "").replace(/\/$/, "");
  let re = "";
  for (let i = 0; i < p.length; i++) {
    const c = p[i];
    if (c === "*" && p[i + 1] === "*") { re += ".*"; i++; if (p[i + 1] === "/") i++; }
    else if (c === "*") re += "[^/]*";
    else if (c === "?") re += "[^/]";
    else re += c.replace(/[.+^${}()|[\]\\]/g, "\\$&");
  }
  const full = new RegExp(`^${anchored ? "" : "(?:.*/)?"}${re}$`);
  return (rel) => {
    const parts = rel.split("/");
    for (let n = parts.length; n > 0; n--) if (full.test(parts.slice(0, n).join("/"))) return true;
    return false;
  };
}

/** Whether `cargo package` ships the crate-relative path `rel` under these globs: Cargo.toml always; with `include`, what it matches;
 * otherwise everything but `exclude` and target/. Patterns apply in order and the last match wins, so `!pattern` re-includes (for
 * `exclude`) or drops (for `include`), as Cargo's gitignore-style matching does. */
export function isPackaged(rel, { include, exclude }) {
  if (rel === "Cargo.toml") return true;
  const lastMatch = (patterns) => {
    let hit = null;
    for (const raw of patterns) {
      const negated = raw.startsWith("!");
      if (globMatcher(negated ? raw.slice(1) : raw)(rel)) hit = !negated;
    }
    return hit === true;
  };
  if (include) return lastMatch(include);
  if (rel === "target" || rel.startsWith("target/")) return false;
  return !lastMatch(exclude ?? []);
}

const semver = (v) => String(v).split(/[.+-]/).slice(0, 3).map(Number);
const lower = (a, b) => { const x = semver(a), y = semver(b); for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] < y[i]; return false; };

/** The versions a feed records as published for each crate: registry.cargo plus legacyCargo (older published versions). */
export function publishedVersions(...feeds) {
  const out = new Map();
  const add = (name, version) => { if (!out.has(name)) out.set(name, new Set()); out.get(name).add(version); };
  for (const feed of feeds) {
    for (const [name, version] of Object.entries(feed?.registry?.cargo ?? {})) add(name, version);
    for (const [name, versions] of Object.entries(feed?.legacyCargo ?? {})) for (const version of versions ?? []) add(name, version);
  }
  return out;
}

/**
 * The published crates a push changes illegitimately. `pairs` holds one entry per crate that exists at both revisions, paired by
 * package name (so a moved folder is still the same crate): { beforeDir, afterDir, before, after, files } with each revision's
 * Cargo.toml text and the crate-relative paths whose content differs. `published` is publishedVersions() over BOTH revisions' feeds,
 * so a push cannot unpublish a version by editing the feed. Refused:
 *  - contents: a packaged file changed while the version stayed at a published one;
 *  - onto-published: the version moved onto a version already published (a second push undoing a bump);
 *  - lowered: the version went down.
 * Returns [{ kind, dir, crate, version, was, files }].
 */
export function frozenContentProblems({ pairs, beforeRoot = "", afterRoot = "", published }) {
  const out = [];
  const isPublished = (name, version) => published.get(name)?.has(version) ?? false;
  for (const pair of pairs) {
    const was = packageIdentity(pair.before, beforeRoot); const now = packageIdentity(pair.after, afterRoot);
    if (!now.name || !now.version) continue;
    const dir = pair.afterDir;
    if (was.version && now.version !== was.version) {
      if (lower(now.version, was.version)) out.push({ kind: "lowered", dir, crate: now.name, version: now.version, was: was.version, files: [] });
      else if (isPublished(now.name, now.version)) out.push({ kind: "onto-published", dir, crate: now.name, version: now.version, was: was.version, files: [] });
      continue;
    }
    if (!isPublished(now.name, now.version)) continue;
    // Both revisions' globs: a file the old package carried and the new one drops changes the package too.
    const globs = [packageGlobs(pair.before), packageGlobs(pair.after)];
    const files = pair.files.filter((rel) => globs.some((g) => isPackaged(rel, g))).sort();
    if (files.length) out.push({ kind: "contents", dir, crate: now.name, version: now.version, was: was.version, files });
  }
  return out;
}
