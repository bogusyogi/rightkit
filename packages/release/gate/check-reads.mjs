// What one Class A check reads, when that is less than the whole repository (bogusyogi/orthic#36).
//
// The RustRight gate keeps a pass per check, keyed on the command and on the objects of the paths the check says
// it reads. `.` is the commit's root tree, so a check that reads `.` runs again on any change to any file. A check
// that names less runs again only when what it names changes, which is right exactly when it names everything it
// opens. So nothing here guesses: a read set is given only where it can be shown, the check itself refuses a file
// outside it on every run (`outsideReads`), and where it cannot be shown the answer is `.`.
//
// Two things a narrowed check no longer gets from `.` are put in every check's key instead (generateSteps):
// the checker's own code (`checkerIdentity`) and the versions of the tools it starts (`TOOL_FINGERPRINTS`).

import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";

const posix = (p) => String(p).split(path.sep).join("/");
const under = (file, dir) => dir === "." || file === dir || file.startsWith(`${dir}/`);

// ---- the checker's own code ----

// The package this file is in: the code that plans and runs every `right-release scan`.
export const CHECKER_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
// Not the checker: its tests, its prose, and the data only its tests read.
const NOT_CHECKER_DIRS = new Set(["node_modules", "fixtures", "test-support"]);
const NOT_CHECKER_FILE = /(?:\.test\.mjs|\.md)$/;

export function checkerFiles(dir = CHECKER_DIR) {
  const out = [];
  const walk = (rel) => {
    for (const entry of fs.readdirSync(path.join(dir, rel), { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
      const child = rel ? `${rel}/${entry.name}` : entry.name;
      if (entry.isDirectory()) { if (!NOT_CHECKER_DIRS.has(entry.name) && !entry.name.startsWith(".")) walk(child); }
      else if (entry.isFile() && !NOT_CHECKER_FILE.test(entry.name)) out.push(child);
    }
  };
  walk("");
  return out;
}

// One word for the checker's code as it is on disk. Line endings are read as they are: a key is a machine's own.
// `without` names files of the checker's folder that the word leaves out (`checkerFeed`).
export function checkerIdentity(dir = CHECKER_DIR, { without = [] } = {}) {
  const h = crypto.createHash("sha256");
  for (const f of checkerFiles(dir)) {
    if (without.includes(f)) continue;
    h.update(f); h.update("\0"); h.update(fs.readFileSync(path.join(dir, f))); h.update("\0");
  }
  return h.digest("hex").slice(0, 32);
}

// The gate runs each fingerprint and puts what it prints in every check's key (RustRight config.go `context`).
// The type checker and the formatter's toolchain are in files a check reads (the lockfile, rust-toolchain.toml);
// these two are on the machine and in no file of the commit.
export const TOOL_FINGERPRINTS = Object.freeze(["node --version", "pnpm --version"]);
export const checkerFingerprint = (dir = CHECKER_DIR, { without = [] } = {}) => `echo right-release-checker-${checkerIdentity(dir, { without })}`;

// Where the checker's folder is in the repository `root`, from the root; null when it is not in it.
function checkerPlace(root, dir) {
  if (typeof root !== "string") return null;
  // Where a folder really is, also when its last parts are not on disk.
  const real = (p) => { const abs = path.resolve(p); try { return fs.realpathSync(abs); } catch { const up = path.dirname(abs); return up === abs ? abs : path.join(real(up), path.basename(abs)); } };
  const rel = posix(path.relative(real(root), real(dir))) || ".";
  return rel === ".." || rel.startsWith("../") || path.isAbsolute(rel) ? null : rel;
}

// ---- the version feed ----

// rightkit-versions.json is data in the checker's folder, and every published version changes it. As part of the
// checker's word it ran every check again on each such change (bogusyogi/orthic#36). Where the checker is in the
// repository the feed is a file of the commit: a check that reads it names it, and the word leaves it out.
export const VERSION_FEED = "rightkit-versions.json";

// The feed as a file of the commit; null when the checker is not in the repository `root` or the commit does not
// hold the feed. Then the feed is the install's, no check can name it, and it stays in the checker's word.
export function checkerFeed(tracked, root, dir = CHECKER_DIR) {
  const rel = checkerPlace(root, dir);
  if (rel === null) return null;
  const feed = rel === "." ? VERSION_FEED : `${rel}/${VERSION_FEED}`;
  return tracked.includes(feed) ? feed : null;
}

// Rules that read less than the repository and do not open the feed. Each reads only the files its row lists
// (changelog-version, ownership-catalog, signing-receipt-in-snapshot), or only the files it is given (the per-file
// rules: the feed is one of json-parse's files and is keyed as that file), or starts a tool on its own read set
// (tsc, cargo). Shown on this repository by running every such check with each file call traced. A rule that reads
// less than the repository and is not named here has the feed added to what it reads. `scan` holds each of these
// rules to it on every run (watchOpens): a scan that opens the feed is refused.
export const FEED_NOT_READ = Object.freeze(["cargo-package-list", "changelog-version", "json-parse", "node-check", "ownership-catalog", "rustfmt", "signing-receipt-in-snapshot", "toml-parse", "tsc", "yaml-parse"]);

// A check's reads with the feed, where the checker's word no longer holds it and the reads do not already.
export const feedReads = (rule, reads, feed) => (feed === null || FEED_NOT_READ.includes(rule) || reads.some((p) => under(feed, p)) ? reads : [...reads, feed].sort());

// FEED_NOT_READ is a claim about code that can change, so a scan of such a rule is held to it on every run: the
// calls that open a file are watched (in this process) while it runs, and an open of the feed is reported. A rule
// that starts a tool (tsc, rustfmt, cargo) is held by its own reads instead (holdToReads). `files` are the paths
// to watch; the result is the ones that were opened, as given.
const REAL_PATH = fs.realpathSync;
const OPENERS = ["readFileSync", "openSync", "readFile", "open", "createReadStream", "copyFileSync", "copyFile"];
const PROMISE_OPENERS = ["readFile", "open", "copyFile"];
export async function watchOpens(files, run) {
  const key = (p) => (process.platform === "win32" ? p.toLowerCase() : p);
  const watched = new Map();
  for (const f of files) {
    const abs = path.resolve(f);
    watched.set(key(abs), f);
    try { watched.set(key(REAL_PATH(abs)), f); } catch { /* not on disk: the plain path is all there is */ }
  }
  const opened = new Set();
  const note = (p) => {
    let name = null;
    try { name = p instanceof URL ? fileURLToPath(p) : typeof p === "string" ? p : Buffer.isBuffer(p) ? p.toString() : null; } catch { return; }
    if (name === null) return;
    const abs = path.resolve(name);
    let hit = watched.get(key(abs));
    if (hit === undefined) { try { hit = watched.get(key(REAL_PATH(abs))); } catch { /* not on disk */ } }
    if (hit !== undefined) opened.add(hit);
  };
  const saved = [];
  const wrap = (holder, name) => {
    const original = holder[name];
    if (typeof original !== "function") return;
    saved.push([holder, name, original]);
    holder[name] = function (...args) { note(args[0]); return original.apply(this, args); };
  };
  for (const name of OPENERS) wrap(fs, name);
  for (const name of PROMISE_OPENERS) wrap(fs.promises, name);
  syncBuiltinESMExports();
  try { await run(); }
  finally {
    for (const [holder, name, original] of saved.reverse()) holder[name] = original;
    syncBuiltinESMExports();
  }
  return [...opened].sort();
}

// ---- the rules the gate runs per file ----

// The gate keeps a pass per file for these rules, in a slot keyed on every other file under the check's reads
// (RustRight classa.go planChecks). With `.` that is every file of the repository that the rule does not check,
// so a change to any of them ran the rule again on all of its files. Named here: the files, besides the ones it
// checks, that decide what the rule checks or how. Nothing else a commit carries can change its answer for a file.
const FIXTURES = ".rightkit/fixture-files.json"; // files declared malformed on purpose: the planner leaves them out
const nameOf = (f) => f.slice(f.lastIndexOf("/") + 1);
export const PER_FILE_INPUTS = Object.freeze({
  // The edition is in the nearest Cargo.toml above a file (or its workspace's); rustfmt reads rustfmt.toml and
  // .rustfmt.toml above it and runs from the toolchain rust-toolchain.toml names; vendor/upstream-files.json says
  // which vendored files are another project's and are left as they are. Every .toml file covers the first three.
  "rustfmt": (f) => f.endsWith(".toml") || nameOf(f) === "rust-toolchain" || f === "vendor/upstream-files.json" || f === FIXTURES,
  // Whether a .js file is a module or a script is in the nearest package.json above it.
  "node-check": (f) => nameOf(f) === "package.json" || f === FIXTURES,
  "json-parse": (f) => f === FIXTURES,
  // The TOML parser (smol-toml) is loaded from the checker's install, which no file of the checker's own holds.
  "toml-parse": (f, { checkerLock: lock } = {}) => f === FIXTURES || f === lock,
  "yaml-parse": () => false,
});

// The lockfile that pins what the checker loads from its install: the nearest pnpm-lock.yaml above the checker's
// folder. null when the checker is not in the repository `root`: its install is then the machine's, and no file of
// the commit pins it.
export function checkerLock(tracked, root, dir = CHECKER_DIR) {
  const rel = checkerPlace(root, dir);
  if (rel === null) return null;
  const known = new Set(tracked);
  for (let d = rel; ; d = path.posix.dirname(d)) {
    const lock = d === "." ? "pnpm-lock.yaml" : `${d}/pnpm-lock.yaml`;
    if (known.has(lock)) return lock;
    if (d === ".") return null;
  }
}
const inputContext = (tracked, { root, checkerDir = CHECKER_DIR } = {}) => ({ checkerLock: checkerLock(tracked, root, checkerDir) });

// What a per-file rule reads: every file in the commit that one of its patterns takes, and the rule's inputs above.
// `["."]` for a rule with no inputs named here, for a pattern that is not `*.<extension>`, and when the commit has
// no file for it. `root` is the repository's folder: without it the checker's lockfile is not known and not read.
export function perFileReads(rule, patterns, tracked, { root, checkerDir } = {}) {
  const inputs = Object.hasOwn(PER_FILE_INPUTS, rule) ? PER_FILE_INPUTS[rule] : null;
  const extensions = (Array.isArray(patterns) ? patterns : []).map((p) => /^\*(\.[A-Za-z0-9]+)$/.exec(p)?.[1] ?? null);
  if (!inputs || extensions.includes(null)) return ["."];
  const checked = tracked.filter((f) => extensions.some((e) => nameOf(f).endsWith(e) && nameOf(f).length > e.length));
  if (!checked.length) return ["."];
  const context = inputContext(tracked, { root, checkerDir });
  return [...new Set([...checked, ...tracked.filter((f) => inputs(f, context))])].sort();
}

// An input that the rule also checks cannot be in the slot's key as another file: the gate takes it as one of the
// rule's own files, so a change to it ran the rule on that file alone. For json-parse that is the list of files
// declared malformed: a file taken off the list kept the pass it got while it was on it. The command is in the key
// too, so such an input's bytes go there, as a word the command does not read. `""` when the rule has none.
export function perFileKeyWord(rule, patterns, tracked, { root, checkerDir, read = (f) => fs.readFileSync(path.join(root, f)) } = {}) {
  const reads = perFileReads(rule, patterns, tracked, { root, checkerDir });
  if (reads.includes(".")) return "";
  const extensions = patterns.map((p) => p.slice(1));
  const context = inputContext(tracked, { root, checkerDir });
  const both = tracked.filter((f) => PER_FILE_INPUTS[rule](f, context) && extensions.some((e) => nameOf(f).endsWith(e))).sort();
  if (!both.length) return "";
  const h = crypto.createHash("sha256");
  for (const f of both) h.update(read(f));
  return `--inputs=${h.digest("hex").slice(0, 32)} `;
}

// ---- tsconfig.json: where a project can reach ----

// tsconfig.json is JSON with comments and trailing commas.
export function parseJsonc(text) {
  const src = String(text).replace(/^﻿/, "");
  let out = "";
  for (let i = 0; i < src.length;) {
    const c = src[i];
    if (c === '"') {
      const start = i;
      i += 1;
      while (i < src.length && src[i] !== '"') i += src[i] === "\\" ? 2 : 1;
      i += 1;
      out += src.slice(start, i);
    } else if (c === "/" && src[i + 1] === "/") {
      while (i < src.length && src[i] !== "\n") i += 1;
    } else if (c === "/" && src[i + 1] === "*") {
      const end = src.indexOf("*/", i + 2);
      i = end < 0 ? src.length : end + 2;
    } else if (c === ",") {
      let j = i + 1;
      for (;;) {
        while (j < src.length && /\s/.test(src[j])) j += 1;
        if (src[j] === "/" && src[j + 1] === "/") { while (j < src.length && src[j] !== "\n") j += 1; }
        else if (src[j] === "/" && src[j + 1] === "*") { const end = src.indexOf("*/", j + 2); j = end < 0 ? src.length : end + 2; }
        else break;
      }
      if (src[j] !== "}" && src[j] !== "]") out += c;
      i += 1;
    } else { out += c; i += 1; }
  }
  return JSON.parse(out);
}

const strings = (v) => (Array.isArray(v) ? v.filter((x) => typeof x === "string") : typeof v === "string" ? [v] : []);

// Every path a package's tsconfig.json, and each file it extends, can make the compiler look at: the configuration
// files themselves and the fixed start of each pattern. Paths are from the repository's root. `ok: false` when a
// file of the chain cannot be read as a tsconfig or a path cannot be placed, and the caller then reads `.`.
export function tsconfigReach(root, dir, { read = (f) => fs.readFileSync(path.join(root, f), "utf8"), exists = (f) => fs.existsSync(path.join(root, f)) } = {}) {
  const configs = [];
  const paths = [];
  const todo = [path.posix.join(dir, "tsconfig.json")];
  while (todo.length) {
    const file = path.posix.normalize(todo.pop());
    if (configs.includes(file)) continue;
    if (file.startsWith("../") || path.posix.isAbsolute(file)) return { ok: false, why: `${file} is outside the repository` };
    configs.push(file);
    let config;
    try { config = parseJsonc(read(file)); } catch (e) { return { ok: false, why: `${file}: ${e.message}` }; }
    if (!config || typeof config !== "object" || Array.isArray(config)) return { ok: false, why: `${file} is not an object` };
    const here = path.posix.dirname(file);
    const place = (p) => {
      if (p.includes("${")) return null; // a template variable: where it points is not in this file
      const fixed = p.split(/[*?]/)[0];
      const resolved = path.posix.normalize(path.posix.isAbsolute(fixed) ? fixed : path.posix.join(here, fixed));
      return path.posix.isAbsolute(resolved) || resolved.startsWith("../") || resolved === ".." ? null : resolved.replace(/\/$/, "") || ".";
    };
    for (const ext of strings(config.extends)) {
      if (!ext.startsWith(".") && !path.posix.isAbsolute(ext)) continue; // a package's tsconfig: installed, so in the setup's key
      const target = place(ext);
      if (target === null) return { ok: false, why: `${file} extends ${ext}` };
      const named = [target, `${target}.json`, `${target}/tsconfig.json`].find((f) => f.endsWith(".json") && exists(f));
      if (!named) return { ok: false, why: `${file} extends ${ext}, which is not a file here` };
      todo.push(named);
    }
    const options = config.compilerOptions && typeof config.compilerOptions === "object" ? config.compilerOptions : {};
    const listed = [
      ...strings(config.include), ...strings(config.files),
      ...(Array.isArray(config.references) ? config.references.flatMap((r) => strings(r?.path)) : []),
      ...strings(options.rootDirs), ...strings(options.typeRoots), ...strings(options.baseUrl), ...strings(options.rootDir),
    ];
    const base = typeof options.baseUrl === "string" ? options.baseUrl : ".";
    for (const targets of Object.values(options.paths && typeof options.paths === "object" ? options.paths : {})) {
      for (const t of strings(targets)) listed.push(path.posix.isAbsolute(t) ? t : path.posix.join(base, t));
    }
    for (const p of listed) {
      const placed = place(p);
      if (placed === null) return { ok: false, why: `${file} names ${p}, which is not a place in this repository` };
      paths.push(placed);
    }
  }
  return { ok: true, configs: configs.sort(), paths: [...new Set(paths)].sort() };
}

// ---- tsc:<package> ----

// The files of the install a package's type check stands on: the type checker and the types come from them.
const INSTALL_FILES = Object.freeze(["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", ".npmrc"]);
const installed = (f) => f.split("/").includes("node_modules");

// What `tsc:<package>` reads: the package's folder, the folders of the workspace packages it declares (and theirs,
// which the planner put in the row), and its install's files. `["."]` when that cannot be shown: the package is the
// repository's root, no lockfile is above it, or its tsconfig reaches a place outside those folders.
export function tscReads(row, { root, tracked, lockRoots, read, exists } = {}) {
  const dir = posix(row?.cwd ?? ".").replace(/\/$/, "") || ".";
  if (!Array.isArray(lockRoots)) return ["."];
  const folders = [...new Set([dir, ...(Array.isArray(row.tscWorkspace) ? row.tscWorkspace.map(posix) : [])])];
  if (folders.includes(".")) return ["."];
  const lockRoot = lockRoots.filter((r) => under(dir, r)).sort((a, b) => b.length - a.length)[0];
  if (lockRoot === undefined) return ["."];
  const reach = tsconfigReach(root, dir, { ...(read ? { read } : {}), ...(exists ? { exists } : {}) });
  const inside = (f) => installed(f) || folders.some((d) => under(f, d));
  if (!reach.ok || ![...reach.configs, ...reach.paths].every(inside)) return ["."];
  const known = new Set(tracked);
  const install = INSTALL_FILES.map((n) => (lockRoot === "." ? n : `${lockRoot}/${n}`)).filter((f) => known.has(f));
  return [...new Set([...folders, ...install])].sort();
}

// The files of `listed` (absolute, as `tsc --listFilesOnly` prints them) that are in the repository, are not
// installed, and are not under what the check says it reads. Links are followed first: a workspace package reached
// through node_modules is the folder it links to.
export function outsideReads(listed, reads, root, { realpath = (f) => fs.realpathSync(f) } = {}) {
  // A listed file may have disappeared. Resolve its nearest existing parent so
  // an alias of the repository (including /var on macOS) cannot hide that read.
  const real = (f) => {
    let dir = path.resolve(f);
    const tail = [];
    for (;;) {
      try { return path.join(realpath(dir), ...tail); } catch {
        const parent = path.dirname(dir);
        if (parent === dir) return path.resolve(f);
        tail.unshift(path.basename(dir));
        dir = parent;
      }
    }
  };
  const base = real(root);
  const out = new Set();
  for (const file of listed) {
    if (!file) continue;
    const rel = path.relative(base, real(path.resolve(root, file)));
    if (!rel || rel.startsWith("..") || path.isAbsolute(rel)) continue; // outside the repository: the machine's own
    const name = posix(rel);
    if (installed(name) || reads.some((r) => under(name, r))) continue;
    out.add(name);
  }
  return [...out].sort();
}

// ---- cargo-package-list:<crate> ----

// `cargo package -p <crate> --list --locked` loads the whole workspace before it lists one crate's files. It reads
// the workspace's manifest, every member's, every path dependency's and Cargo.lock, and it looks in every member's
// folder for that member's targets (src/lib.rs, src/bin/*, tests/* ...): it needs their names, never what is in
// them. Then it lists the crate's own folder, leaving out what the .gitignore files above it say, and the files the
// crate's manifest names outside its folder. So a row reads those files, and its command carries one word made from
// the names of every file in the workspace's crates (cargoLayoutWord, as `scan --inputs=<word>`): a file added to,
// taken from or renamed in any crate runs every row again, and an edit inside a file runs only the row of the crate
// that holds it.
const DEPENDENCY_TABLES = Object.freeze(["dependencies", "dev-dependencies", "build-dependencies"]);
const manifestAt = (dir) => (dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`);
const isTable = (v) => Boolean(v) && typeof v === "object" && !Array.isArray(v);
const tablesIn = (v) => (isTable(v) ? Object.values(v).filter(isTable) : []);
function dependencyPaths(manifest) {
  const holders = [manifest, ...tablesIn(manifest.target)];
  const specs = holders.flatMap((h) => DEPENDENCY_TABLES.flatMap((k) => tablesIn(h[k])));
  specs.push(...tablesIn(manifest.workspace?.dependencies), ...tablesIn(manifest.patch).flatMap(tablesIn), ...tablesIn(manifest.replace));
  return specs.map((spec) => spec.path).filter((p) => typeof p === "string");
}
// A path a manifest names, from the repository's root; null when it is not a place in the repository.
function placeFrom(dir, p) {
  const named = String(p).split("\\").join("/");
  if (path.posix.isAbsolute(named) || /^[A-Za-z]:/.test(named)) return null; // a fixed place on the machine
  const resolved = path.posix.normalize(path.posix.join(dir, named)).replace(/\/$/, "") || ".";
  return resolved === ".." || resolved.startsWith("../") ? null : resolved;
}
const rowDir = (row) => path.posix.normalize(String(row?.cwd ?? ".").split("\\").join("/")).replace(/\/$/, "") || ".";

// The Cargo workspace whose root manifest is in folder `ws`: every manifest cargo reads to load it, its crates by
// name, and `layout`, one word for the names of every file in its crates. null when that cannot be shown: no
// workspace manifest there, a manifest that cannot be read, a member pattern other than names with `*` for one
// folder, or a member or path dependency outside the repository.
export function cargoWorkspace(ws, tracked, { read, parse, isLink = () => false }) {
  const known = new Set(tracked);
  if (!known.has(manifestAt(ws))) return null;
  const parsed = new Map();
  const load = (file) => { if (!parsed.has(file)) parsed.set(file, parse(read(file))); return parsed.get(file); };
  try {
    const root = load(manifestAt(ws));
    if (!isTable(root.workspace)) return null; // cargo would look for the workspace in the folders above
    // A .cargo/config in the workspace's folder or above it that names crates by path (`paths`, `[patch]`) changes
    // the manifests cargo loads. Those are not followed here, so nothing is said about such a workspace.
    // A tracked `.cargo` or `.cargo/config*` that is a link (git mode 120000) leads cargo to a file that is not
    // where the commit says: nothing is said about such a workspace either.
    for (let d = ws; ; d = path.posix.dirname(d)) {
      const at = (f) => (d === "." ? f : `${d}/${f}`);
      if ([".cargo", ".cargo/config.toml", ".cargo/config"].some((f) => known.has(at(f)) && isLink(at(f)))) return null;
      for (const name of ["config.toml", "config"]) {
        const file = at(`.cargo/${name}`);
        if (known.has(file) && ["paths", "patch"].some((key) => load(file)[key] !== undefined)) return null;
      }
      if (d === ".") break;
    }
    const members = strings(root.workspace.members);
    if (members.some((m) => /[?[\]{}!]|\*\*/.test(m))) return null;
    const places = members.map((m) => placeFrom(ws, m));
    if (places.includes(null)) return null;
    const excluded = strings(root.workspace.exclude).map((e) => placeFrom(ws, e)).filter((e) => e !== null);
    const shapes = places.map((p) => p.split("*").map((s) => s.replace(/[.+^$()|\\]/g, "\\$&")).join("[^/]+"));
    const memberDir = (d) => shapes.some((s) => new RegExp(`^${s}$`).test(d)) && !excluded.some((e) => under(d, e));
    const files = new Set([manifestAt(ws), ...tracked.filter((f) => path.posix.basename(f) === "Cargo.toml" && memberDir(path.posix.dirname(f)))]);
    const todo = [...files];
    while (todo.length) {
      const file = todo.pop();
      for (const p of dependencyPaths(load(file))) {
        const target = placeFrom(path.posix.dirname(file), p);
        if (target === null) return null;
        const manifest = manifestAt(target);
        if (known.has(manifest) && !files.has(manifest)) { files.add(manifest); todo.push(manifest); }
      }
    }
    const crates = new Map();
    for (const file of files) {
      const name = load(file).package?.name;
      if (typeof name !== "string") continue;
      crates.set(name, crates.has(name) ? null : { dir: path.posix.dirname(file), manifest: load(file) }); // two crates of one name: not known
    }
    // Every file in a folder a member pattern matches, with a manifest or not, and in each crate cargo loads.
    const crateDirs = [...crates.values()].filter(Boolean).map((c) => c.dir);
    const inCrates = (f) => places.includes(".") || shapes.some((s) => new RegExp(`^${s}(/|$)`).test(f)) || crateDirs.some((d) => under(f, d));
    const layout = crypto.createHash("sha256").update(tracked.filter(inCrates).sort().join("\0")).digest("hex").slice(0, 32);
    return { dir: ws, root, manifests: [...files].sort(), crates, layout };
  } catch { return null; }
}

// What `cargo-package-list:<crate>` reads. `["."]` when it cannot be shown: the row names no single crate, the
// workspace cannot be read (cargoWorkspace), the crate is not in it or is the repository's root, a file of the
// crate is a link, or its manifest names a file outside the repository or a pattern that climbs out of its folder.
export function cargoPackageReads(row, { tracked, workspace, isLink }) {
  const args = Array.isArray(row?.args) ? row.args : [];
  const named = args.flatMap((a, i) => (a === "-p" || a === "--package" ? [args[i + 1]] : []));
  const ws = workspace(rowDir(row));
  const crate = named.length === 1 && ws ? ws.crates.get(named[0]) : null;
  if (!crate || crate.dir === ".") return ["."];
  const pkg = isTable(crate.manifest.package) ? crate.manifest.package : {};
  const targets = ["bin", "example", "test", "bench"].flatMap((k) => (Array.isArray(crate.manifest[k]) ? crate.manifest[k] : [])).concat([crate.manifest.lib]);
  const files = [pkg.readme, pkg["license-file"], pkg.build, ...targets.map((t) => t?.path)].filter((p) => typeof p === "string").map((p) => placeFrom(crate.dir, p));
  for (const key of ["readme", "license-file"]) {
    if (pkg[key]?.workspace === true && typeof ws.root.workspace.package?.[key] === "string") files.push(placeFrom(ws.dir, ws.root.workspace.package[key]));
  }
  if (files.includes(null) || [...strings(pkg.include), ...strings(pkg.exclude)].some((p) => String(p).split(/[\\/]/).includes(".."))) return ["."];
  if (tracked.some((f) => under(f, crate.dir) && isLink(f))) return ["."];
  const known = new Set(tracked);
  const above = [];
  const climb = (from, visit) => { for (let d = from; ; d = path.posix.dirname(d)) { visit((name) => (d === "." ? name : `${d}/${name}`)); if (d === ".") break; } };
  // .gitignore files above the crate decide what its folder lists; cargo and rustup look for their settings from
  // the folder the row runs in.
  climb(path.posix.dirname(crate.dir), (at) => { if (known.has(at(".gitignore"))) above.push(at(".gitignore")); });
  climb(ws.dir, (at) => {
    above.push(...["rust-toolchain.toml", "rust-toolchain"].map(at).filter((f) => known.has(f)));
    if (tracked.some((f) => f.startsWith(`${at(".cargo")}/`))) above.push(at(".cargo"));
  });
  const lock = ws.dir === "." ? "Cargo.lock" : `${ws.dir}/Cargo.lock`;
  const outside = [...ws.manifests, ...(known.has(lock) ? [lock] : []), ...above, ...files].filter((f) => !under(f, crate.dir));
  return [...new Set([crate.dir, ...outside])].sort();
}

// The word a narrowed row's command carries for the names of the files in the workspace's crates; "" for a row
// that reads the repository, whose key already holds them.
export function cargoLayoutWord(row, reads, workspace) {
  return reads.includes(".") ? "" : `--inputs=${workspace(rowDir(row)).layout} `;
}
