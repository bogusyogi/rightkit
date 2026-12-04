import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { serveRequest } from "./gate-serve.mjs";
import { LIVE_SCAN_IDS, defaultSpawn, isLiveScan, isRegistryScan, launchGuardEnv, planScans, runScans } from "./deterministic-scans.mjs";
import { compileLaunch } from "./class-a-launch-guard.mjs";
import { SnapshotError, dependencyDirs, isInside, noteChangeSource, snapshotProblem, snapshotTree, treeEntries, treeProvenByChanges, SNAPSHOT_PROOF_COUNTS } from "./snapshot.mjs";
import { discoveryRun, sealedRun } from "./snapshot-git.mjs";
import { pnpmVersionAnswer, snapshotDependencyReuse } from "./snapshot-dependency-reuse.mjs";
import { gateRunsRoot } from "./managed-roots.mjs";
import { writePerformanceDiagnostic } from "./performance-diagnostic.mjs";
import { sameEntries } from "./stage-ledger.mjs";

export const CHECK_ERROR = "RK_CHECK_ERROR";
export const LIVE_SCANS_SCHEMA = "rightkit.live-scans/1";
export const DETERMINISTIC_MARKER = "rightkit-gate: verdict deterministic";

const DETERMINISTIC_CODES = new Set(["EXIT", "RUN_SCRIPT_TOO_LARGE", "NO_TESTS", "ALL_SKIPPED", "SUMMARY_FAILED", "NO_TEST_SUMMARY"]);

export class CheckError extends Error {
  constructor(message) { super(message); this.code = CHECK_ERROR; }
}

const text = (r) => String(r?.stdout ?? "");
const failed = (r) => !r || Boolean(r.error) || r.status !== 0;
const tail = (r) => `${r?.stderr ?? ""}\n${r?.stdout ?? ""}`.trim().split(/\r?\n/).slice(-6).join(" | ").slice(-600);
const PREPARATION_CODE_LIMIT = 1000;
export function preparationStreamEvidence(value) {
  const bytes = Buffer.from(String(value ?? ""), "utf8");
  const codes = []; let line = 1; let capped = false;
  for (const part of bytes.toString("utf8").split(/\r\n|\n|\r/)) {
    for (const match of part.matchAll(/\bERR_PNPM_[A-Z0-9_]+\b/g)) {
      if (match[0].length <= 96 && codes.length < PREPARATION_CODE_LIMIT) codes.push({ code: match[0], line });
      else capped = true;
    }
    line += 1;
  }
  return { sha256: crypto.createHash("sha256").update(bytes).digest("hex"), bytes: bytes.length, codes, codesTruncated: capped };
}
function preparationFailure(r, env) {
  const stdout = preparationStreamEvidence(r?.stdout); const stderr = preparationStreamEvidence(r?.stderr);
  const incomplete = Boolean(r?.error) || r?.truncated === true;
  const diagnostic = { schema: "rightkit.preparation-diagnostic/1", captureComplete: !incomplete, captureTruncated: r?.truncated === true, stdout, stderr };
  let file = null;
  try {
    const base = path.join(gateRunsRoot({ env }), "rightkit-gate-preparation");
    fs.mkdirSync(base, { recursive: true, mode: 0o700 });
    const dir = fs.mkdtempSync(path.join(base, "failure-"));
    file = path.join(dir, "diagnostic.json");
    fs.writeFileSync(file, `${JSON.stringify(diagnostic, null, 2)}\n`, { mode: 0o600 });
  } catch { file = null; }
  const codes = [...new Set([...stderr.codes, ...stdout.codes].map((item) => item.code))];
  return { codes, detail: `structured diagnostics ${incomplete ? "incomplete" : "complete"}${stdout.codesTruncated || stderr.codesTruncated ? " (codes bounded)" : ""}${file ? `; file ${file}` : "; file unavailable"}` };
}
const safeTarballName = (name) => typeof name === "string" && /^[A-Za-z0-9][A-Za-z0-9._+-]{0,199}$/.test(name) ? name : null;

const inside = (child, parent) => isInside(child, parent, path);

export function snapshotOption(args, { checkout }) {
  const i = args.indexOf("--snapshot");
  if (i < 0) return null;
  const dir = args[i + 1];
  if (!dir || dir.startsWith("--")) throw new CheckError("check --snapshot needs a directory");
  if (!path.isAbsolute(dir)) throw new CheckError(`check --snapshot needs an absolute directory, not ${JSON.stringify(dir)}`);
  if (!args.includes("--commit")) throw new CheckError("check --snapshot judges the snapshot of a selected commit: it needs --commit <sha>");
  if (args.includes("--worktree")) throw new CheckError("check --snapshot never checks the working tree: drop --worktree");
  let st;
  try { st = fs.lstatSync(dir); } catch { throw new CheckError(`snapshot ${dir} does not exist`); }
  if (!st.isDirectory()) throw new CheckError(`snapshot ${dir} is not a directory (a link is never followed)`);
  const real = fs.realpathSync.native(dir);
  if (inside(real, checkout) || inside(checkout, real)) throw new CheckError(`snapshot ${real} and checkout ${checkout} overlap`);
  return real;
}

export function commitOf(checkout, rev, spawn = defaultSpawn) { // eslint-disable-line no-unused-vars
  const name = String(rev ?? "");
  if (!name || name.startsWith("-") || name.includes("\0")) throw new CheckError(`commit ${name} does not resolve in ${checkout}`);
  const c = discoveryRun(checkout, ["rev-parse", "--verify", "--quiet", `${name}^{commit}`]);
  if (failed(c)) throw new CheckError(`commit ${name} does not resolve in ${checkout}`);
  const commit = text(c).trim();
  const t = discoveryRun(checkout, ["rev-parse", "--verify", "--quiet", `${commit}^{tree}`]);
  if (failed(t)) throw new CheckError(`commit ${commit} has no tree`);
  return { commit, tree: text(t).trim() };
}

export function verifySnapshotDir({ checkout, dir, commit, tree, when, ledger, admitNew, resident = serveRequest }) {
  const diagnosticDir = process.env.RIGHTKIT_PREPARATION_DIAGNOSTIC_DIR;
  const labels = new Map([["before the check", "before-check"], ["after the check", "after-check"], ["before class A", "before-class-a"], ["after class A", "after-class-a"], ["before dependency installation", "before-dependencies"], ["after dependency installation and probes", "after-dependencies"], ["after reused dependency probes", "after-reuse"], ["after failed dependency installation cleanup", "failed-dependencies"], ["before the offline store check", "before-store"], ["after the offline store check", "after-store"], ["for env-digest", "env-digest"]]);
  const phase = labels.get(when) ?? 'other';
  const rows = [];
  const timed = diagnosticDir ? (label, fn) => { const start = performance.now(); try { return fn(); } finally { try { rows.push({ label: `${phase}-${label}`, ms: performance.now() - start, count: 1 }); } catch {} } } : (_label, fn) => fn();
  const plain = ledger === undefined && admitNew !== true;
  let generation = null;
  const c = noteChangeSource(resident({ op: "check", dir, tree }, { root: path.dirname(path.resolve(dir)) }));
  {
    if (plain && c?.clean === true) { SNAPSHOT_PROOF_COUNTS.residentProofs += 1; rows.push({ label: `${phase}-resident-proof`, ms: 0, count: 1 }); if (diagnosticDir) writePerformanceDiagnostic(diagnosticDir, 'snapshot-verify', rows); return tree; }
    if (Number.isInteger(c?.generation)) generation = c.generation;
  }
  try {
  const ledgerMode = ledger !== undefined || admitNew === true;
  let inspected; let entries;
  try { entries = timed('tree-entries', () => treeEntries(checkout, commit)); SNAPSHOT_PROOF_COUNTS.verifyWalks += 1; inspected = timed('walk', () => snapshotProblem({ dir, entries, checkout, commit, ledger, admitNew })); }
  catch (e) { throw new CheckError(`cannot list snapshot ${dir} ${when}: ${e.message}`); }
  const extra = ledgerMode ? inspected.problem : inspected;
  if (extra) throw new CheckError(`snapshot ${dir} is not exactly commit ${commit}${ledgerMode ? " plus its stage-output ledger" : ""} ${when}: ${extra}`);
  let actual;
  try { actual = c?.base && timed('changed-files', () => treeProvenByChanges({ reply: c, dir, tree, entries })) ? tree : timed('tree-hash', () => snapshotTree({ checkout, dir, baseTree: tree })); }
  catch (e) { throw new CheckError(`cannot compute the tree of snapshot ${dir} ${when}: ${e.message}`); }
  if (actual !== tree) throw new CheckError(`snapshot ${dir} is tree ${actual} ${when}, not tree ${tree} of commit ${commit}`);
  const admittedNew = ledgerMode && !sameEntries(ledger ?? [], inspected.admitted);
  if (generation !== null && !admittedNew) resident({ op: plain ? "record" : "tree-record", dir, tree, generation });
  return ledgerMode ? { tree: actual, ledger: inspected.admitted } : actual;
  } finally { if (diagnosticDir) writePerformanceDiagnostic(diagnosticDir, 'snapshot-verify', rows); }
}

export function commitFiles(checkout, commit, spawn = defaultSpawn) { // eslint-disable-line no-unused-vars
  const r = sealedRun(checkout, ["ls-tree", "-r", "-z", "--full-tree", commit]);
  if (failed(r)) throw new CheckError(`cannot list commit ${commit}: ${tail(r)}`);
  const ids = new Map();
  for (const record of text(r).split("\0").filter(Boolean)) {
    const tab = record.indexOf("\t");
    ids.set(record.slice(tab + 1), record.slice(0, tab).split(" ")[2]);
  }
  const files = [...ids.keys()].sort();
  const digestOf = (list) => crypto.createHash("sha256").update(list.map((f) => `${f}\t${ids.get(f)}\n`).join("")).digest("hex");
  return { files, ids, digestOf, digest: digestOf(files) };
}

export function modulesStoreDir(yamlText) {
  const src = String(yamlText ?? "");
  const quoted = /^\s*"?storeDir"?\s*:\s*("(?:[^"\\\n]|\\.)*")\s*,?\s*$/m.exec(src);
  if (quoted) { try { return JSON.parse(quoted[1]); } catch { return null; } }
  const bare = /^\s*storeDir\s*:\s*([^"'\s][^\n]*?)\s*$/m.exec(src);
  return bare ? bare[1].trim() : null;
}

export function resolvePrimaryStore({ checkout, root = ".", env = process.env, spawn = defaultSpawn, readFile = (f) => fs.readFileSync(f, "utf8"), exists = fs.existsSync }) {
  const candidates = [...new Set([path.join(checkout, root, "node_modules", ".modules.yaml"), path.join(checkout, "node_modules", ".modules.yaml")])];
  for (const file of candidates) {
    let dir = null;
    try { dir = modulesStoreDir(readFile(file)); } catch { dir = null; }
    if (dir && path.isAbsolute(dir) && exists(dir)) return { storeDir: dir, source: path.relative(checkout, file).split(path.sep).join("/") };
  }
  const r = spawn("pnpm", ["store", "path"], { cwd: path.join(checkout, root), env: { ...env, COREPACK_ENABLE_AUTO_PIN: "0" } });
  const dir = failed(r) ? null : text(r).trim().split(/\r?\n/).pop();
  if (dir && path.isAbsolute(dir) && exists(dir)) return { storeDir: dir, source: "pnpm store path (primary checkout)" };
  throw new CheckError(`no existing pnpm store for root ${root} of ${checkout}: its install recorded none and \`pnpm store path\` answered ${dir ? JSON.stringify(dir) : tail(r) || "nothing"}; install the checkout's dependencies once, then run the check again`);
}

export function pinnedPnpm(dir, { readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  try { const pm = JSON.parse(readFile(path.join(dir, "package.json"))).packageManager; const m = /^pnpm@(\d+\.\d+\.\d+)/.exec(String(pm ?? "")); return m ? m[1] : null; } catch { return null; }
}

export function allowedBuilds(dir, { readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  const names = new Set();
  let ws = "";
  try { ws = readFile(path.join(dir, "pnpm-workspace.yaml")); } catch { ws = ""; }
  const block = (key) => { const m = new RegExp(`^${key}:\\s*\\n((?:[ \\t]+.*\\n?|\\s*#.*\\n?|\\s*\\n)*)`, "m").exec(ws); return m ? m[1] : ""; };
  for (const line of block("allowBuilds").split("\n")) { const m = /^\s+['"]?([^'":#\s]+)['"]?\s*:\s*true\b/.exec(line); if (m) names.add(m[1]); }
  for (const line of block("onlyBuiltDependencies").split("\n")) { const m = /^\s+-\s+['"]?([^'"#\s]+)['"]?/.exec(line); if (m) names.add(m[1]); }
  try { for (const n of JSON.parse(readFile(path.join(dir, "package.json"))).pnpm?.onlyBuiltDependencies ?? []) names.add(n); } catch {  }
  return [...names].sort();
}

export function probeSkippedBuilds({ dir, root, names, spawn = defaultSpawn, env = process.env, node = process.execPath }) {
  const results = [];
  const store = path.join(dir, "node_modules", ".pnpm");
  let entries = [];
  try { entries = fs.readdirSync(store); } catch { entries = []; }
  for (const name of names) {
    const flat = name.replace("/", "+");
    for (const entry of entries.filter((e) => e.startsWith(`${flat}@`)).sort()) {
      const pkgDir = path.join(store, entry, "node_modules", ...name.split("/"));
      let manifest;
      try { manifest = JSON.parse(fs.readFileSync(path.join(pkgDir, "package.json"), "utf8")); } catch { continue; }
      const bins = typeof manifest.bin === "string" ? { [name.split("/").pop()]: manifest.bin } : (manifest.bin ?? {});
      const binName = Object.keys(bins).find((b) => b === name.split("/").pop()) ?? Object.keys(bins)[0];
      const compiler = compileLaunch(name.split("/").pop()) ?? (binName ? compileLaunch(binName) : null);
      if (compiler) { results.push({ name, version: manifest.version, probe: "none", result: `compile tool (${compiler}): class A never launches it; its usability is proven where it is launched, after class A` }); continue; }
      const probe = binName ? [path.join(pkgDir, bins[binName]), "--version"] : ["-e", `require(${JSON.stringify(pkgDir)})`];
      const r = spawn(node, probe, { cwd: dir, env: { ...env, ...launchGuardEnv(env) }, boundedMs: 60_000 });
      const out = text(r).trim().split(/\r?\n/).pop() ?? "";
      if (failed(r)) {
        const refused = `${r?.stderr ?? ""}\n${r?.stdout ?? ""}`.split(/\r?\n/).find((l) => l.includes("class A refuses a compile/emit launch"));
        const why = refused ? `it launched a compile, which the class A launch guard refused: ${refused.replace(/^rightkit-gate: /, "").trim()}` : (tail(r) || r?.error?.message || `exit ${r?.status}`);
        throw new CheckError(`root ${root}: ${name}@${manifest.version} needs its install script (allowed by the repository, not run under --ignore-scripts) and is not usable without it: ${binName ? `${binName} --version` : "require"} failed: ${why}`);
      }
      results.push({ name, version: manifest.version, probe: binName ? `${binName} --version` : "require", result: out || "loaded" });
    }
  }
  return results;
}

export function installSnapshotDependencies({ checkout, snapshot, commit, tree, ledger, roots, packageDirs, env = process.env, spawn = defaultSpawn, now = () => Date.now(), readFile, exists, probe = probeSkippedBuilds }) {
  const records = [];
  if (!commit || !tree) throw new CheckError("snapshot dependency install needs the selected commit and tree");
  const base = path.resolve(snapshot);
  try {
    const st = fs.lstatSync(base);
    if (!st.isDirectory() || fs.realpathSync.native(base) !== base) throw new Error("not a real directory");
  } catch (error) { throw new CheckError(`snapshot dependency install needs a real snapshot directory: ${snapshot}: ${error.message}`); }
  if (inside(base, checkout) || inside(checkout, base)) throw new CheckError(`snapshot ${base} and checkout ${checkout} overlap`);
  verifySnapshotDir({ checkout, dir: base, commit, tree, when: "before dependency installation", ...(ledger !== undefined ? { ledger } : {}) });
  const entries = treeEntries(checkout, commit);
  const fold = (s) => process.platform === "darwin" || process.platform === "win32" ? s.toLowerCase() : s;
  const dirOf = (p) => p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "";
  const lockRoots = entries.filter((e) => e.path === "pnpm-lock.yaml" || e.path.endsWith("/pnpm-lock.yaml")).map((e) => fold(dirOf(e.path))).filter((p) => !p.split("/").includes("node_modules"));
  const generated = [...dependencyDirs(entries, "linux")];
  const generatedFolded = new Set(generated.map(fold));
  const nearestLock = (member) => lockRoots.filter((r) => !r || member === r || member.startsWith(`${r}/`)).sort((a, b) => b.length - a.length)[0];
  const selectedByRoot = new Map();
  if (packageDirs !== undefined) {
    if (!Array.isArray(packageDirs)) throw new CheckError("snapshot dependency packageDirs must be an array of committed manifest directories");
    const manifests = new Map(entries.filter((e) => e.path === "package.json" || e.path.endsWith("/package.json")).map((e) => [fold(dirOf(e.path)), dirOf(e.path)]));
    const installRoots = new Set(roots.map((r) => fold(path.relative(base, path.resolve(base, r)).split(path.sep).join("/"))));
    for (const selected of packageDirs) {
      if (typeof selected !== "string" || path.isAbsolute(selected) || !inside(path.resolve(base, selected), base)) throw new CheckError(`dependency package ${String(selected)} is not relative to the snapshot`);
      const relative = path.relative(base, path.resolve(base, selected)).split(path.sep).join("/");
      const actual = manifests.get(fold(relative));
      const owner = nearestLock(fold(relative));
      if (actual !== undefined && owner === undefined && [...installRoots].some((r) => !r || fold(relative) === r || fold(relative).startsWith(`${r}/`))) continue;
      if (actual === undefined || owner === undefined || !installRoots.has(owner) || /[*?\[\]{}!^()\\]/.test(actual) || actual.includes("...")) throw new CheckError(`dependency package ${selected} is not an exact committed manifest directory owned by an install root`);
      if (!selectedByRoot.has(owner)) selectedByRoot.set(owner, new Set());
      selectedByRoot.get(owner).add(actual);
    }
  }
  const cleanupFor = (root) => {
    const relative = path.relative(base, path.resolve(base, root)).split(path.sep).join("/");
    const owner = fold(relative);
    if (!inside(path.resolve(base, root), base) || !lockRoots.includes(owner) || !generatedFolded.has(owner ? `${owner}/node_modules` : "node_modules")) throw new CheckError(`root ${root}: not a committed pnpm install root inside the snapshot`);
    const dirs = generated.filter((d) => {
      const member = fold(dirOf(d));
      return nearestLock(member) === owner;
    });
    for (const d of dirs) {
      if (entries.some((e) => fold(e.path) === fold(d) || fold(e.path).startsWith(`${fold(d)}/`))) throw new CheckError(`root ${root}: cannot install over committed dependency path ${d}`);
    }
    const parents = new Map();
    for (const d of dirs) {
      const parts = d.split("/").slice(0, -1);
      for (let i = 0; i <= parts.length; i++) {
        const p = path.join(base, ...parts.slice(0, i));
        if (!parents.has(p)) {
          let stat;
          try { stat = fs.lstatSync(p); }
          catch (error) { throw new CheckError(`root ${root}: cannot inspect dependency parent ${p}: ${error.message}`); }
          if (!stat.isDirectory()) throw new CheckError(`root ${root}: dependency parent is not a real directory: ${p}`);
          parents.set(p, stat);
        }
      }
    }
    return () => {
      for (const [p, before] of parents) {
        const after = fs.lstatSync(p);
        if (!after.isDirectory() || after.dev !== before.dev || after.ino !== before.ino) throw new Error(`dependency parent changed: ${p}`);
      }
      for (const d of dirs) fs.rmSync(path.join(base, ...d.split("/")), { recursive: true, force: true });
      verifySnapshotDir({ checkout, dir: base, commit, tree, when: "after failed dependency installation cleanup", ...(ledger !== undefined ? { ledger } : {}) });
    };
  };
  const versionOf = (cwd) => { const probeEnv = { ...env, COREPACK_ENABLE_AUTO_PIN: "0" }; return pnpmVersionAnswer({ cwd, env: probeEnv, remember: spawn === defaultSpawn, run: () => { const r = spawn("pnpm", ["--version"], { cwd, env: probeEnv }); return failed(r) ? null : text(r).trim().split(/\r?\n/).pop(); } }); };
  for (const root of roots) {
    const dir = path.resolve(base, root);
    if (!inside(dir, base)) throw new CheckError(`root ${root}: dependency install is outside the snapshot`);
    if (!fs.existsSync(path.join(dir, "pnpm-lock.yaml"))) { records.push({ root, skipped: "no pnpm-lock.yaml in the commit: nothing to install from (the pnpm-lockfile scan judges it)" }); continue; }
    const cleanup = cleanupFor(root);
    const owner = fold(path.relative(base, dir).split(path.sep).join("/"));
    const selected = selectedByRoot.get(owner);
    if (packageDirs !== undefined && !selected?.size) throw new CheckError(`root ${root}: no dependency packages selected; refusing an unfiltered install`);
    const filters = packageDirs === undefined ? [] : [...selected].sort().flatMap((p) => ["--filter", `./${path.relative(dir, path.join(base, p)).split(path.sep).join("/")}`]);
    if (packageDirs !== undefined) filters.push("--fail-if-no-match", "--config.legacy-dir-filtering=false", "--config.include-workspace-root=false");
    const { storeDir, source } = resolvePrimaryStore({ checkout, root, env, spawn, ...(readFile ? { readFile } : {}), ...(exists ? { exists } : {}) });
    const pin = pinnedPnpm(dir) ?? pinnedPnpm(snapshot);
    const version = versionOf(dir);
    if (!version) throw new CheckError("pnpm is not runnable on this host; the snapshot's dependencies cannot be installed");
    if (pin && version !== pin) throw new CheckError(`pnpm ${version} is on PATH, but root ${root} of the commit pins pnpm@${pin} (packageManager); install the pinned pnpm`);
    const ownedDirs = generated.filter((d) => nearestLock(fold(dirOf(d))) === owner);
    const reuseStarted = performance.now();
    const reuseDiagnostic = {};
    const reuse = snapshotDependencyReuse({ checkout, snapshot: base, tree, root, dirs: ownedDirs, filters, storeDir, version, env, spawn, diagnostic: reuseDiagnostic, remember: spawn === defaultSpawn });
    if (reuse?.matches()) {
      const skipped = probe ? probe({ dir, root, names: allowedBuilds(dir), spawn, env }) : [];
      if (reuse.matches()) {
        verifySnapshotDir({ checkout, dir: base, commit, tree, when: "after reused dependency probes", ...(ledger !== undefined ? { ledger } : {}) });
        const lockfileSha256 = crypto.createHash("sha256").update(fs.readFileSync(path.join(dir, "pnpm-lock.yaml"))).digest("hex");
        records.push({ root, storeDir, storeSource: source, pnpm: version, pinned: pin, lockfileSha256, ms: 0, allowedBuildsNotRun: skipped, reused: true, reuseCheckMs: Math.round(performance.now() - reuseStarted), dependencyDigestChecks: reuse.digestChecks, reuseDiagnostic });
        continue;
      }
    }
    const reuseCheckMs = Math.round(performance.now() - reuseStarted);
    for (const d of ownedDirs) fs.rmSync(path.join(base, ...d.split("/")), { recursive: true, force: true });
    const started = now();
    let r;
    try {
      r = spawn("pnpm", [...filters, "install", "--offline", "--frozen-lockfile", "--ignore-scripts", "--ignore-pnpmfile", "--store-dir", storeDir, "--virtual-store-dir", "node_modules/.pnpm", "--config.enable-global-virtual-store=false", "--reporter", "append-only"], {
        cwd: dir, env: { ...env, COREPACK_ENABLE_AUTO_PIN: "0", CI: "true" }, maxBuffer: 1 << 28,
      });
    } catch (error) { r = { error }; }
    const ms = now() - started;
    if (failed(r) || /No projects matched the filters/.test(`${r?.stdout ?? ""}\n${r?.stderr ?? ""}`)) {
      const out = `${r?.stdout ?? ""}\n${r?.stderr ?? ""}`;
      const joined = out.replace(/(https?:\/\/)\s+/g, "$1");
      const miss = /ERR_PNPM_NO_OFFLINE_TARBALL[\s\S]{0,600}?(https?:\/\/\S+?\/-\/(\S+?)\.tgz)/.exec(joined);
      const diagnostic = preparationFailure(r, env);
      const missingName = safeTarballName(miss?.[2]);
      const message = miss && missingName
        ? `root ${root}: ${missingName} is missing from the store ${storeDir} (offline install, no network fallback); install the checkout's dependencies so the store holds it, then run the check again`
        : `root ${root}: offline dependency install failed (store ${storeDir}): ${diagnostic.codes.join(", ") || `exit ${Number.isInteger(r?.status) ? r.status : "unknown"}`}`;
      const detail = `${message}; ${diagnostic.detail}`;
      try { cleanup(); } catch (error) { throw new CheckError(`${detail}; dependency cleanup failed: ${error.message}`); }
      throw new CheckError(`${detail}; invalidated generated dependency output for owning lockroot ${root}`);
    }
    const lockfileSha256 = crypto.createHash("sha256").update(fs.readFileSync(path.join(dir, "pnpm-lock.yaml"))).digest("hex");
    const skipped = probe ? probe({ dir, root, names: allowedBuilds(dir), spawn, env }) : [];
    verifySnapshotDir({ checkout, dir: base, commit, tree, when: "after dependency installation and probes", ...(ledger !== undefined ? { ledger } : {}) });
    const reuseSaveStarted = performance.now();
    reuse?.save();
    const reuseSaveMs = Math.round(performance.now() - reuseSaveStarted);
    records.push({ root, storeDir, storeSource: source, pnpm: version, pinned: pin, lockfileSha256, ms, allowedBuildsNotRun: skipped, reuseCheckMs, reuseSaveMs, dependencyDigestChecks: reuse?.digestChecks ?? 0, reuseDiagnostic });
  }
  return records;
}

export function verifySnapshotStore({ checkout, snapshot, commit, tree, ledger, roots, tmpRoot, env = process.env, spawn = defaultSpawn, now = () => Date.now(), readFile, exists }) {
  const records = [];
  if (!commit || !tree) throw new CheckError("the snapshot store check needs the selected commit and tree");
  if (typeof tmpRoot !== "string" || !path.isAbsolute(tmpRoot)) throw new CheckError("the snapshot store check needs the gate's scratch root (an absolute path)");
  const base = path.resolve(snapshot);
  try {
    const st = fs.lstatSync(base);
    if (!st.isDirectory() || fs.realpathSync.native(base) !== base) throw new Error("not a real directory");
  } catch (error) { throw new CheckError(`the snapshot store check needs a real snapshot directory: ${snapshot}: ${error.message}`); }
  if (inside(base, checkout) || inside(checkout, base)) throw new CheckError(`snapshot ${base} and checkout ${checkout} overlap`);
  verifySnapshotDir({ checkout, dir: base, commit, tree, when: "before the offline store check", ...(ledger !== undefined ? { ledger } : {}) });
  const versionOf = (cwd) => { const probeEnv = { ...env, COREPACK_ENABLE_AUTO_PIN: "0" }; return pnpmVersionAnswer({ cwd, env: probeEnv, remember: spawn === defaultSpawn, run: () => { const r = spawn("pnpm", ["--version"], { cwd, env: probeEnv }); return failed(r) ? null : text(r).trim().split(/\r?\n/).pop(); } }); };
  for (const root of roots) {
    const dir = path.resolve(base, root);
    if (!inside(dir, base)) throw new CheckError(`root ${root}: the store check is outside the snapshot`);
    if (!fs.existsSync(path.join(dir, "pnpm-lock.yaml"))) { records.push({ root, skipped: "no pnpm-lock.yaml in the commit: nothing to check against the store (the pnpm-lockfile scan judges it)" }); continue; }
    const { storeDir, source } = resolvePrimaryStore({ checkout, root, env, spawn, ...(readFile ? { readFile } : {}), ...(exists ? { exists } : {}) });
    const pin = pinnedPnpm(dir) ?? pinnedPnpm(snapshot);
    const version = versionOf(dir);
    if (!version) throw new CheckError("pnpm is not runnable on this host; the snapshot's dependencies cannot be checked against the store");
    if (pin && version !== pin) throw new CheckError(`pnpm ${version} is on PATH, but root ${root} of the commit pins pnpm@${pin} (packageManager); install the pinned pnpm`);
    fs.mkdirSync(tmpRoot, { recursive: true });
    const virtualStore = fs.mkdtempSync(path.join(tmpRoot, "rightkit-store-check-"));
    const stateFile = path.join(dir, "node_modules", ".pnpm-workspace-state-v1.json");
    let stateBefore = null; try { stateBefore = fs.readFileSync(stateFile); } catch (error) { if (error?.code !== "ENOENT" && error?.code !== "ENOTDIR") throw new CheckError(`root ${root}: cannot read ${stateFile} before the offline store check: ${error.message}`); }
    const restoreState = () => {
      let now_ = null; try { now_ = fs.readFileSync(stateFile); } catch (error) { if (error?.code !== "ENOENT" && error?.code !== "ENOTDIR") throw error; }
      if (stateBefore === null) { if (now_ !== null) fs.rmSync(stateFile, { force: true }); return; }
      if (now_ === null || !now_.equals(stateBefore)) { const tmp = `${stateFile}.${process.pid}.restore`; fs.writeFileSync(tmp, stateBefore); fs.renameSync(tmp, stateFile); }
    };
    const started = now();
    let r;
    try {
      r = spawn("pnpm", ["fetch", "--offline", "--ignore-scripts", "--ignore-pnpmfile", "--store-dir", storeDir, "--virtual-store-dir", path.join(virtualStore, ".pnpm"), "--modules-dir", path.join(virtualStore, "node_modules"), "--config.enable-global-virtual-store=false", "--reporter", "append-only"], {
        cwd: dir, env: { ...env, COREPACK_ENABLE_AUTO_PIN: "0", CI: "true" }, maxBuffer: 1 << 28,
      });
    } catch (error) { r = { error }; } finally {
      let restoreError = null; try { restoreState(); } catch (error) { restoreError = error; }
      let cleanupError = null; try { fs.rmSync(virtualStore, { recursive: true, force: true }); } catch (error) { cleanupError = error; }
      if (restoreError) throw new CheckError(`root ${root}: the offline store check changed ${stateFile} and it could not be put back: ${restoreError.message}${cleanupError ? `; its temporary store ${virtualStore} could not be removed either: ${cleanupError.message}` : ""}`);
      if (cleanupError) throw new CheckError(`root ${root}: the offline store check could not remove its temporary store ${virtualStore}: ${cleanupError.message}`);
    }
    const ms = now() - started;
    if (failed(r)) {
      const joined = `${r?.stdout ?? ""}\n${r?.stderr ?? ""}`.replace(/(https?:\/\/)\s+/g, "$1");
      const miss = /ERR_PNPM_NO_OFFLINE_TARBALL[\s\S]{0,600}?(https?:\/\/\S+?\/-\/(\S+?)\.tgz)/.exec(joined);
      const diagnostic = preparationFailure(r, env);
      const missingName = safeTarballName(miss?.[2]);
      const message = miss && missingName
        ? `root ${root}: ${missingName} is missing from the store ${storeDir} (offline, no network fallback); install the checkout's dependencies so the store holds it, then run the check again`
        : `root ${root}: the offline store check failed (store ${storeDir}): ${diagnostic.codes.join(", ") || `exit ${Number.isInteger(r?.status) ? r.status : "unknown"}`}`;
      const metadataMiss = !(miss && missingName) && diagnostic.codes.some((code) => code === "ERR_PNPM_NO_OFFLINE_META" || code === "ERR_PNPM_META_FETCH_FAIL");
      const meaning = metadataMiss
        ? "; on this offline check those codes mean the store has no metadata for a version the lockfile names: either the checkout's dependencies were not installed after the lockfile changed (install them, then run the check again), or pnpm's minimum-release-age rule is holding back a version published within its window (see minimumReleaseAge and minimumReleaseAgeExclude in the root's pnpm settings)"
        : "";
      throw new CheckError(`${message}${meaning}; ${diagnostic.detail}`);
    }
    records.push({ root, storeDir, storeSource: source, pnpm: version, pinned: pin, lockfileSha256: crypto.createHash("sha256").update(fs.readFileSync(path.join(dir, "pnpm-lock.yaml"))).digest("hex"), ms });
  }
  verifySnapshotDir({ checkout, dir: base, commit, tree, when: "after the offline store check", ...(ledger !== undefined ? { ledger } : {}) });
  return records;
}

export function describeStoreCheck(record) {
  if (record.skipped) return `snapshot store root=${record.root} not checked: ${record.skipped}`;
  return `snapshot store root=${record.root} pnpm=${record.pnpm}${record.pinned ? ` (pinned ${record.pinned})` : ""} store=${record.storeDir} (from ${record.storeSource}) holds every package of lockfile=sha256:${record.lockfileSha256} ms=${record.ms}`;
}

export function describeInstall(record) {
  if (record.skipped) return `snapshot dependencies root=${record.root} not installed: ${record.skipped}`;
  return `snapshot dependencies root=${record.root} pnpm=${record.pnpm}${record.pinned ? ` (pinned ${record.pinned})` : ""} store=${record.storeDir} (from ${record.storeSource}) lockfile=sha256:${record.lockfileSha256} ms=${record.ms}${record.reuseCheckMs !== undefined ? ` reuse-check-ms=${record.reuseCheckMs}${record.reuseSaveMs !== undefined ? ` reuse-save-ms=${record.reuseSaveMs}` : ""} dependency-digest-checks=${record.dependencyDigestChecks}${record.reuseDiagnostic ? ` reuse-setup=${record.reuseDiagnostic.setup ?? 'unknown'}${record.reuseDiagnostic.match ? ` reuse-match=${record.reuseDiagnostic.match}` : ""}${record.reuseDiagnostic.components ? ` reuse-components=${record.reuseDiagnostic.components}` : ""}${record.reuseDiagnostic.save ? ` reuse-save=${record.reuseDiagnostic.save}` : ""}` : ""}` : ""}${record.reused ? " preparation=reused (installed bytes verified; store availability not re-proved)" : ""}${record.allowedBuildsNotRun.length ? ` build-scripts-not-run=${record.allowedBuildsNotRun.map((b) => (b.probe === "none" ? `${b.name}@${b.version}(deferred, not proven here: ${b.result})` : `${b.name}@${b.version}(usable: ${b.probe} -> ${b.result})`)).join(",")}` : ""}`;
}

export function deterministicMarker(scanResult, env) {
  const failing = scanResult.scans.filter((r) => r.status !== "pass");
  if (!failing.length || !env) return null;
  const eligible = failing.every((r) => r.status === "fail" && !isLiveScan(r.id) && !isRegistryScan(r.id) && (r.code === undefined || r.code === null || DETERMINISTIC_CODES.has(r.code)));
  return eligible ? `${DETERMINISTIC_MARKER} failed=${failing.map((r) => r.id).join(",")} env=${env}` : null;
}

export function rootFiles(root, spawn = defaultSpawn) {
  const top = spawn("git", ["rev-parse", "--show-toplevel"], { cwd: root });
  if (!failed(top) && path.resolve(text(top).trim()) === path.resolve(root)) {
    const r = spawn("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: root, maxBuffer: 1 << 30 });
    if (!failed(r)) return text(r).split("\0").filter(Boolean).map((f) => f.split(path.sep).join("/"));
  }
  const realRoot = fs.realpathSync.native(root);
  const out = [];
  const walk = (d, rel) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      if (e.name === "node_modules" || e.name === ".git") continue;
      const r = rel ? `${rel}/${e.name}` : e.name;
      const p = path.join(d, e.name);
      if (e.isSymbolicLink()) {
        let real = null;
        try { real = fs.realpathSync.native(p); } catch { real = null; }
        if (!real || !inside(real, realRoot)) throw new CheckError(`${r} is a link that does not land inside ${root}; the live scans cannot list the tree safely`);
        if (fs.statSync(real).isFile()) out.push(r);
      } else if (e.isDirectory()) walk(p, r);
      else if (e.isFile()) out.push(r);
    }
  };
  walk(root, "");
  return out.sort();
}

export async function liveScansCommand(o, args, { discoverPnpmRoots, discoverNpmUnits, plan = planScans, run = runScans }) {
  const i = args.indexOf("--repo");
  if (i < 0 || !args[i + 1] || args[i + 1].startsWith("--") || args.length !== 2) { o.err("rightkit-gate: live-scans takes exactly --repo <checked tree root>"); return 2; }
  const root = path.resolve(o.cwd, args[i + 1]);
  let scans;
  try {
    const files = rootFiles(root, o.spawn);
    const tracked = (name) => files.filter((f) => f === name || f.endsWith(`/${name}`));
    const readFile = (f) => o.readFile(f);
    const npmRoots = discoverPnpmRoots({ root, tracked, exists: o.exists });
    const npmUnits = discoverNpmUnits({ root, tracked, readFile, exists: o.exists });
    const full = plan({ changed: files, contentRoot: root, liveRoot: root, trustedRoot: root, includeTests: false, rustUnits: [], npmUnits, npmRoots, tier: "release", exists: o.exists, readFile: o.readFile, platform: o.platform });
    const live = { ...full, scans: full.scans.filter((s) => isLiveScan(s.id)), deferred: [] };
    const lockfiles = files.filter((f) => /(^|\/)pnpm-lock\.yaml$/.test(f));
    if (lockfiles.length && !live.scans.length) throw new Error(`the tree holds ${lockfiles.join(", ")} but no live scan was planned; refusing to answer an empty refresh`);
    const result = await run(live, { classes: ["A"], jobs: 2 });
    scans = result.scans.map((r) => ({ id: r.id, status: r.status === "pass" ? "passed" : "failed", ...(r.status === "pass" ? {} : { detail: String(r.detail ?? r.status).slice(0, 300) }) }));
  } catch (e) {
    o.err(`rightkit-gate: live-scans could not run: ${e.message}`);
    return 2;
  }
  o.out(JSON.stringify({ schema: LIVE_SCANS_SCHEMA, scans: scans.map(({ id, status }) => ({ id, status })) }));
  for (const s of scans) if (s.status === "failed") o.err(`rightkit-gate: live scan ${s.id} failed: ${s.detail}`);
  return scans.every((s) => s.status === "passed") ? 0 : 1;
}

export { LIVE_SCAN_IDS, SnapshotError };
