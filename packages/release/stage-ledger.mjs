import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { SOURCE_IDENTITY_FILE } from "./snapshot-identity.mjs";

export const LEDGER_RESERVED_SEGMENTS = Object.freeze(["target", ".right-release", ".git", "node_modules"]);
export const NULL_DEVICE = process.platform === "win32" ? "NUL" : "/dev/null";

const fold = (platform = process.platform) => (platform === "darwin" || platform === "win32" ? (s) => s.toLowerCase() : (s) => s);

export const entryKey = (e) => `${e.path}\0${e.type}\0${e.size}\0${e.sha256}\0${e.execBit ? 1 : 0}`;

function gitEnv(env = process.env) {
  const clean = Object.fromEntries(Object.entries(env).filter(([k]) => !/^GIT_/i.test(k)));
  return { ...clean, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: NULL_DEVICE, GIT_OPTIONAL_LOCKS: "0", GIT_TERMINAL_PROMPT: "0" };
}

export function neutralIgnored({ dir, paths, run = spawnSync, env = process.env }) {
  if (!paths.length) return new Set();
  const bare = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ignore-oracle-"));
  try {
    const made = run("git", ["init", "--bare", "-q", "--template=", bare], { encoding: "utf8", env: gitEnv(env), windowsHide: true });
    if (made.error || made.status !== 0) throw new Error(`cannot create the empty git directory for the ignore check: ${made.error?.message ?? String(made.stderr).trim()}`);
    const r = run("git", [`--git-dir=${bare}`, `--work-tree=${dir}`, "-c", `core.excludesFile=${NULL_DEVICE}`, "check-ignore", "--no-index", "-z", "--stdin"], {
      cwd: dir, input: `${paths.join("\0")}\0`, encoding: "utf8", env: gitEnv(env), windowsHide: true, maxBuffer: 1 << 28,
    });
    if (r.error || (r.status !== 0 && r.status !== 1)) throw new Error(`git check-ignore failed (${r.error?.message ?? `exit ${r.status}: ${String(r.stderr).trim()}`})`);
    return new Set(String(r.stdout ?? "").split("\0").filter(Boolean));
  } finally { fs.rmSync(bare, { recursive: true, force: true }); }
}

// Whether a repository path lies in a walk scope ({ exact, roots }), folded as walkSnapshot folds it.
export function inWalkScope(scope, rel, platform = process.platform) {
  const f = fold(platform); const key = f(rel);
  return [...(scope?.exact ?? [])].some((p) => f(p) === key) || [...(scope?.roots ?? [])].some((p) => { const r = f(p); return key === r || key.startsWith(`${r}/`); });
}

// `scope` ({ exact, roots }, repository paths): walk only these files and the subtrees under these roots, applying every rule below to what is
// walked; the caller keeps its prior ledger for everything else. It is used only when the resident watcher proves nothing else changed.
export function walkSnapshot({ dir, tracked, dependencyRoots = new Set(), run = spawnSync, env = process.env, platform = process.platform, scope = null }) {
  const f = fold(platform);
  const scopeExact = scope ? new Set([...(scope.exact ?? [])].map((p) => f(p))) : null;
  const scopeRoots = scope ? [...(scope.roots ?? [])].map((p) => f(p)) : null;
  const inScope = (key) => !scope || scopeExact.has(key) || scopeRoots.some((r) => key === r || key.startsWith(`${r}/`));
  const towardScope = (key) => !scope || inScope(key) || [...scopeExact, ...scopeRoots].some((p) => p.startsWith(`${key}/`));
  const trackedFolded = new Set([...tracked].map(f));
  const trackedDirs = new Set();
  for (const p of tracked) { const parts = f(p).split("/"); for (let i = 1; i < parts.length; i++) trackedDirs.add(parts.slice(0, i).join("/")); }
  const deps = new Set([...dependencyRoots].map(f));
  const candidates = []; const problems = []; const emptyDirs = [];
  const reserved = (rel) => rel.split("/").find((seg) => LEDGER_RESERVED_SEGMENTS.includes(f(seg)));
  const walk = (abs, rel) => {
    let names;
    try { names = fs.readdirSync(abs, { withFileTypes: true }); } catch (e) { problems.push(`${rel || "."} cannot be read: ${e.message}`); return; }
    names.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    let any = false;
    for (const d of names) {
      const r = rel ? `${rel}/${d.name}` : d.name;
      const key = f(r);
      const p = path.join(abs, d.name);
      if (deps.has(key)) continue;
      any = true;
      if (!towardScope(key)) continue;
      if (key === ".git" && rel === "") {
        let inner = [];
        try { inner = fs.readdirSync(p); } catch {  }
        if (inner.length !== 1 || inner[0] !== "config") problems.push(`${r} holds more than the gate's config-only file (.git is reserved)`);
        continue;
      }
      let st;
      try { st = fs.lstatSync(p); } catch (e) { problems.push(`${r} cannot be read: ${e.message}`); continue; }
      if (st.isSymbolicLink()) { if (!trackedFolded.has(key)) problems.push(`${r} is a link the commit does not have (a stage output is never a link)`); continue; }
      if (st.isDirectory()) {
        if (trackedDirs.has(key)) { walk(p, r); continue; }
        const bad = reserved(r);
        if (bad) { problems.push(`${r} is under the reserved path segment ${JSON.stringify(bad)} (a stage output is never written there)`); continue; }
        const before = candidates.length + problems.length + emptyDirs.length;
        walk(p, r);
        // An ancestor walked only to reach the scope holds things outside it: it is not empty.
        if (candidates.length + problems.length + emptyDirs.length === before && inScope(key)) emptyDirs.push(r);
        continue;
      }
      if (!inScope(key)) continue;
      if (!st.isFile()) { problems.push(`${r} is neither a regular file nor a directory`); continue; }
      if (trackedFolded.has(key)) continue;
      const bad = reserved(r);
      if (bad) { problems.push(`${r} is under the reserved path segment ${JSON.stringify(bad)} (a stage output is never written there)`); continue; }
      if (st.nlink > 1) { problems.push(`${r} has ${st.nlink} hard links (a stage output has exactly one)`); continue; }
      if (rel === "" && key === f(SOURCE_IDENTITY_FILE)) continue;
      candidates.push({ rel: r, abs: p, size: st.size, execBit: platform !== "win32" && (st.mode & 0o111) !== 0 });
    }
    return any;
  };
  walk(dir, "");
  let ignored;
  try { ignored = neutralIgnored({ dir, paths: [...candidates.map((c) => c.rel), ...emptyDirs], run, env }); }
  catch (e) { return { entries: [], problems: [...problems, `the ignore rules of the commit could not be evaluated: ${e.message}`] }; }
  const ignoredFolded = new Set([...ignored].map(f));
  for (const d of emptyDirs) if (!ignoredFolded.has(f(d))) problems.push(`${d} is an empty directory the commit does not have and the commit's own ignore rules do not ignore (an empty directory is admitted only when they do)`);
  const entries = [];
  for (const c of candidates) {
    if (!ignoredFolded.has(f(c.rel))) { problems.push(`${c.rel} is not ignored by the commit's own ignore rules (the checkout's info/exclude and global excludes never count); if the release config declares it (updater.artifacts[].file, installer.artifacts[].file, notarize.file, artifacts[] or a postSign output), add ${c.rel} to the commit's .gitignore`); continue; }
    let bytes;
    try { bytes = fs.readFileSync(c.abs); } catch (e) { problems.push(`${c.rel} cannot be read: ${e.message}`); continue; }
    entries.push({ path: c.rel, type: "file", size: bytes.length, sha256: crypto.createHash("sha256").update(bytes).digest("hex"), execBit: c.execBit });
  }
  entries.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return { entries, problems };
}

export const TAURI_GEN_SCHEMA = /(?:^|\/)gen\/schemas\/[^/]+\.json$/;

export function diffEntries(before, after) {
  const b = new Map(before.map((e) => [e.path, e])); const a = new Map(after.map((e) => [e.path, e]));
  return {
    added: [...a.keys()].filter((p) => !b.has(p)),
    changed: [...a.keys()].filter((p) => b.has(p) && entryKey(b.get(p)) !== entryKey(a.get(p))),
    removed: [...b.keys()].filter((p) => !a.has(p)),
  };
}

export const sameEntries = (x, y) => { const d = diffEntries(x, y); return !d.added.length && !d.changed.length && !d.removed.length; };

export function attributionProblems({ before, after, reported, receipt, removable = [] }) {
  const d = diffEntries(before, after);
  const allowed = new Set([...reported, ...(receipt ? [receipt] : [])]);
  const removableSet = new Set(removable);
  const problems = [];
  for (const p of [...d.added, ...d.changed]) if (!allowed.has(p) && !TAURI_GEN_SCHEMA.test(p)) problems.push(`${p} was written by the staging step but it did not report it`);
  for (const p of d.removed) if (!removableSet.has(p)) problems.push(`${p} was removed by the staging step`);
  const present = new Set(after.map((e) => e.path));
  for (const p of allowed) if (!present.has(p)) problems.push(`${p} was reported by the staging step but is not in the snapshot as a ledger entry`);
  return problems;
}

export function declaredOutputProblems({ before, after, declared }) {
  const d = diffEntries(before, after);
  const roots = declared.map((x) => x.replaceAll("\\", "/").replace(/\/+$/, ""));
  const under = (p) => roots.some((r) => p === r || p.startsWith(`${r}/`));
  const problems = [];
  for (const p of [...d.added, ...d.changed]) if (!under(p)) problems.push(`${p} was written by the web build but lies under no declared compile input`);
  for (const p of d.removed) problems.push(`${p} was removed by the web build`);
  return problems;
}

export function reportedPaths(result) {
  const out = new Set();
  const visit = (v) => {
    if (Array.isArray(v)) { v.forEach(visit); return; }
    if (v && typeof v === "object") { for (const [k, x] of Object.entries(v)) { if (k === "path" && typeof x === "string") out.add(x.replaceAll("\\", "/")); else visit(x); } }
  };
  visit(result?.files ?? []);
  return out;
}

export function declaredInputProblems({ snapshot, entries, receiptDigests, judge }) {
  const judged = judge(snapshot);
  const problems = judged.findings.map((x) => `declared compile input: ${x}`);
  const named = new Map((receiptDigests ?? []).map((d) => [d.path, d.sha256]));
  for (const input of judged.inputs) {
    const covers = entries.some((e) => e.path === input.path || e.path.startsWith(`${input.path}/`));
    if (!covers) continue;
    if (!named.has(input.path)) problems.push(`declared compile input ${input.path} covers ledger entries but the receipt carries no digest for it`);
    else if (named.get(input.path) !== input.sha256) problems.push(`declared compile input ${input.path}: the receipt's digest ${named.get(input.path)} differs from the gate's digest ${input.sha256} of the ledger bytes`);
  }
  return problems;
}

export function admittedMismatch(admitted, entries) {
  const files = admitted.filter((e) => (e.type ?? "file") !== "dir");
  const dirs = admitted.filter((e) => e.type === "dir");
  const mine = new Map(entries.map((e) => [e.path, e])); const theirs = new Map(files.map((e) => [e.path, e]));
  for (const p of mine.keys()) if (!theirs.has(p)) return `${p} is in the door's walk but the verify did not admit it`;
  for (const p of theirs.keys()) if (!mine.has(p)) return `${p} was admitted by the verify but the door's walk did not record it`;
  for (const [p, e] of theirs) {
    const w = mine.get(p);
    if (e.sha256 !== undefined && (e.sha256 !== w.sha256 || e.size !== w.size || Boolean(e.execBit) !== Boolean(w.execBit))) return `${p} differs between the verify's entry and the door's walk`;
  }
  const parents = new Set();
  for (const p of mine.keys()) { const parts = p.split("/"); for (let i = 1; i < parts.length; i++) parents.add(parts.slice(0, i).join("/")); }
  for (const d of dirs) if (!parents.has(d.path)) return `the directory ${d.path} was admitted by the verify but parents no ledger entry`;
  return null;
}

export const receiptLedger = (entries) => entries.map((e) => ({ path: e.path, kind: e.kind, type: e.type, size: e.size, sha256: e.sha256, execBit: e.execBit, producer: e.producer }));
