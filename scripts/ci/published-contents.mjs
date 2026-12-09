// G33: a published crate's packaged contents are frozen at its version. crates.io keeps each version's files forever, so a change to a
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
 * otherwise everything but `exclude` and target/. */
export function isPackaged(rel, { include, exclude }) {
  if (rel === "Cargo.toml") return true;
  if (include) return include.some((g) => globMatcher(g)(rel));
  if (rel === "target" || rel.startsWith("target/")) return false;
  return !(exclude ?? []).some((g) => globMatcher(g)(rel));
}

/**
 * The published crates whose packaged files changed at the same version. `changes` maps a crate folder (crates/<dir>) to the
 * crate-relative paths that differ between the two revisions; `before`/`after` map the folder to its Cargo.toml text (absent when the
 * crate does not exist there), with the root Cargo.toml as `beforeRoot`/`afterRoot` for an inherited version; `published` is the feed's
 * registry.cargo. Returns [{ dir, crate, version, files }].
 */
export function frozenContentProblems({ changes, before, after, beforeRoot = "", afterRoot = "", published }) {
  const out = [];
  for (const [dir, rels] of changes) {
    if (!before.has(dir) || !after.has(dir)) continue;
    const was = packageIdentity(before.get(dir), beforeRoot); const now = packageIdentity(after.get(dir), afterRoot);
    if (!now.name || !now.version || was.version !== now.version || published?.[now.name] !== now.version) continue;
    // Both revisions' globs: a file the old package carried and the new one drops changes the package too.
    const globs = [packageGlobs(before.get(dir)), packageGlobs(after.get(dir))];
    const files = rels.filter((rel) => globs.some((g) => isPackaged(rel, g))).sort();
    if (files.length) out.push({ dir, crate: now.name, version: now.version, files });
  }
  return out;
}
