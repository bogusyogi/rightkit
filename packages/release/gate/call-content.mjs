// What a Cargo call reads, as a digest taken from the selected commit's content (never the checkout's working tree).
// Used by run-calls.mjs callKey so that a pass is tied to the content of the crates a call names, not to the exact commit.
//
// A call's inputs:
//   - each crate it names with `-p` (the directory's tree id) and every workspace crate those depend on by path, followed to the end;
//   - any other path a manifest points at (`[lib] path`, `[patch]`, `build` scripts' siblings) that lies outside the crate's own directory;
//   - the workspace's root Cargo.toml and Cargo.lock, rust-toolchain files and `.cargo/config*` on the way up from the call's directory,
//     clippy.toml files on the way up from each crate, and ci/gate.config.json;
//   - a call that names no crate, names the whole workspace, or whose inputs cannot all be read: the tree id of the whole snapshot ("."),
//     which is every file there is. Never a narrower guess.
// Two commits whose inputs are byte-identical give the same digest; any change to one of them gives another.
//
// Dependency information: the manifests themselves, read from the same commit (every `path = "..."` in a crate's Cargo.toml, and the
// `[workspace.dependencies]` paths of the root manifest for members that inherit a dependency with `workspace = true`), joined with the
// `dependencies[].path` entries of an optional `cargo metadata --no-deps` document the caller already holds (`metadata`). No Cargo call is made here.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawn } from "../background-process.mjs";

const sha256 = (text) => crypto.createHash("sha256").update(text).digest("hex");
const posix = path.posix;
const RESERVED = new Set([".git", "target", "node_modules", ".right-release"]);

export const GATE_CONFIG_FILE = "ci/gate.config.json";
const CARGO_CONFIG_FILES = [".cargo/config", ".cargo/config.toml", "rust-toolchain", "rust-toolchain.toml"];
const CLIPPY_FILES = ["clippy.toml", ".clippy.toml"];

/** `a/b/c` -> ["a/b/c", "a/b", "a", "."]; "." -> ["."]. */
export const ancestorsOf = (dir) => { const out = []; let d = dir; while (d && d !== ".") { out.push(d); d = posix.dirname(d); } out.push("."); return out; };
const join = (dir, rel) => (dir === "." ? rel : `${dir}/${rel}`);
const normalize = (p) => { const n = posix.normalize(String(p).replace(/\\/g, "/")); return n.length > 1 ? n.replace(/\/$/, "") : n; };
const outside = (n) => n === ".." || n.startsWith("../") || n.startsWith("/") || /^[A-Za-z]:/.test(n);

/** The crates a call's argument list names with `-p`, up to `--`; `wide` when it selects by anything else (`--workspace`, `--all`, `--exclude`, `--manifest-path`, `--package=`). */
export function namedCrates(args) {
  const names = []; let wide = false;
  for (let i = 0; i < args.length; i += 1) {
    const a = args[i];
    if (a === "--") break;
    if (a === "-p") { if (typeof args[i + 1] === "string") names.push(args[i + 1]); else wide = true; i += 1; continue; }
    if (a === "--workspace" || a === "--all" || a === "--exclude" || a === "--manifest-path" || a === "--package" || a.startsWith("--package=") || a.startsWith("--manifest-path=") || a.startsWith("--exclude=") || (a.startsWith("-p") && a.length > 2)) wide = true;
  }
  return { names: [...new Set(names)], wide };
}

// ---- sources: where the commit's content is read ---------------------------------------------------------------------------

/** Runs `git --git-dir=<gitDir> <args>` with `input` on stdin, without blocking; resolves to the stdout Buffer. */
export function runGit(gitDir, args, input = "") {
  return new Promise((resolve, reject) => {
    const child = spawn("git", [`--git-dir=${gitDir}`, ...args], { stdio: ["pipe", "pipe", "pipe"], env: { ...process.env, GIT_TERMINAL_PROMPT: "0", GIT_OPTIONAL_LOCKS: "0" } });
    const out = []; const err = [];
    child.stdout.on("data", (c) => out.push(c)); child.stderr.on("data", (c) => err.push(c));
    child.on("error", reject);
    child.on("close", (code) => (code === 0 ? resolve(Buffer.concat(out)) : reject(new Error(`git ${args[0]} ${args[1] ?? ""} exited ${code}: ${Buffer.concat(err).toString("utf8").slice(0, 400)}`))));
    child.stdin.on("error", () => {});
    child.stdin.end(input);
  });
}

const specOf = (commit, p) => (p === "." ? `${commit}^{tree}` : `${commit}:${p}`);
const checkPaths = (paths) => { for (const p of paths) if (/[\n\0]/.test(p)) throw new Error(`a path with a line break cannot be read from git objects: ${JSON.stringify(p)}`); };

/**
 * The commit's objects through `git cat-file` (one process per batch, never the checkout). `oids(paths)`: Map path -> object id of the blob or tree at
 * that path of the commit ("." is the root tree), null when the path is absent. `texts(paths)`: Map path -> the blob's text, null when absent or not a blob.
 * `gitDir`: the repository's git directory (the common dir of the checkout the snapshot was taken from). `run` is replaceable for tests.
 */
export function gitSource({ gitDir, commit, run = runGit }) {
  if (typeof gitDir !== "string" || !gitDir) throw new TypeError("gitSource: gitDir is required");
  if (!/^[0-9a-f]{40,64}$/.test(String(commit))) throw new TypeError("gitSource: commit must be a full object id");
  return {
    kind: "git",
    async oids(paths) {
      const out = new Map(); if (!paths.length) return out;
      checkPaths(paths);
      const lines = (await run(gitDir, ["cat-file", "--batch-check"], `${paths.map((p) => specOf(commit, p)).join("\n")}\n`)).toString("utf8").split("\n");
      paths.forEach((p, i) => {
        const line = lines[i] ?? "";
        if (/ missing$/.test(line)) { out.set(p, null); return; }
        const m = /^([0-9a-f]{40,64}) (blob|tree|commit|tag) \d+$/.exec(line);
        if (!m) throw new Error(`git cat-file answered ${JSON.stringify(line)} for ${p}`);
        out.set(p, m[1]);
      });
      return out;
    },
    async texts(paths) {
      const out = new Map(); if (!paths.length) return out;
      checkPaths(paths);
      const buf = await run(gitDir, ["cat-file", "--batch"], `${paths.map((p) => specOf(commit, p)).join("\n")}\n`);
      let at = 0;
      for (const p of paths) {
        const eol = buf.indexOf(0x0a, at);
        if (eol < 0) throw new Error(`git cat-file ended before ${p}`);
        const header = buf.subarray(at, eol).toString("utf8"); at = eol + 1;
        if (/ missing$/.test(header)) { out.set(p, null); continue; }
        const m = /^([0-9a-f]{40,64}) (\w+) (\d+)$/.exec(header);
        if (!m) throw new Error(`git cat-file answered ${JSON.stringify(header)} for ${p}`);
        const size = Number(m[3]);
        if (m[2] === "blob") out.set(p, buf.subarray(at, at + size).toString("utf8")); else out.set(p, null);
        at += size + 1;
      }
      return out;
    },
  };
}

/**
 * The snapshot directory read as the commit's content, for a caller that has no git directory to hand: a verified snapshot holds exactly the commit's files
 * (snapshot.mjs snapshotProblem). The ids are content digests of the same shape for a file, a link and a tree (names and children), not git ids; the
 * executable bit is not part of them. `.git`, `target`, `node_modules` and `.right-release` are not content.
 */
export function dirSource({ root, fsApi = fs }) {
  const memo = new Map();
  const digestOf = (rel) => {
    if (memo.has(rel)) return memo.get(rel);
    const abs = rel === "." ? root : path.join(root, ...rel.split("/"));
    let st; try { st = fsApi.lstatSync(abs); } catch { memo.set(rel, null); return null; }
    let d;
    if (st.isSymbolicLink()) d = `l:${sha256(String(fsApi.readlinkSync(abs)))}`;
    else if (st.isDirectory()) {
      const parts = [];
      for (const name of fsApi.readdirSync(abs).sort()) { if (RESERVED.has(name)) continue; const c = digestOf(join(rel, name)); if (c !== null) parts.push(`${name}\0${c}`); }
      d = `t:${sha256(parts.join("\n"))}`;
    } else d = `b:${sha256(fsApi.readFileSync(abs))}`;
    memo.set(rel, d); return d;
  };
  return {
    kind: "dir",
    async oids(paths) { return new Map(paths.map((p) => [p, digestOf(p)])); },
    async texts(paths) { return new Map(paths.map((p) => { try { const abs = path.join(root, ...p.split("/")); return [p, fsApi.statSync(abs).isFile() ? fsApi.readFileSync(abs, "utf8") : null]; } catch { return [p, null]; } })); },
  };
}

// ---- reading manifests ---------------------------------------------------------------------------------------------------

const PATH_VALUE = /\bpath\s*=\s*(?:"([^"\n]*)"|'([^'\n]*)')/g;
/** Every `path = "..."` string of a manifest, in any section. More than the path dependencies on purpose: an input never goes unseen. */
export const pathsIn = (text) => [...String(text).matchAll(PATH_VALUE)].map((m) => m[1] ?? m[2]).filter((p) => p !== "");

/** Sections of a TOML text: [{ header, body }]; the text before the first header has header "". */
function sectionsOf(text) {
  const out = []; let cur = { header: "", body: [] };
  for (const line of String(text).split(/\r?\n/)) {
    const h = /^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*(?:#.*)?$/.exec(line);
    if (h) { out.push(cur); cur = { header: h[1], body: [] }; } else cur.body.push(line);
  }
  out.push(cur);
  return out.map((s) => ({ header: s.header, body: s.body.join("\n") }));
}

/** name -> path of the root manifest's `[workspace.dependencies]` entries that have a path. */
function workspacePaths(rootText) {
  const out = new Map();
  for (const s of sectionsOf(rootText)) {
    if (s.header === "workspace.dependencies") {
      for (const line of s.body.split("\n")) { const m = /^\s*([A-Za-z0-9_-]+)\s*=\s*\{[^}]*\bpath\s*=\s*["']([^"']+)["']/.exec(line); if (m) out.set(m[1], m[2]); }
    } else { const m = /^workspace\.dependencies\.([A-Za-z0-9_-]+)$/.exec(s.header); if (m) { const p = pathsIn(s.body)[0]; if (p) out.set(m[1], p); } }
  }
  return out;
}
/** The dependency names a member manifest inherits with `workspace = true` (in any dependency table; over-approximated by name). */
function inheritedNames(text) {
  const names = new Set();
  for (const s of sectionsOf(text)) {
    const table = /(?:^|\.)(?:dependencies|dev-dependencies|build-dependencies)(?:\.([A-Za-z0-9_-]+))?$/.exec(s.header);
    if (!table) continue;
    if (table[1]) { if (/\bworkspace\s*=\s*true\b/.test(s.body)) names.add(table[1]); continue; }
    for (const line of s.body.split("\n")) { const m = /^\s*([A-Za-z0-9_-]+)\s*(?:\.workspace\s*=\s*true|=\s*\{[^}]*\bworkspace\s*=\s*true)/.exec(line); if (m) names.add(m[1]); }
  }
  return names;
}
/** The `path` values under `[patch.*]` and `[replace]` of a manifest: they change what any member builds. */
function patchPaths(text) {
  const out = [];
  for (const s of sectionsOf(text)) if (/^(patch\b|replace\b)/.test(s.header)) out.push(...pathsIn(s.body));
  return out;
}

const fwd = (p) => { let s = String(p).replace(/\\/g, "/"); if (s.startsWith("//?/")) s = s.slice(4); return s.length > 1 ? s.replace(/\/$/, "") : s; };
/** The snapshot-relative form of an absolute path of a `cargo metadata` document, or null when it is not under the workspace root. */
function relativeTo(root, abs) {
  const a = fwd(abs); const r = fwd(root);
  const ci = /^[A-Za-z]:\//.test(r);
  const A = ci ? a.toLowerCase() : a; const R = ci ? r.toLowerCase() : r;
  if (A === R) return ".";
  return A.startsWith(`${R}/`) ? a.slice(r.length + 1) : null;
}
/** name -> { dir, deps: [dir...], escapes } from a `cargo metadata --no-deps` document. */
function readMetadata(metadata) {
  const out = new Map();
  if (!metadata || !Array.isArray(metadata.packages) || typeof metadata.workspace_root !== "string") return out;
  for (const pkg of metadata.packages) {
    if (typeof pkg?.name !== "string" || typeof pkg.manifest_path !== "string") continue;
    const dir = relativeTo(metadata.workspace_root, posix.dirname(fwd(pkg.manifest_path)));
    if (dir === null) continue;
    const deps = []; let escapes = false;
    for (const d of pkg.dependencies ?? []) { if (typeof d?.path !== "string") continue; const r = relativeTo(metadata.workspace_root, d.path); if (r === null) escapes = true; else deps.push(r); }
    out.set(pkg.name, { dir, deps, escapes });
  }
  return out;
}

// ---- the index -----------------------------------------------------------------------------------------------------------

/**
 * Reads, once, everything the calls of a run need from the commit, and returns `{ contentOf(call), inputsOf(call) }`:
 *   contentOf(call): a 64-hex digest of what `call` reads (see the head of this file); synchronous, and total: a crate or directory it does not know,
 *     or an input outside the snapshot, gives the digest of the whole snapshot tree.
 *   inputsOf(call): { kind: "closure" | "workspace", inputs: [[path, id]...], why? } the same information in the open (tests, `--explain`).
 * `calls`: the planned calls ({ args, cwd?, consumer? }). `source`: gitSource or dirSource. `metadata`: optional parsed `cargo metadata --no-deps`.
 */
export async function contentIndex({ source, calls, metadata = null }) {
  const meta = readMetadata(metadata);
  const metaByDir = new Map([...meta.values()].map((m) => [m.dir, m]));
  const texts = new Map();
  const textsOf = async (paths) => {
    const need = [...new Set(paths)].filter((p) => !texts.has(p));
    if (need.length) for (const [p, t] of await source.texts(need)) texts.set(p, t);
    return paths.map((p) => texts.get(p));
  };
  const rootText = (await textsOf(["Cargo.toml"]))[0];
  const wsPaths = rootText === null ? new Map() : workspacePaths(rootText);
  const globalSeeds = rootText === null ? [] : patchPaths(rootText).map((p) => normalize(p));

  // The closure of a set of seed directories: [{ dirs, extras, why }]. `why` is set when something could not be bounded.
  const closureOf = async (seeds) => {
    const dirs = new Set(); const extras = new Set(); let why = null;
    let frontier = [...new Set(seeds)];
    for (const s of frontier) if (outside(s)) why = `${s} is outside the workspace`;
    frontier = frontier.filter((s) => !outside(s));
    while (frontier.length) {
      const fresh = frontier.filter((d) => !dirs.has(d)); fresh.forEach((d) => dirs.add(d));
      const manifests = await textsOf(fresh.map((d) => join(d, "Cargo.toml")));
      const candidates = [];
      fresh.forEach((d, i) => {
        const text = manifests[i];
        if (text === null) { why ??= `${join(d, "Cargo.toml")} is absent from the commit`; return; }
        const resolved = pathsIn(text).map((p) => ({ p, r: normalize(posix.join(d, p)) }));
        // A dependency inherited with `workspace = true` has the path the root manifest gives it, relative to the root.
        for (const n of inheritedNames(text)) if (wsPaths.has(n)) resolved.push({ p: wsPaths.get(n), r: normalize(wsPaths.get(n)) });
        const m = metaByDir.get(d);
        if (m) { if (m.escapes) why ??= `a dependency of ${d} is a path outside the workspace`; for (const x of m.deps) resolved.push({ p: x, r: normalize(x) }); }
        for (const { p, r } of resolved) {
          if (outside(r)) { why ??= `${d}/Cargo.toml names ${p}, outside the workspace`; continue; }
          if (d === "." || r === d || r.startsWith(`${d}/`)) continue; // inside the directory already read whole
          candidates.push(r);
        }
      });
      const uniq = [...new Set(candidates)];
      const found = await textsOf(uniq.map((c) => join(c, "Cargo.toml")));
      frontier = [];
      uniq.forEach((c, i) => { if (found[i] !== null) frontier.push(c); else extras.add(c); });
    }
    return { dirs, extras, why };
  };

  const globalClosure = await closureOf(globalSeeds);
  const crateNames = new Set(); const consumerDirs = new Set();
  for (const call of calls) { if (call.consumer) consumerDirs.add(normalize(call.cwd ?? ".")); else for (const n of namedCrates(call.args).names) crateNames.add(n); }

  const crateEntries = new Map(); // name -> { dirs:Set, extras:Set, files:Set, why }
  for (const name of crateNames) {
    const dir = meta.get(name)?.dir ?? `crates/${name}`;
    const c = await closureOf([dir, ...globalSeeds]);
    const files = new Set(); for (const d of c.dirs) for (const f of CLIPPY_FILES) for (const a of ancestorsOf(d)) files.add(join(a, f));
    const why = c.why ?? globalClosure.why ?? null;
    crateEntries.set(name, { dirs: c.dirs, extras: c.extras, files, why });
  }
  const consumerEntries = new Map();
  for (const dir of consumerDirs) {
    const c = await closureOf([dir, ...globalSeeds]);
    const files = new Set(); for (const d of c.dirs) for (const f of CLIPPY_FILES) for (const a of ancestorsOf(d)) files.add(join(a, f));
    consumerEntries.set(dir, { dirs: c.dirs, extras: c.extras, files, why: c.why ?? globalClosure.why ?? null });
  }

  // What every call reads from the workspace's top: its manifest, lock (not a consumer's: it has its own, in its directory), toolchain, config.
  const topFiles = (cwd, consumer) => { const f = new Set(["Cargo.toml", GATE_CONFIG_FILE]); if (!consumer) f.add("Cargo.lock"); for (const a of ancestorsOf(cwd)) for (const n of CARGO_CONFIG_FILES) f.add(join(a, n)); return f; };

  // What each call is made of, before any id is read: a closure of known entries, or the whole snapshot (and why).
  const shapeOf = (call) => {
    if (call.consumer) {
      const dir = normalize(call.cwd ?? ".");
      const e = consumerEntries.get(dir);
      if (!e) return { why: `consumer ${dir} was not planned with the index` };
      return e.why ? { why: e.why } : { entries: [e], cwd: dir, consumer: true };
    }
    const { names, wide } = namedCrates(call.args);
    if (wide || !names.length) return { why: wide ? "the call selects crates by a flag other than -p" : "the call names no crate" };
    if (normalize(call.cwd ?? ".") !== ".") return { why: "a call with a crate list runs outside the workspace root" };
    const entries = [];
    for (const n of names) { const e = crateEntries.get(n); if (!e) return { why: `crate ${n} was not planned with the index` }; if (e.why) return { why: e.why }; entries.push(e); }
    return { entries, cwd: ".", consumer: false };
  };

  // One read of every id wanted. The whole-snapshot id is read only when some planned call needs it (a directory digest of 14,000 files is not free).
  const want = new Set();
  const planned = calls.map(shapeOf);
  if (planned.some((s) => s.why)) want.add(".");
  for (const e of [...crateEntries.values(), ...consumerEntries.values()]) { e.dirs.forEach((p) => want.add(p)); e.extras.forEach((p) => want.add(p)); e.files.forEach((p) => want.add(p)); }
  for (const f of topFiles(".", false)) want.add(f);
  for (const dir of consumerDirs) for (const f of topFiles(dir, true)) want.add(f);
  const ids = await source.oids([...want]);
  const idOf = (p) => { if (!ids.has(p)) throw new Error(`content index: ${p} was not read`); return ids.get(p); };
  const rootId = want.has(".") ? idOf(".") : null;
  if (want.has(".") && rootId === null) throw new Error("content index: the commit has no root tree");

  const byPath = (a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0);
  const inputsOf = (call) => {
    const s = shapeOf(call);
    if (s.why) return { kind: "workspace", why: s.why, inputs: [[".", idOf(".")]] };
    const set = new Map();
    for (const e of s.entries) for (const p of [...e.dirs, ...e.extras, ...e.files]) set.set(p, idOf(p));
    for (const f of topFiles(s.cwd, s.consumer)) set.set(f, idOf(f));
    return { kind: "closure", inputs: [...set].sort(byPath) };
  };
  return { inputsOf, contentOf: (call) => { const i = inputsOf(call); return sha256(JSON.stringify({ kind: i.kind, inputs: i.inputs })); }, rootId };
}
