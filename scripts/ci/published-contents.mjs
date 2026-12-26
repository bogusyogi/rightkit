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
 *  - contents: a packaged file changed, in more than its test-only code (changedBeyondTests; `pair.read(side, rel)` gives the texts),
 *    while the version stayed at a published one;
 *  - onto-published: the version moved onto a version already published (a second push undoing a bump);
 *  - lowered: the version went down.
 * Returns [{ kind, dir, crate, version, was, files }].
 */
/** A file's text with its test-only code taken out (owner ruling, 2026-12-23: a change that is only test code needs no version).
 * Rust (`#[cfg(test)]` below also means `#[cfg(all(test, ...))]`, see testAttribute): a block that begins with `#[cfg(test)]` and then `mod <name> {` at one indentation (any depth: private code inside a platform
 * module), up to the first line that is exactly that indentation plus `}` (the code is rustfmt-ed, so that line closes the module; a
 * raw string with such a line ends the block early and the rest counts as product), and the two lines `#[cfg(test)]` + `mod <name>;`
 * at one indentation. Cargo.toml: the
 * `[dev-dependencies]` table. Nothing else: a `#[cfg(test)]` fn, use or const is product code. A block with no closing line stays. */
/** Is the line an attribute that compiles its item only for tests? `#[cfg(test)]`, or `#[cfg(all(...))]` with `test` as a direct member:
 * every member of all() must hold, so the item never reaches a product build. `any(test, ...)` and `not(test)` do reach one and are no
 * test attributes, nor is `test` nested deeper (`all(unix, any(test, x))`). Returns the indentation, or null. */
export function testAttribute(line) {
  const m = /^( *)#\[cfg\((.*)\)\]$/.exec(line ?? "");
  if (!m) return null;
  const cfg = m[2].trim();
  if (cfg === "test") return m[1];
  const all = /^all\s*\((.*)\)$/.exec(cfg);
  if (!all) return null;
  const members = []; let depth = 0; let cur = ""; let quote = false;
  for (const ch of all[1]) {
    if (ch === '"') quote = !quote;
    if (!quote && ch === "(") depth += 1;
    if (!quote && ch === ")") depth -= 1;
    if (depth < 0) return null; // the all( closed early: `all(a) , b)` is not one all()
    if (!quote && depth === 0 && ch === ",") { members.push(cur.trim()); cur = ""; } else cur += ch;
  }
  if (depth !== 0 || quote) return null;
  members.push(cur.trim());
  return members.includes("test") ? m[1] : null;
}
export function withoutTestCode(rel, text) {
  const lines = String(text ?? "").split("\n");
  const out = [];
  if (rel === "Cargo.toml") {
    let dev = false;
    for (const line of lines) {
      const head = SECTION.exec(line);
      if (head) dev = head[1].trim() === "dev-dependencies";
      if (!dev) out.push(line);
    }
    return out.join("\n");
  }
  if (!rel.endsWith(".rs")) return String(text ?? "");
  for (let i = 0; i < lines.length; i++) {
    // The one empty line rustfmt keeps before such an item goes with it.
    const drop = (last) => { if (out.at(-1) === "") out.pop(); i = last; };
    const indent = testAttribute(lines[i]);
    const attr = indent === null ? null : [lines[i], indent];
    const next = attr ? lines[i + 1] ?? "" : "";
    if (attr && next.startsWith(attr[1]) && /^mod [A-Za-z_][A-Za-z0-9_]*;$/.test(next.slice(attr[1].length))) { drop(i + 1); continue; }
    if (attr && next.startsWith(attr[1]) && /^mod [A-Za-z_][A-Za-z0-9_]* \{$/.test(next.slice(attr[1].length))) {
      const end = lines.indexOf(`${attr[1]}}`, i + 2);
      if (end !== -1) { drop(end); continue; }
    }
    out.push(lines[i]);
  }
  return out.join("\n");
}
/** The files that can declare the module file `rel` (crate-relative): `mod.rs` beside it, the crate roots in `src`, or the file named
 * after its folder; with the module's name. null for a file that is no module file. */
export function moduleParents(rel) {
  const parts = rel.split("/");
  const file = parts.pop();
  if (!file.endsWith(".rs")) return null;
  let name = file.slice(0, -3);
  if (file === "mod.rs") { if (!parts.length) return null; name = parts.pop(); }
  if (!parts.length) return null;
  const dir = parts.join("/");
  const parents = [`${dir}/mod.rs`, `${dir}.rs`];
  if (dir === "src") parents.push("src/lib.rs", "src/main.rs");
  return { name, parents: parents.filter((p) => p !== rel) };
}
/** Only a column-0 declaration excepts the module's own file: one inside an inline module names a file in another folder.
 * Is `rel` the own file of a module declared in column 0 as `#[cfg(test)]` + `mod <name>;` at this revision? `read(rel)` gives a
 * file's text there, undefined when absent. */
export function isTestModuleFile(rel, read) {
  const m = moduleParents(rel);
  if (!m) return false;
  return m.parents.some((parent) => {
    const lines = String(read(parent) ?? "").split("\n");
    return lines.some((line, i) => line === `mod ${m.name};` && testAttribute(lines[i - 1]) === "");
  });
}
/** A Rust file under the crate's own `tests/` folder: test code even when the package ships it. */
export const isOwnTestFile = (rel) => /^tests\/.+\.rs$/.test(rel);
/** Does product code pull the file in? `texts` are the crate's `src` files and `build.rs` at both revisions: one that holds `include!`,
 * `include_str!` or `#[path` and the file's name anywhere counts, so a reference split over lines is still seen. */
export function namedBySource(rel, texts) {
  const name = rel.split("/").pop();
  return texts.some((text) => /include!|include_str!|#\[path/.test(text) && text.includes(name));
}
/** Does `rel` differ between the revisions once test-only code is taken out? A Rust file under `tests/` never does, unless product code
 * names it (`sources(side)` gives the texts namedBySource reads; without it such a file is judged like any other). `read(side, rel)` gives its text at "before" or "after",
 * undefined when absent. A test module's own file counts as empty at a revision that declares it so. Without `read`, every listed
 * file differs. */
export function changedBeyondTests(rel, read, sources) {
  if (!read) return true;
  if (isOwnTestFile(rel) && sources && !namedBySource(rel, [...sources("before"), ...sources("after")])) return false;
  const at = (side) => {
    const text = read(side, rel);
    if (text === undefined) return "";
    if (isTestModuleFile(rel, (p) => read(side, p))) return "";
    return withoutTestCode(rel, text);
  };
  return at("before") !== at("after");
}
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
    // pair.files is already a Git content/mode delta. Only Rust files and
    // Cargo.toml can have test-only edits; do not decode other packaged bytes.
    const files = pair.files.filter((rel) => globs.some((g) => isPackaged(rel, g))
      && ((rel !== "Cargo.toml" && !rel.endsWith(".rs")) || changedBeyondTests(rel, pair.read, pair.sources))).sort();
    if (files.length) out.push({ kind: "contents", dir, crate: now.name, version: now.version, was: was.version, files });
  }
  return out;
}
