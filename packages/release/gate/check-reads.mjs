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
export function checkerIdentity(dir = CHECKER_DIR) {
  const h = crypto.createHash("sha256");
  for (const f of checkerFiles(dir)) { h.update(f); h.update("\0"); h.update(fs.readFileSync(path.join(dir, f))); h.update("\0"); }
  return h.digest("hex").slice(0, 32);
}

// The gate runs each fingerprint and puts what it prints in every check's key (RustRight config.go `context`).
// The type checker and the formatter's toolchain are in files a check reads (the lockfile, rust-toolchain.toml);
// these two are on the machine and in no file of the commit.
export const TOOL_FINGERPRINTS = Object.freeze(["node --version", "pnpm --version"]);
export const checkerFingerprint = (dir = CHECKER_DIR) => `echo right-release-checker-${checkerIdentity(dir)}`;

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
  if (typeof root !== "string") return null;
  // Where a folder really is, also when its last parts are not on disk.
  const real = (p) => { const abs = path.resolve(p); try { return fs.realpathSync(abs); } catch { const up = path.dirname(abs); return up === abs ? abs : path.join(real(up), path.basename(abs)); } };
  const rel = posix(path.relative(real(root), real(dir)));
  if (rel === ".." || rel.startsWith("../") || path.isAbsolute(rel)) return null;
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
  return `RK_CHECK_INPUTS=${h.digest("hex").slice(0, 32)} `;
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
  const real = (f) => { try { return realpath(f); } catch { return path.resolve(f); } };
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
