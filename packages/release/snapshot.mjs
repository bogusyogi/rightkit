import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn as spawnAsyncDefault, spawnSync } from "./background-process.mjs";
import { readDiskPolicy, scratchRoots } from "./disk-policy.mjs";
import { resolveManagedRoots } from "./managed-roots.mjs";
import { HostConfigError, hostConfigFile, readSnapshotRootConfig } from "./snapshot-root-config.mjs";
import { discoveryGit, discoveryRun, sealedRepoInfo, sealedRun, withSealedGit } from "./snapshot-git.mjs";
import { SOURCE_IDENTITY_FILE, sourceIdentityBytes } from "./snapshot-identity.mjs";
import { parseIdentity, processIdentity } from "./gate-seam.mjs";
import { serveRequest } from "./gate-serve.mjs";
import { treeStandsAfterChanges } from "./snapshot-changes.mjs";
import { SnapshotError, requireManagedRoot } from "./managed-root-guard.mjs";

export { SnapshotError, requireManagedRoot };

export const SNAPSHOT_SCHEMA = "rightkit.snapshot/1";
const STATE_SCHEMA = "rightkit.snapshot-state/1";
const FILE_MODES = new Set(["100644", "100755"]);
const LINK_MODE = "120000";
const MAX_BUFFER = 1 << 30;
const BLOB_CHUNK = 500;

export function repoKey(canonicalRepoPath) {
  return crypto.createHash("sha256").update(String(canonicalRepoPath)).digest("hex").slice(0, 16);
}

export function keyPath(canonicalRepoPath, platform = process.platform) {
  const p = String(canonicalRepoPath);
  if (platform !== "win32" || p.startsWith("\\\\?\\")) return p;
  return p.startsWith("\\\\") ? `\\\\?\\UNC\\${p.slice(2)}` : `\\\\?\\${p}`;
}

export function isInside(child, parent, paths = path) {
  const rel = paths.relative(parent, child);
  return rel === "" || (rel !== ".." && !rel.startsWith(`..${paths.sep}`) && !paths.isAbsolute(rel));
}

function canonicalPath(p, paths) {
  if (paths !== (process.platform === "win32" ? path.win32 : path.posix)) return paths.resolve(p);
  const rest = [];
  let at = paths.resolve(p);
  for (;;) {
    try { return paths.join(fs.realpathSync.native(at), ...rest.reverse()); }
    catch {
      const up = paths.dirname(at);
      if (up === at) return paths.resolve(p);
      rest.push(paths.basename(at));
      at = up;
    }
  }
}

function refuseDisposableRoot(root, source, { platform, env }) {
  const paths = platform === "win32" ? path.win32 : path.posix;
  const within = (child, parent) => isInside(child, parent, paths);
  let scratch;
  try {
    const policy = readDiskPolicy();
    scratch = ["darwin", "win32"].flatMap((p) => scratchRoots(policy, { platform: p, env, home: os.homedir() }));
  } catch (e) { throw new SnapshotError("error", `cannot read the disk policy that names the scratch roots, so snapshot root ${root} (from ${source}) cannot be checked: ${e.message}`); }
  const temps = [os.tmpdir(), "/tmp", "/var/tmp", "/private/tmp", "/var/folders", "/private/var/folders", env.TMPDIR, env.TEMP, env.TMP];
  const real = canonicalPath(root, paths);
  const candidates = [...scratch.map((d) => ["scratch root", d]), ...temps.filter((d) => typeof d === "string" && d).map((d) => ["temp directory", d])];
  for (const [kind, dir] of candidates) {
    const canon = canonicalPath(dir, paths);
    if (paths.dirname(canon) === canon || paths.dirname(paths.resolve(dir)) === paths.resolve(dir)) continue;
    if (within(real, canon) || within(paths.resolve(root), paths.resolve(dir))) throw new SnapshotError("error", `snapshot root ${root} (from ${source}) is under the ${kind} ${dir}: a snapshot is durable, and scratch & temp are disposable (docs/GATE-CONTRACT.md §1)`);
  }
}

export function snapshotRoot({ platform = process.platform, env = process.env, home = os.homedir(), configFile } = {}) {
  const paths = platform === "win32" ? path.win32 : path.posix;
  let root; let source;
  if (platform === "darwin" || platform === "win32") {
    const base = resolveManagedRoots({ env: {}, platform, home }).gateRoot;
    root = paths.join(base, "snapshots");
    source = `the host's managed root ${base}`;
  } else {
    const file = configFile ?? hostConfigFile();
    let configured = null;
    try { configured = readSnapshotRootConfig(file); }
    catch (e) { if (e instanceof HostConfigError) throw new SnapshotError("error", e.message); throw e; }
    if (configured) {
      root = configured;
      source = `the gate host configuration ${file}`;
    } else {
      const fromXdg = env.XDG_STATE_HOME && paths.isAbsolute(env.XDG_STATE_HOME);
      root = paths.join(fromXdg ? env.XDG_STATE_HOME : paths.join(home, ".local", "state"), "rightkit", "snapshots");
      source = fromXdg ? "XDG_STATE_HOME" : `the home directory ${home}`;
    }
  }
  refuseDisposableRoot(root, source, { platform, env });
  return root;
}

// bogusyogi/rightkit#2089: Class A (`--to check`) reads its own snapshot of the commit, a sibling of the build snapshots, under
// its own lock, so a check never takes, waits on or co-holds the lock a compile or package run holds. It is read-only work and
// writes no build output; its verdicts still go to `<gate root>/class-a-verdicts`, the parent both roots share.
export const classASnapshotRoot = (root) => `${root}-class-a`;

const foldHost = (platform) => (platform === "darwin" || platform === "win32" ? (n) => n.toLowerCase() : (n) => n);

export function hostManagedRootFor(root, { platform = process.platform, home = os.homedir() } = {}) {
  if (platform !== "darwin" && platform !== "win32") return null;
  const paths = platform === "win32" ? path.win32 : path.posix;
  const managed = resolveManagedRoots({ env: {}, platform, home }).gateRoot;
  const fold = foldHost(platform);
  return isInside(fold(paths.resolve(root)), fold(paths.resolve(managed)), paths) ? managed : null;
}


function requirePrivateRoot(root, st, { platform = process.platform, getuid = process.getuid?.bind(process) } = {}) {
  if (platform === "win32" || !st?.isDirectory()) return;
  const mode = Number(st.mode) & 0o777;
  if ((mode & 0o077) !== 0) throw new SnapshotError("refused", `snapshot root ${root} is mode ${mode.toString(8).padStart(4, "0")}: it grants group or other access, and a snapshot root is private to this user (chmod 700 it, or remove it and let the gate create it)`, "root-open-mode");
  if (getuid && Number(st.uid) !== getuid()) throw new SnapshotError("refused", `snapshot root ${root} is owned by uid ${st.uid}, not by this user (uid ${getuid()})`, "root-not-owned");
}

function guardRoot(root, managedRoot, { device } = {}) {
  if (managedRoot) {
    requireManagedRoot(managedRoot, { device });
    const parent = lstat(path.dirname(root));
    if (!parent?.isDirectory()) throw new SnapshotError("refused", `${path.dirname(root)}, where snapshot root ${root} would be created, does not exist; the gate creates only the root and the snapshots beneath it`, "root-parent-missing");
  }
  const st = lstat(root);
  if (st && !st.isDirectory()) throw new SnapshotError("refused", `snapshot root ${root} is not a directory (a link is never followed)`);
  requirePrivateRoot(root, st);
}

function runGit(cwd, args) {
  try { return discoveryGit(cwd, args); } catch (e) { throw new SnapshotError("error", e.message); }
}
function sealedGitOut(checkout, args, options) {
  const r = sealedRun(checkout, args, options);
  if (r.error || r.status !== 0) throw new SnapshotError("error", `git ${args.join(" ")}: ${r.error ? r.error.message : String(r.stderr ?? "").trim() || `exit ${r.status}`}`);
  return r.stdout;
}

export function repositoryOf(checkout) {
  const top = runGit(checkout, ["rev-parse", "--show-toplevel"]).trim();
  const canonical = fs.realpathSync.native(top);
  const gitDir = runGit(canonical, ["rev-parse", "--absolute-git-dir"]).trim();
  const objectFormat = runGit(canonical, ["rev-parse", "--show-object-format"]).trim() || "sha1";
  const { commonDir } = sealedRepoInfo(canonical);
  return { checkout: canonical, gitDir, commonDir, objectFormat, key: repoKey(keyPath(canonical)) };
}

export function resolveCommit(checkout, rev = "HEAD") {
  const name = String(rev);
  if (!name || name.startsWith("-") || name.includes("\0")) throw new SnapshotError("refused", `revision ${JSON.stringify(name)} is not a commit`, "unknown-revision");
  const r = discoveryRun(checkout, ["rev-parse", "--verify", "--quiet", `${name}^{commit}`]);
  if (r.error) throw new SnapshotError("error", `git rev-parse ${name}: ${r.error.message}`);
  if (r.status === 1) throw new SnapshotError("refused", `revision ${JSON.stringify(name)} is not a commit in ${checkout}`, "unknown-revision");
  if (r.status !== 0) throw new SnapshotError("error", `git rev-parse ${name}: ${String(r.stderr ?? "").trim() || `exit ${r.status}`}`);
  const commit = r.stdout.trim();
  const tree = runGit(checkout, ["rev-parse", "--verify", "--quiet", `${commit}^{tree}`]).trim();
  return { commit, tree };
}

export const SNAPSHOT_PROOF_COUNTS = { treeHashes: 0, verifyWalks: 0, residentProofs: 0, changedFileProofs: 0, changeSource: null };
export function noteChangeSource(reply) { if (typeof reply?.source === "string" && reply.source) SNAPSHOT_PROOF_COUNTS.changeSource = reply.source; return reply; }
export const snapshotProofLine = (changeSource) => `snapshot proof: tree-hashes=${SNAPSHOT_PROOF_COUNTS.treeHashes} verify-walks=${SNAPSHOT_PROOF_COUNTS.verifyWalks} resident-proofs=${SNAPSHOT_PROOF_COUNTS.residentProofs} changed-file-proofs=${SNAPSHOT_PROOF_COUNTS.changedFileProofs} change-source=${changeSource}`;

export function treeProvenByChanges({ reply, dir, tree, entries, objectFormat }) {
  const base = reply?.base;
  if (!base || base.tree !== tree) return false;
  if (!treeStandsAfterChanges({ dir, entries, changes: { changed: base.changed, renamed: base.renamed }, objectFormat }).ok) return false;
  SNAPSHOT_PROOF_COUNTS.changedFileProofs += 1;
  return true;
}
export function beginResidentProof(dir, { env = process.env, ask = serveRequest, waitMs = 8000 } = {}) {
  const root = path.dirname(path.resolve(dir));
  let r = noteChangeSource(ask({ op: "begin", dir }, { env, root }));
  if (Number.isInteger(r?.generation)) return r.generation;
  if (residentWaitFailed) return null;
  const until = Date.now() + waitMs;
  while (Date.now() < until) {
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200);
    r = noteChangeSource(ask({ op: "begin", dir }, { env }));
    if (Number.isInteger(r?.generation)) return r.generation;
  }
  residentWaitFailed = true;
  return null;
}
let residentWaitFailed = false;

export function snapshotTree({ checkout, dir, baseTree, repo = repositoryOf(checkout), indexStore = treeIndexStoreOf(dir) }) {
  SNAPSHOT_PROOF_COUNTS.treeHashes += 1;
  const once = (stored) => withSealedGit({ commonDir: repo.commonDir, objectFormat: repo.objectFormat, snapshot: dir }, (git) => {
    const index = path.join(git.T, "index");
    try {
      if (stored) fs.copyFileSync(stored, index); else git.ok(["read-tree", baseTree]);
      git.ok(["add", "-A"]);
      const id = git.ok(["write-tree"]).trim();
      if (!/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(id)) throw new SnapshotError("error", `git write-tree printed ${JSON.stringify(id)}`);
      if (indexStore) {
        try { const next = `${indexStore}.${process.pid}.tmp`; fs.copyFileSync(index, next); fs.renameSync(next, indexStore); } catch {  }
      }
      return id;
    } catch (e) {
      throw e instanceof SnapshotError ? e : new SnapshotError("error", e.message);
    }
  });
  if (indexStore && fs.existsSync(indexStore)) {
    try { const id = once(indexStore); if (id === baseTree) return id; } catch {  }
    try { fs.rmSync(indexStore, { force: true }); } catch {  }
  }
  return once(null);
}

export function treeIndexStoreOf(dir) {
  try {
    const resolved = path.resolve(dir);
    if (!/^[0-9a-f]{16}$/.test(path.basename(resolved))) return null;
    const root = snapshotRoot();
    return path.resolve(path.dirname(resolved)) === path.resolve(root) ? `${resolved}.tree-index` : null;
  } catch { return null; }
}

function pruneToTree(dir, entries, platform = process.platform, keepRoot = new Set(), keepDirs = new Set(), removedPaths = null) {
  const fold = platform === "darwin" || platform === "win32" ? (n) => n.toLowerCase() : (n) => n;
  const files = new Set(entries.map((e) => fold(e.path)));
  const dirs = new Set();
  for (const e of entries) { const parts = e.path.split("/"); for (let i = 1; i < parts.length; i++) dirs.add(fold(parts.slice(0, i).join("/"))); }
  for (const k of keepDirs) { const parts = k.split("/"); for (let i = 1; i < parts.length; i++) dirs.add(fold(parts.slice(0, i).join("/"))); }
  let removed = 0;
  const walk = (d, rel) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const r = rel ? `${rel}/${e.name}` : e.name;
      const p = path.join(d, e.name);
      if (e.isDirectory()) { if (keepDirs.has(fold(r))) continue; if (dirs.has(fold(r))) walk(p, r); else { fs.rmSync(p, { recursive: true, force: true }); removed++; removedPaths?.push(`${r}/`); } }
      else if (!files.has(fold(r)) && !(rel === "" && keepRoot.has(fold(r)))) { fs.unlinkSync(p); removed++; removedPaths?.push(r); }
    }
  };
  walk(dir, "");
  return removed;
}

export function treeEntries(checkout, commit) {
  const out = sealedGitOut(checkout, ["ls-tree", "-r", "-z", "--full-tree", commit]);
  const entries = [];
  for (const record of out.split("\0").filter(Boolean)) {
    const tab = record.indexOf("\t");
    const [mode, type, oid] = record.slice(0, tab).split(" ");
    const file = record.slice(tab + 1);
    const parts = file.split("/");
    if (!file || file.startsWith("/") || parts.some((p) => !p || p === "." || p === ".." || p.toLowerCase() === ".git") || /[\\:]/.test(file) && process.platform === "win32") {
      throw new SnapshotError("refused", `commit ${commit} has a path a snapshot cannot hold exactly: ${JSON.stringify(file)}`);
    }
    if (type === "commit" || mode === "160000") throw new SnapshotError("refused", `commit ${commit} has a gitlink at ${file}: a snapshot materialises files, not nested repositories (an exact snapshot of it cannot be made from the object database); nothing was written`, "gitlink");
    if (type !== "blob" || !(FILE_MODES.has(mode) || mode === LINK_MODE)) throw new SnapshotError("refused", `commit ${commit} has ${type} ${mode} at ${file}`);
    entries.push({ mode, oid, path: file });
  }
  return entries;
}

function refuseCaseCollisions(entries, commit, platform = process.platform) {
  if (platform !== "darwin" && platform !== "win32") return;
  const seen = new Map();
  for (const e of entries) {
    const parts = e.path.split("/");
    for (let i = 1; i <= parts.length; i++) {
      const p = parts.slice(0, i).join("/");
      const k = p.toLowerCase();
      const other = seen.get(k);
      if (other !== undefined && other !== p) throw new SnapshotError("refused", `commit ${commit} has ${JSON.stringify(other)} and ${JSON.stringify(p)}, which differ only in case`);
      seen.set(k, p);
    }
  }
}

const foldFor = (platform) => (platform === "darwin" || platform === "win32" ? (n) => n.toLowerCase() : (n) => n);

export const gateGitConfigBody = (originUrl) => `[remote "origin"]\n\turl = ${originUrl}\n`;

export function originUrlOf(checkout) {
  const r = spawnSync("git", ["config", "--get", "remote.origin.url"], { cwd: checkout, encoding: "utf8", maxBuffer: 1 << 20 });
  return r.error || r.status !== 0 ? "" : String(r.stdout ?? "").trim();
}

export function dependencyDirs(entries, platform = process.platform) {
  const fold = foldFor(platform);
  const dirOf = (p) => { const i = p.lastIndexOf("/"); return i < 0 ? "" : p.slice(0, i); };
  const holding = (name) => entries.filter((e) => e.path === name || e.path.endsWith(`/${name}`)).map((e) => dirOf(e.path)).filter((d) => !d.split("/").includes("node_modules"));
  const lockRoots = holding("pnpm-lock.yaml");
  const out = new Set();
  for (const member of holding("package.json")) {
    if (lockRoots.some((r) => r === "" || member === r || member.startsWith(`${r}/`))) out.add(fold(member ? `${member}/node_modules` : "node_modules"));
  }
  return out;
}

export function snapshotProblem(options) {
  const r = inspectSnapshot(options);
  return options.ledger !== undefined || options.admitNew ? r : r.problem;
}

const RESERVED_SEGMENTS = new Set(["target", ".right-release", ".git", "node_modules"]);

export function neutralIgnored(dir, paths) {
  if (!paths.length) return new Set();
  return withSealedGit({ snapshot: dir }, (git) => {
    const r = git.run(["check-ignore", "--no-index", "-z", "--stdin"], { input: `${paths.join("\0")}\0` });
    if (r.error) throw new SnapshotError("error", `git check-ignore: ${r.error.message}`);
    if (r.status !== 0 && r.status !== 1) throw new SnapshotError("error", `git check-ignore: ${String(r.stderr).trim() || `exit ${r.status}`}`);
    return new Set(String(r.stdout ?? "").split("\0").filter(Boolean));
  });
}

function sha256File(file) {
  const h = crypto.createHash("sha256");
  const fd = fs.openSync(file, "r");
  try {
    const buf = Buffer.allocUnsafe(1 << 20);
    for (let n; (n = fs.readSync(fd, buf, 0, buf.length, null)) > 0;) h.update(buf.subarray(0, n));
  } finally { fs.closeSync(fd); }
  return h.digest("hex");
}

function inspectSnapshot({ dir, entries, checkout, commit, platform = process.platform, originUrl, ledger, admitNew = false, staleDeps = null }) {
  const problem = (message) => ({ problem: message, admitted: [] });
  const ledgerMode = ledger !== undefined || admitNew === true;
  const fold = foldFor(platform);
  const candidates = [];
  const byKey = new Map(entries.map((e) => [fold(e.path), e]));
  const dirs = new Set();
  for (const e of entries) { const parts = e.path.split("/"); for (let i = 1; i < parts.length; i++) dirs.add(fold(parts.slice(0, i).join("/"))); }
  const deps = dependencyDirs(entries, platform);
  const shared = [];
  const depRoots = [];
  let realDir; let realCheckout = checkout;
  try { realDir = fs.realpathSync.native(dir); } catch (e) { return problem(`${dir} cannot be resolved: ${e.message}`); }
  try { realCheckout = fs.realpathSync.native(checkout); } catch {  }
  const resolves = (p) => { try { fs.realpathSync.native(p); return true; } catch { return false; } };
  const linkProblem = (rel, p) => {
    let real;
    try { real = fs.realpathSync.native(p); } catch { return `${rel} is a link that does not resolve (dangling or looping); it cannot be proven to stay inside the snapshot`; }
    if (inside(real, realCheckout)) return `${rel} is a link resolving into the editable checkout (${real})`;
    if (!inside(real, realDir)) return `${rel} is a link resolving outside the snapshot (${real})`;
    return null;
  };
  let linkTexts = null;
  const committedLinkText = (entry) => {
    if (!linkTexts) {
      const links = entries.filter((x) => x.mode === LINK_MODE);
      const blobs = links.length ? readBlobs(checkout, links.map((x) => x.oid)) : new Map();
      linkTexts = new Map(links.map((x) => [x.path, blobs.get(x.oid).toString("utf8")]));
    }
    return linkTexts.get(entry.path);
  };
  const gitConfigProblem = (rel, p) => {
    const names = fs.readdirSync(p);
    if (names.length !== 1 || names[0] !== "config") return `${rel} is not in the commit's tree (a .git directory may hold only the gate's config-only origin file)`;
    const config = path.join(p, "config");
    const s = lstat(config);
    const origin = originUrl ?? originUrlOf(checkout);
    if (!origin) return `${rel} is not in the commit's tree (the checkout has no origin, so the gate writes no .git/config)`;
    if (!s?.isFile() || fs.readFileSync(config, "utf8") !== gateGitConfigBody(origin)) return `${rel}/config is not in the commit's tree (it is not byte-equal to the gate's config-only file for this checkout's origin)`;
    return null;
  };
  const identityName = fold(SOURCE_IDENTITY_FILE);
  const identityProblem = (r, p) => {
    if (!commit) return `${r} is not in the commit's tree (the source-identity file is admitted only when the snapshot's commit is named)`;
    const s = lstat(p);
    if (!s?.isFile()) return `${r} is not in the commit's tree (it is not a regular file)`;
    if (s.nlink > 1n) return `${r} is not in the commit's tree and has ${s.nlink} hard links (the gate's source-identity file has one)`;
    if (platform !== "win32" && (Number(s.mode) & 0o111) !== 0) return `${r} is not in the commit's tree and is executable (the gate writes the source-identity file without an exec bit)`;
    let want;
    try { want = sourceIdentityBytes({ checkout, commit, entries }); }
    catch (e) { return `${r} is not in the commit's tree and the source identity of commit ${commit} cannot be recomputed to judge it: ${e.message}`; }
    if (!fs.readFileSync(p).equals(want)) return `${r} is not in the commit's tree and is not the gate's source identity for commit ${commit} (its bytes differ from the deterministic file)`;
    if (!neutralIgnored(dir, [r]).has(r)) return `${r} is the gate's source identity but the commit's own ignore rules do not ignore it, so it would change the tree id (add /${SOURCE_IDENTITY_FILE} to the commit's .gitignore)`;
    return null;
  };
  const fileProblem = (r, p, entry) => {
    const s = lstat(p);
    if (!s) return `${r} vanished while it was checked`;
    if (!s.isFile() && !s.isSymbolicLink()) return `${r} is not a regular file or a link`;
    if (s.nlink > 1n) shared.push({ r, dev: s.dev, ino: s.ino, nlink: s.nlink });
    const committedLink = entry.mode === LINK_MODE;
    if (s.isSymbolicLink() !== committedLink) return committedLink ? `${r} is a plain file, but the commit holds a link there (a file holding the link's text is not the link)` : `${r} is a link, but the commit holds a file there`;
    if (committedLink) {
      const want = committedLinkText(entry);
      const have = linkText(fs.readlinkSync(p));
      if (have !== want) return `${r} is a link to ${JSON.stringify(have)}, but the commit's link is to ${JSON.stringify(want)}`;
    } else if (platform !== "win32" && ((Number(s.mode) & 0o111) !== 0) !== (entry.mode === "100755")) {
      return `${r} has mode ${(Number(s.mode) & 0o777).toString(8)}, but the commit holds ${entry.mode === "100755" ? "an executable" : "a non-executable"} file`;
    }
    return null;
  };
  const reserved = (rel) => {
    const parts = rel.split("/").map(fold);
    const bad = parts.find((x) => RESERVED_SEGMENTS.has(x));
    if (bad !== undefined) return `${rel} is under ${JSON.stringify(bad)}, a reserved path no stage output may occupy (target/ is the checkout's output directory, .right-release holds right-release's, .git is the gate's config-only file, node_modules is allowed only as the pnpm roots' installed dependencies)`;
    if (fold(parts.at(-1)) === ".gitignore") return `${rel} is an ignore file the commit does not have: an untracked .gitignore would decide what counts as ignored`;
    return null;
  };
  const candidate = (p, rel) => {
    const bad = reserved(rel);
    if (bad) return bad;
    const s = lstat(p);
    if (!s) return `${rel} vanished while it was checked`;
    if (s.isSymbolicLink()) return `${rel} is a link: a link is never admitted to the stage-output ledger`;
    if (!s.isFile()) return `${rel} is not a regular file or a directory`;
    if (s.nlink > 1n) return `${rel} has ${s.nlink} hard links: a checkout edit made through another name for it would reach the build`;
    candidates.push({ path: rel, type: "file", size: Number(s.size), sha256: sha256File(p), execBit: platform !== "win32" && (Number(s.mode) & 0o111) !== 0 });
    return null;
  };
  const candidateDir = (p, rel) => {
    const bad = reserved(rel);
    if (bad) return bad;
    candidates.push({ path: rel, type: "dir", size: 0, sha256: null, execBit: false });
    for (const e of fs.readdirSync(p, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
      const r = `${rel}/${e.name}`;
      const q = path.join(p, e.name);
      const found = e.isSymbolicLink() ? `${r} is a link: a link is never admitted to the stage-output ledger` : e.isDirectory() ? candidateDir(q, r) : candidate(q, r);
      if (found) return found;
    }
    return null;
  };
  const walk = (d, rel, inDeps) => {
    const names = fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const e of names) {
      const r = rel ? `${rel}/${e.name}` : e.name;
      const p = path.join(d, e.name);
      const key = fold(r);
      let found = null;
      if (e.isSymbolicLink()) {
        found = linkProblem(r, p);
        if (found && inDeps && staleDeps && !resolves(p)) { staleDeps.push(inDeps); found = null; }
        if (!found && !inDeps) found = !byKey.has(key) ? (ledgerMode ? `${r} is a link the commit does not have: a link is never admitted to the stage-output ledger` : `${r} is not in the commit's tree (a link the commit does not have)`) : fileProblem(r, p, byKey.get(key));
      } else if (e.isDirectory()) {
        if (inDeps) found = walk(p, r, inDeps);
        else if (deps.has(key)) { depRoots.push(p); found = walk(p, r, p); }
        else if (dirs.has(key)) found = walk(p, r, false);
        else if (key === ".git") found = gitConfigProblem(r, p);
        else found = ledgerMode ? candidateDir(p, r) : `${r} is not in the commit's tree (a directory the commit does not have)`;
      } else if (!inDeps) found = !byKey.has(key) ? (rel === "" && key === identityName ? identityProblem(r, p) : ledgerMode ? candidate(p, r) : `${r} is not in the commit's tree`) : fileProblem(r, p, byKey.get(key));
      if (found) return found;
    }
    return null;
  };
  const sharedLinkProblem = () => {
    if (!shared.length) return null;
    const idOf = (s) => `${s.dev}:${s.ino}`;
    const counts = new Map(shared.map((x) => [idOf(x), 0n]));
    const names = new Set(shared.map((x) => fold(x.r.slice(x.r.lastIndexOf("/") + 1))));
    const scan = (d) => {
      for (const e of fs.readdirSync(d, { withFileTypes: true })) {
        const q = path.join(d, e.name);
        if (e.isSymbolicLink()) continue;
        if (e.isDirectory()) scan(q);
        else if (names.has(fold(e.name))) { const s = lstat(q); const id = s && idOf(s); if (id && counts.has(id)) counts.set(id, counts.get(id) + 1n); }
      }
    };
    for (const d of depRoots) scan(d);
    for (const x of shared) {
      const inside = counts.get(idOf(x));
      if (x.nlink !== 1n + inside) return `${x.r} has ${x.nlink} hard links and only ${inside} other name(s) for it are in the snapshot's installed dependencies: a checkout edit made through another name for it would reach the build`;
    }
    return null;
  };
  const found = walk(dir, "", false) ?? sharedLinkProblem();
  if (found || !ledgerMode) return { problem: found, admitted: [] };

  const held = new Map((ledger ?? []).map((e) => [fold(e.path), e]));
  const ignored = neutralIgnored(dir, candidates.map((c) => c.path));
  for (const d of candidates.filter((c) => c.type === "dir" && ignored.has(c.path) && !held.has(fold(c.path))).sort((a, b) => b.path.length - a.path.length)) {
    if (!candidates.some((c) => c !== d && c.path.startsWith(`${d.path}/`))) candidates.splice(candidates.indexOf(d), 1);
  }
  const seen = new Map(candidates.map((c) => [fold(c.path), c]));
  for (const [key, want] of held) {
    const have = seen.get(key);
    if (!have) return problem(`${want.path} is a ledger entry (recorded at the end of an earlier stage) and is missing`);
    if (have.type !== want.type || have.size !== want.size || have.sha256 !== want.sha256 || have.execBit !== want.execBit) {
      return problem(`${want.path} is a ledger entry and changed since it was recorded (${want.type} ${want.size} bytes sha256 ${want.sha256}${want.execBit ? " executable" : ""} was recorded; ${have.type} ${have.size} bytes sha256 ${have.sha256}${have.execBit ? " executable" : ""} is here)`);
    }
  }
  const parents = new Set();
  for (const e of held.values()) { const parts = e.path.split("/"); for (let i = 1; i < parts.length; i++) parents.add(fold(parts.slice(0, i).join("/"))); }
  for (const c of candidates) {
    const key = fold(c.path);
    if (!held.has(key) && !(c.type === "dir" && parents.has(key)) && !admitNew) return problem(`${c.path} is not in the commit's tree and not in the stage-output ledger (new stage outputs are admitted only at the end of a stage)`);
  }
  for (const d of candidates.filter((c) => c.type === "dir" && !ignored.has(c.path)).sort((a, b) => b.path.length - a.path.length)) {
    const below = candidates.filter((c) => c.path.startsWith(`${d.path}/`));
    if (below.every((c) => ignored.has(c.path))) ignored.add(d.path);
  }
  for (const c of candidates) if (!ignored.has(c.path)) return problem(`${c.path} is not in the commit's tree and is not ignored by the commit's own ignore rules (the checkout's info/exclude and global excludes do not count)`);
  return { problem: null, admitted: [...candidates].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0)) };
}

function blobId(content, objectFormat) {
  const h = crypto.createHash(objectFormat === "sha256" ? "sha256" : "sha1");
  h.update(`blob ${content.length}\0`);
  h.update(content);
  return h.digest("hex");
}

function readBlobs(checkout, oids) {
  const blobs = new Map();
  const unique = [...new Set(oids)];
  for (let i = 0; i < unique.length; i += 2000) {
    const chunk = unique.slice(i, i + 2000);
    const out = sealedGitOut(checkout, ["cat-file", "--batch"], { input: `${chunk.join("\n")}\n`, binary: true });
    let at = 0;
    for (const oid of chunk) {
      const nl = out.indexOf(0x0a, at);
      const header = out.subarray(at, nl).toString("utf8").split(" ");
      if (header[0] !== oid || header[1] !== "blob") throw new SnapshotError("error", `git cat-file answered ${JSON.stringify(header.join(" "))} for ${oid}`);
      const size = Number(header[2]);
      blobs.set(oid, out.subarray(nl + 1, nl + 1 + size));
      at = nl + 1 + size + 1;
    }
  }
  return blobs;
}

const inside = (child, parent) => isInside(child, parent, path);
const lstat = (p) => { try { return fs.lstatSync(p, { bigint: true }); } catch (e) { if (e.code === "ENOENT" || e.code === "ENOTDIR") return null; throw e; } };
const statKey = (s) => `${s.size}:${s.mtimeNs}:${s.ctimeNs}:${s.ino}`;

let heldLockFile = null;
const childrenDirOf = (lockFile) => `${lockFile}.children`;
export const LOCK_CHILDREN_ENV = "RIGHTKIT_SNAPSHOT_LOCK_CHILDREN";
export function recordLockChild(child, { platform = process.platform, env = process.env } = {}) {
  const dir = heldLockFile ? childrenDirOf(heldLockFile) : (typeof env?.[LOCK_CHILDREN_ENV] === "string" && path.isAbsolute(env[LOCK_CHILDREN_ENV]) ? env[LOCK_CHILDREN_ENV] : null);
  if (!dir || platform === "win32" || !child || !Number.isInteger(child.pid) || child.pid <= 0) return child;
  const file = path.join(dir, `group-${child.pid}.json`);
  try { fs.mkdirSync(dir, { recursive: true, mode: 0o700 }); fs.writeFileSync(file, JSON.stringify({ group: child.pid, by: process.pid, at: new Date().toISOString() }), { mode: 0o600 }); }
  catch (error) { try { process.kill(-child.pid, "SIGKILL"); } catch {  } throw new SnapshotError("error", `the snapshot lock's child record ${file} cannot be written (${error.message}); a stop was sent to its group and is not confirmed`); }
  const forget = () => {
    try { process.kill(-child.pid, 0); return; } catch (e) { if (e?.code !== "ESRCH") return; }
    try { fs.rmSync(file, { force: true }); } catch {  }
  };
  if (typeof child.once === "function") child.once("exit", forget);
  return child;
}
export const WINDOWS_JOB_SCHEMA = "rightkit.snapshot-lock-job/1";
const windowsJobName = (token) => `Local\\RightKitSnapshotLock-${token}`;
const holderNameOf = (token) => `job-holder-${crypto.createHash("sha256").update(String(token)).digest("hex").slice(0, 16)}.json`;
const HOLDER_NAME = /^job-holder-[0-9a-f]{16}\.json$/;
const jobRecordOf = (lockFile) => path.join(childrenDirOf(lockFile), "job.json");
const JOB_TYPE = `Add-Type @"
using System; using System.Runtime.InteropServices;
public static class RkJob {
  [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr CreateJobObjectW(IntPtr a, string name);
  [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr OpenJobObjectW(uint access, bool inherit, string name);
  [DllImport("kernel32.dll", SetLastError=true)] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll", SetLastError=true)] public static extern bool AssignProcessToJobObject(IntPtr job, IntPtr proc);
  [DllImport("kernel32.dll", SetLastError=true)] public static extern bool QueryInformationJobObject(IntPtr job, int cls, byte[] info, int len, IntPtr ret);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll", SetLastError=true)] public static extern bool IsProcessInJob(IntPtr proc, IntPtr job, out bool result);
  [DllImport("kernel32.dll")] public static extern IntPtr GetCurrentProcess();
  public static int Active(IntPtr job) { var b = new byte[48]; if (!QueryInformationJobObject(job, 1, b, 48, IntPtr.Zero)) return -1; return BitConverter.ToInt32(b, 40); }
}
"@`;
const psString = (s) => `'${String(s).replace(/'/g, "''")}'`;
export function windowsJobHolderScript({ name, pid, file }) {
  return [
    "$ErrorActionPreference = 'Stop'",
    "try { Remove-Item -LiteralPath $PSCommandPath -Force } catch { }",
    JOB_TYPE,
    `$name = ${psString(name)}; $gate = [uint32]${Number(pid)}; $file = ${psString(file)}`,
    `function Put($o) { $o.schema = '${WINDOWS_JOB_SCHEMA}'; $o.holder = $PID; $o.at = (Get-Date).ToUniversalTime().ToString('o'); $tmp = "$file.$PID.tmp"; [IO.File]::WriteAllText($tmp, ($o | ConvertTo-Json -Compress)); Move-Item -Force -LiteralPath $tmp -Destination $file }`,
    "try {",
    "  $h = [RkJob]::CreateJobObjectW([IntPtr]::Zero, $name); $e = [Runtime.InteropServices.Marshal]::GetLastWin32Error()",
    "  if ($h -eq [IntPtr]::Zero) { throw \"CreateJobObject failed ($e)\" }",
    "  if ($e -eq 183) { throw \"job $name already exists\" }",
    "  $p = [RkJob]::OpenProcess(0x0101, $false, $gate); if ($p -eq [IntPtr]::Zero) { throw \"OpenProcess $gate failed ($([Runtime.InteropServices.Marshal]::GetLastWin32Error()))\" }",
    "  if (-not [RkJob]::AssignProcessToJobObject($h, $p)) { throw \"AssignProcessToJobObject failed ($([Runtime.InteropServices.Marshal]::GetLastWin32Error()))\" }",
    "  [RkJob]::CloseHandle($p) | Out-Null",
    "  Put @{ state = 'holding'; job = $name }",
    "} catch { Put @{ state = 'failed'; job = $name; why = \"$_\" }; exit 1 }",
    "$query = \"$file.query\"; $ack = \"$file.ack\"; $answered = ''",
    "function Answer { try { $q = [IO.File]::ReadAllText($query) | ConvertFrom-Json; $n = [string]$q.nonce; if ($n -notmatch '^[0-9a-f]{32,128}$' -or $n -eq $script:answered) { return }; $c = [RkJob]::Active($h); $o = @{ schema = '" + WINDOWS_JOB_SCHEMA + "'; job = $name; nonce = $n; active = $c; holder = $PID; at = (Get-Date).ToUniversalTime().ToString('o') }; $tmp = \"$ack.$PID.tmp\"; [IO.File]::WriteAllText($tmp, ($o | ConvertTo-Json -Compress)); Move-Item -Force -LiteralPath $tmp -Destination $ack; $script:answered = $n } catch { } }",
    "while ($true) { if ([IO.File]::Exists($query)) { Answer }; if ([RkJob]::Active($h) -eq 0) { Put @{ state = 'drained'; job = $name }; exit 0 }; Start-Sleep -Milliseconds 50 }",
  ].join("\n");
}
export const windowsSelfCheckScript = (name) => [
  "$ErrorActionPreference = 'Stop'", JOB_TYPE,
  `$j = [RkJob]::OpenJobObjectW(0x0004, $false, ${psString(name)}); if ($j -eq [IntPtr]::Zero) { 'ERR:' + [Runtime.InteropServices.Marshal]::GetLastWin32Error(); exit 0 }`,
  "$in = $false; if (-not [RkJob]::IsProcessInJob([RkJob]::GetCurrentProcess(), $j, [ref]$in)) { 'ERR:' + [Runtime.InteropServices.Marshal]::GetLastWin32Error(); exit 0 }",
  "if ($in) { 'IN' } else { 'OUT' }",
].join("\n");
export const windowsJobProbeScript = (name) => [
  "$ErrorActionPreference = 'Stop'", JOB_TYPE,
  `$j = [RkJob]::OpenJobObjectW(0x0004, $false, ${psString(name)}); if ($j -eq [IntPtr]::Zero) { 'GONE:' + [Runtime.InteropServices.Marshal]::GetLastWin32Error(); exit 0 }`,
  "'ACTIVE:' + [RkJob]::Active($j)",
].join("\n");
const readJson = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8").replace(/^﻿/, "")); } catch { return null; } };
const sleepMs = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
export const windowsJobOps = {
  startHolder(scriptFile) { spawnDetachedViaCmd(scriptFile); },
  selfCheck(name) {
    const r = spawnSync("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(windowsSelfCheckScript(name), "utf16le").toString("base64")], { encoding: "utf8", timeout: 60_000, windowsHide: true });
    const out = String(r.stdout ?? "").trim();
    if (r.error || r.status !== 0 || !/^(IN|OUT)$/m.test(out)) throw new Error(`the containment self-check gave no answer (${r.error?.message ?? out.slice(0, 120)})`);
    return /^IN$/m.test(out) ? "IN" : "OUT";
  },
  jobActive(name) {
    const r = spawnSync("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(windowsJobProbeScript(name), "utf16le").toString("base64")], { encoding: "utf8", timeout: 60_000, windowsHide: true });
    const out = String(r.stdout ?? "").trim(); const gone = /^GONE:(\d+)$/m.exec(out); const active = /^ACTIVE:(\d+)$/m.exec(out);
    if (r.error || r.status !== 0 || (!gone && !active)) throw new Error(`Windows gave no answer about the job (${r.error?.message ?? out.slice(0, 120)})`);
    if (gone) { if (Number(gone[1]) !== 2) throw new Error(`the job could not be opened (Windows error ${gone[1]})`); return { exists: false }; }
    return { exists: true, active: Number(active[1]) };
  },
  sleep: sleepMs,
  bootTime() {
    const r = spawnSync("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from("'BOOT:' + ([DateTimeOffset](Get-CimInstance Win32_OperatingSystem).LastBootUpTime).ToUnixTimeMilliseconds()", "utf16le").toString("base64")], { encoding: "utf8", timeout: 60_000, windowsHide: true });
    const m = /BOOT:(\d+)/.exec(String(r.stdout ?? ""));
    if (r.error || r.status !== 0 || !m) throw new Error(`cannot read the boot time (${r.error?.message ?? String(r.stderr ?? "").trim().slice(0, 120)})`);
    return Number(m[1]);
  },
};
function spawnDetachedViaCmd(scriptFile) {
  const child = spawnAsyncDefault("cmd.exe", ["/d", "/c", "start", "\"\"", "/b", "powershell.exe", "-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", scriptFile], { stdio: "ignore", windowsHide: true });
  child.unref?.();
}
export function containLockHolder(lockFile, token, { ops = windowsJobOps, pid = process.pid, timeoutMs = 60_000 } = {}) {
  const dir = childrenDirOf(lockFile); const holder = holderNameOf(token); const file = path.join(dir, holder); const name = windowsJobName(token);
  fs.mkdirSync(dir, { recursive: true });
  const script = `${file}.ps1`;
  for (const f of [script, file, `${file}.query`, `${file}.ack`, jobRecordOf(lockFile)]) fs.rmSync(f, { force: true });
  fs.writeFileSync(script, windowsJobHolderScript({ name, pid, file }), { flag: "wx" });
  try {
    ops.startHolder(script);
    const until = Date.now() + timeoutMs;
    for (;;) {
      const state = readJson(file);
      if (state?.schema === WINDOWS_JOB_SCHEMA && state.job === name && state.state === "holding") break;
      if (state?.schema === WINDOWS_JOB_SCHEMA && state.job === name && state.state === "failed") throw new Error(`the job holder could not contain the gate: ${state.why}`);
      if (Date.now() > until) throw new Error(`the job holder did not report within ${timeoutMs} ms`);
      ops.sleep(50);
    }
  } finally { fs.rmSync(script, { force: true }); }
  if (ops.selfCheck(name) !== "IN") throw new Error(`the gate is not contained by its job ${name} (self-check OUT: its parent's job lets children leave silently); refused before any work ran`);
  const record = { schema: WINDOWS_JOB_SCHEMA, job: name, holder, contained: true, at: Date.now() };
  fs.writeFileSync(jobRecordOf(lockFile), JSON.stringify(record));
  return record;
}
export const RELEASE_COUNT_MS = 30_000;
export function queryJobHolder(file, { job, timeoutMs = 5000, sleep = sleepMs } = {}) {
  if (typeof job !== "string" || !job) throw new Error("a fresh count needs the job it is about");
  const nonce = crypto.randomBytes(16).toString("hex"); const query = `${file}.query`; const ack = `${file}.ack`;
  fs.rmSync(ack, { force: true });
  const tmp = `${query}.${crypto.randomUUID()}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify({ nonce }), { flag: "wx" });
  try { fs.renameSync(tmp, query); } finally { fs.rmSync(tmp, { force: true }); }
  try {
    const until = Date.now() + timeoutMs;
    for (;;) {
      const answer = readJson(ack);
      if (answer?.schema === WINDOWS_JOB_SCHEMA && answer.nonce === nonce && answer.job === job) {
        if (!Number.isInteger(answer.active) || answer.active < 0) throw new Error(`the job holder's answer carries no count`);
        return { active: answer.active };
      }
      const state = readJson(file);
      if (state?.schema === WINDOWS_JOB_SCHEMA && state.job === job && state.state === "drained") return { active: 0 };
      if (Date.now() > until) throw new Error(`the job holder did not answer a fresh count within ${timeoutMs} ms`);
      sleep(25);
    }
  } finally { for (const f of [query, ack]) { try { fs.rmSync(f, { force: true }); } catch {  } } }
}
export function windowsJobLive(lockFile, { self = 0, query = queryJobHolder, bootTime = () => windowsJobOps.bootTime(), probe = (name) => windowsJobOps.jobActive(name) } = {}) {
  let record = null;
  try { record = JSON.parse(fs.readFileSync(jobRecordOf(lockFile), "utf8")); } catch (e) { if (e?.code === "ENOENT") return []; return [`job record unreadable (${e?.code ?? e?.message})`]; }
  if (record?.schema !== WINDOWS_JOB_SCHEMA || typeof record.job !== "string" || typeof record.holder !== "string" || !HOLDER_NAME.test(record.holder)) return ["job record malformed"];
  if (record.contained !== true) return [`job ${record.job} did not contain its holder's children: their end cannot be proven`];
  if (self === 0 && Number.isFinite(record.at)) {
    let boot = null; try { boot = bootTime(); } catch { boot = null; }
    if (Number.isFinite(boot) && boot > record.at) return [];
  }
  const file = path.join(childrenDirOf(lockFile), record.holder);
  const state = readJson(file);
  if (state?.schema === WINDOWS_JOB_SCHEMA && state.job === record.job && state.state === "drained") return [];
  try { const { active } = query(file, { job: record.job }); return active - self > 0 ? [`job ${record.job} (${active - self} process(es))`] : []; }
  catch (e) {
    if (self === 0) {
      try { const seen = probe(record.job); if (!seen.exists || seen.active === 0) return []; return [`job ${record.job} (${seen.active} process(es); its holder is gone)`]; }
      catch (p) { return [`job ${record.job} unknown (${e.message}; ${p.message})`]; }
    }
    return [`job ${record.job} unknown (${e.message})`];
  }
}

export function liveLockChildren(lockFile, { kill = (pid, sig) => process.kill(pid, sig), readdir = (d) => fs.readdirSync(d), platform = process.platform, self = 0, windowsJob = windowsJobLive } = {}) {
  if (platform === "win32") return windowsJob(lockFile, { self });
  let names = [];
  try { names = readdir(childrenDirOf(lockFile)).filter((n) => /^group-\d+\.json$/.test(n)); }
  catch (e) { return e?.code === "ENOENT" ? [] : [`unreadable (${e?.code ?? e?.message ?? "unknown error"})`]; }
  const live = [];
  for (const n of names) {
    const group = Number(n.slice("group-".length, -".json".length));
    try { kill(-group, 0); live.push(group); } catch (e) { if (e?.code !== "ESRCH") live.push(group); }
  }
  return live;
}

const LOCK_RUN_SCHEMA = "rightkit.snapshot-lock-run/1";
const runRecordOf = (lockFile) => path.join(childrenDirOf(lockFile), "run.json");
const coHolderLockPath = (lockFile, token) => `${lockFile.slice(0, -5)}.${token}.lock`;
function isCoHolderLockFile(candidate, primaryLockFile) {
  if (!primaryLockFile.endsWith(".lock")) return false;
  const dir = path.dirname(primaryLockFile);
  if (path.dirname(candidate) !== dir) return false;
  const base = path.basename(primaryLockFile, ".lock");
  const name = path.basename(candidate);
  if (!name.startsWith(`${base}.`) || !name.endsWith(".lock") || name === `${base}.lock`) return false;
  const middle = name.slice(base.length + 1, -5);
  return /^[A-Za-z0-9_-]+$/.test(middle);
}
function siblingCoLocks(primaryLockFile) {
  const dir = path.dirname(primaryLockFile);
  let names = [];
  try { names = fs.readdirSync(dir); } catch { return []; }
  return names.map((n) => path.join(dir, n)).filter((p) => isCoHolderLockFile(p, primaryLockFile)).sort();
}
function writeLockRun(lockFile, token, run) {
  const dir = childrenDirOf(lockFile); fs.mkdirSync(dir, { recursive: true });
  const tmp = path.join(dir, `run.${crypto.randomUUID()}.tmp`);
  fs.writeFileSync(tmp, JSON.stringify({ schema: LOCK_RUN_SCHEMA, token, pid: process.pid, kind: String(run.kind), commit: run.commit ?? null, at: new Date().toISOString() }), { flag: "wx", mode: 0o600 });
  try { fs.renameSync(tmp, runRecordOf(lockFile)); } finally { fs.rmSync(tmp, { force: true }); }
}
export function lockHolderRun(lockFile, raw = null) {
  let holder = null;
  try { holder = JSON.parse(raw ?? fs.readFileSync(lockFile, "utf8")); } catch { return null; }
  if (!holder || typeof holder.token !== "string" || !holder.token) return null;
  let run = null;
  try { run = JSON.parse(fs.readFileSync(runRecordOf(lockFile), "utf8")); } catch { run = null; }
  const mine = run?.schema === LOCK_RUN_SCHEMA && run.token === holder.token && typeof run.kind === "string" && run.kind;
  const kind = (typeof holder.kind === "string" && holder.kind) ? holder.kind : (mine ? run.kind : null);
  return { pid: holder.pid ?? null, commit: holder.commit ?? (mine ? run.commit : null) ?? null, token: holder.token, kind, at: holder.startedAt ?? (mine ? run.at : null) ?? null };
}

export function acquireSnapshotLock(lockFile, hooks = {}, { body: seamBody = null, judge = null, run = null, platform = process.platform, windowsOps = windowsJobOps, identityOf = (pid) => processIdentity(pid, { platform: process.platform, spawnSync: (c, a, o) => spawnSync(c, a, o), memoSelf: true }) } = {}) {
  let birth = null; if (!seamBody) { try { birth = identityOf(process.pid) ?? null; } catch { birth = null; } }
  const baseBody = seamBody ?? { pid: process.pid, host: os.hostname(), startedAt: new Date().toISOString(), token: crypto.randomUUID(), ...(typeof birth === "string" && birth ? { birth } : {}) };
  const bodyObj = run && typeof run.kind === "string" && run.kind
    ? { ...baseBody, kind: String(run.kind), ...(run.commit ? { commit: run.commit } : {}) }
    : baseBody;
  const body = JSON.stringify(bodyObj);
  const heldAt = (targetFile) => { try { return fs.readFileSync(targetFile, "utf8") === body; } catch { return false; } };
  const busy = (why) => new SnapshotError("busy", why);
  const publish = (target, text) => {
    const tmp = `${target}.${crypto.randomUUID()}.tmp`;
    fs.writeFileSync(tmp, text, { flag: "wx", mode: 0o600 });
    try { fs.linkSync(tmp, target); return true; }
    catch (e) { if (e.code === "EEXIST") return false; throw new SnapshotError("error", `cannot create ${target}: ${e.message}`); }
    finally { fs.rmSync(tmp, { force: true }); }
  };
  const createAt = (targetFile, { coHeld = false } = {}) => {
    if (!publish(targetFile, body)) return false;
    if (!heldAt(targetFile)) throw busy(`snapshot lock ${targetFile} was replaced by another process`);
    if (run && typeof run.kind === "string" && run.kind) {
      try { writeLockRun(targetFile, bodyObj.token, run); }
      catch (error) { try { fs.rmSync(childrenDirOf(targetFile), { recursive: true, force: true }); } catch {  } fs.rmSync(targetFile, { force: true }); throw new SnapshotError("error", `snapshot lock ${targetFile}: this run's kind could not be recorded (${error.message}); the lock was not kept`); }
    }
    if (platform === "win32") {
      try { containLockHolder(targetFile, bodyObj.token, { ops: windowsOps }); }
      catch (error) { try { fs.rmSync(childrenDirOf(targetFile), { recursive: true, force: true }); } catch {  } fs.rmSync(targetFile, { force: true }); throw new SnapshotError("error", `snapshot lock ${targetFile}: ${error.message}; the lock was not kept`); }
    }
    heldLockFile = targetFile;
    process.env[LOCK_CHILDREN_ENV] = childrenDirOf(targetFile);
    const release = () => {
      if (!heldAt(targetFile)) return;
      // A release is the one time the holder's count decides whether the lock goes, so a host under load (its job holder answering
      // after the 5 s every other count allows) does not leave this process's own lock held (pack26, 2026-12-02: a 28 s test, then busy).
      const patient = (file, o) => windowsJobLive(file, { ...o, query: (f, q) => (windowsOps.query ?? queryJobHolder)(f, { ...q, timeoutMs: RELEASE_COUNT_MS }) });
      let live = liveLockChildren(targetFile, { self: 1, platform, windowsJob: patient });
      // Windows counts a child that has just exited (git, its console host) in the job for a moment longer: count again
      // for a few seconds before leaving the lock behind.
      for (const end = Date.now() + 5000; live.length && platform === "win32" && Date.now() < end;) { sleepMs(50); live = liveLockChildren(targetFile, { self: 1, platform, windowsJob: patient }); }
      if (live.length) { release.kept = live.map(String); return; }
      try { fs.rmSync(childrenDirOf(targetFile), { recursive: true, force: true }); } catch {  }
      fs.rmSync(targetFile, { force: true });
      if (heldLockFile === targetFile) { heldLockFile = null; delete process.env[LOCK_CHILDREN_ENV]; }
    };
    release.held = () => heldAt(targetFile);
    release.lockFile = targetFile;
    release.token = bodyObj.token;
    if (coHeld) release.coHeld = true;
    return release;
  };
  const readAt = (targetFile) => { try { return fs.readFileSync(targetFile, "utf8"); } catch (e) { if (e.code === "ENOENT") return null; throw new SnapshotError("error", `cannot read ${targetFile}: ${e.message}`); } };
  const judgeStale = (observed, targetFile) => {
    let holder = null;
    try { holder = JSON.parse(observed); } catch { holder = null; }
    if (!holder || !Number.isInteger(holder.pid) || holder.pid <= 0 || holder.pid > 0x7fffffff) throw busy(`snapshot lock ${targetFile} cannot be read as a lock; remove it only if no sync is running`);
    const seam = typeof holder.identity === "string" ? parseIdentity(holder.identity) : null;
    if (seam) {
      if (seam.pid !== holder.pid || seam.platform !== process.platform) throw busy(`snapshot is held by ${holder.identity} for commit ${holder.commit}`);
    } else {
      if (typeof holder.host !== "string" || !holder.host) throw busy(`snapshot lock ${targetFile} cannot be read as a lock; remove it only if no sync is running`);
      if (holder.host !== os.hostname()) throw busy(`snapshot is held by pid ${holder.pid} on ${holder.host} since ${holder.startedAt}`);
    }
    let probe = null;
    try { process.kill(holder.pid, 0); } catch (k) { probe = k.code ?? String(k); }
    if (probe === null && seam) {
      let now = null; try { now = identityOf(holder.pid); } catch { now = null; }
      if (typeof now !== "string" || !now) throw busy(`snapshot lock holder pid ${holder.pid} is alive and its birth identity cannot be read to tell it from a reused pid (${holder.identity})`);
      if (now === holder.identity) return { live: true, holder: lockHolderRun(targetFile, observed), why: `snapshot is held by ${holder.identity} for commit ${holder.commit}` };
      probe = "ESRCH";
    }
    if (probe === null && typeof holder.birth === "string" && holder.birth) {
      let now = null; try { now = identityOf(holder.pid); } catch { now = null; }
      if (typeof now === "string" && now && now !== holder.birth) probe = "ESRCH";
    }
    if (probe === null) return { live: true, holder: lockHolderRun(targetFile, observed), why: `snapshot is held by pid ${holder.pid} since ${holder.startedAt}` };
    if (probe !== "ESRCH") throw busy(`snapshot lock holder pid ${holder.pid} cannot be proven gone (${probe})`);
    const groups = (hooks.liveChildren ?? liveLockChildren)(targetFile);
    if (groups.length) throw busy(`snapshot lock holder pid ${holder.pid} is gone, but process group(s) it started still run (${groups.join(", ")}); the lock is reclaimed once they end`);
    if (seam && (typeof judge !== "function" || judge(holder) !== true)) throw busy(`snapshot lock holder ${holder.identity} is gone, but the lock is reclaimed only on the broker's proof that every job of commit ${holder.commit} ended${typeof judge === "function" ? " (the broker gave no such proof)" : " (no broker proof is wired: GAP, reset plan section 3)"}`);
    return {
      live: false,
      reclaimed: seam
        ? { from: holder.identity, proof: `owner ${holder.identity} is gone and the broker showed the snapshot idle for commit ${holder.commit}` }
        : { from: `pid ${holder.pid}`, proof: `owner pid ${holder.pid} on ${holder.host} is gone (no process answers to it)` },
    };
  };
  const removeStaleAt = (targetFile, observed, { primary = false } = {}) => {
    if (primary) hooks.afterStaleRead?.();
    const reclaim = `${targetFile}.reclaim`;
    if (!publish(reclaim, body)) throw busy(`snapshot lock ${targetFile} is being reclaimed by another process (remove ${reclaim} only if no sync is running)`);
    try {
      if (primary) hooks.whileReclaiming?.();
      if (readAt(targetFile) !== observed) throw busy(`snapshot lock ${targetFile} changed before it could be reclaimed`);
      fs.rmSync(targetFile, { force: true });
      try { fs.rmSync(childrenDirOf(targetFile), { recursive: true, force: true }); } catch {  }
    } finally {
      fs.rmSync(reclaim, { force: true });
    }
  };
  const liveHolders = [];
  let primaryReclaimed = null;
  for (const targetFile of [lockFile, ...siblingCoLocks(lockFile)]) {
    const observed = readAt(targetFile);
    if (observed === null) continue;
    const res = judgeStale(observed, targetFile);
    if (res.live) { liveHolders.push({ file: targetFile, holder: res.holder, why: res.why }); continue; }
    removeStaleAt(targetFile, observed, { primary: targetFile === lockFile });
    if (targetFile === lockFile) primaryReclaimed = res.reclaimed;
  }
  if (liveHolders.length === 0) {
    const mine = createAt(lockFile, { coHeld: false });
    if (mine) {
      if (primaryReclaimed) mine.reclaimed = primaryReclaimed;
      return mine;
    }
    const raced = readAt(lockFile);
    if (raced === null) {
      const again = createAt(lockFile, { coHeld: false });
      if (again) { if (primaryReclaimed) again.reclaimed = primaryReclaimed; return again; }
      throw busy(`snapshot lock ${lockFile} was taken by another process`);
    }
    const res = judgeStale(raced, lockFile);
    if (!res.live) {
      removeStaleAt(lockFile, raced, { primary: true });
      const mineAfter = createAt(lockFile, { coHeld: false });
      if (!mineAfter) throw busy(`snapshot lock ${lockFile} was taken by another process`);
      mineAfter.reclaimed = res.reclaimed;
      return mineAfter;
    }
    liveHolders.push({ file: lockFile, holder: res.holder, why: res.why });
  }
  if (!run || typeof run.kind !== "string" || !run.kind) throw busy(liveHolders[0].why);
  for (const h of liveHolders) {
    const pidText = h.holder?.pid ?? "unknown";
    const commitText = h.holder?.commit ?? "unknown";
    const kindText = h.holder?.kind ?? "unknown";
    const who = `pid ${pidText}, commit ${commitText}, kind ${kindText}`;
    if (h.holder?.kind === String(run.kind)) {
      throw Object.assign(
        busy(`RK_RUN_LOCK_BUSY: snapshot lock is held by an active ${kindText} run (${who}); refusing immediate same-kind overlap`),
        { reason: "RK_RUN_LOCK_BUSY", sameKind: true, holder: h.holder, lockFile: h.file },
      );
    }
    if (!run.commit || !h.holder?.kind || !h.holder?.commit || h.holder.commit !== run.commit) {
      throw Object.assign(
        busy(`RK_RUN_LOCK_BUSY: snapshot lock is held by an active ${kindText} run (${who}); requested commit ${run.commit ?? "unknown"} cannot co-hold snapshot`),
        { reason: "RK_RUN_LOCK_BUSY", sameKind: false, holder: h.holder, lockFile: h.file },
      );
    }
  }
  const coFile = coHolderLockPath(lockFile, bodyObj.token);
  const coRelease = createAt(coFile, { coHeld: true });
  if (!coRelease) throw busy(`snapshot co-holder lock ${coFile} already exists`);
  return coRelease;
}

function readState(file) {
  try { const s = JSON.parse(fs.readFileSync(file, "utf8")); return s?.schema === STATE_SCHEMA ? s : null; } catch { return null; }
}
function writeState(file, state) {
  const tmp = `${file}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(state), { mode: 0o600 });
  fs.renameSync(tmp, file);
}

const linkText = (text) => (process.platform === "win32" ? text.replace(/\\/g, "/") : text);

function removeEntry(target) {
  const s = lstat(target);
  if (!s) return false;
  if (s.isDirectory()) fs.rmSync(target, { recursive: true, force: true }); else fs.unlinkSync(target);
  return true;
}

function linksUnder(dir) {
  const found = [];
  const walk = (d) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const p = path.join(d, e.name);
      if (e.isSymbolicLink()) found.push(p);
      else if (e.isDirectory()) walk(p);
    }
  };
  walk(dir);
  return found;
}

function exactCase(dir, rel, listing, platform = process.platform) {
  if (platform !== "darwin" && platform !== "win32") return 0;
  let at = dir; let fixed = 0;
  for (const part of rel.split("/")) {
    let names = listing.get(at);
    if (!names) { try { names = new Set(fs.readdirSync(at)); } catch { return fixed; } listing.set(at, names); }
    if (!names.has(part)) {
      const variant = [...names].find((n) => n.toLowerCase() === part.toLowerCase());
      if (variant === undefined) return fixed;
      const tmp = path.join(at, `.rk-case-${crypto.randomUUID()}`);
      fs.renameSync(path.join(at, variant), tmp);
      fs.renameSync(tmp, path.join(at, part));
      names.delete(variant); names.add(part);
      fixed++;
    }
    at = path.join(at, part);
  }
  return fixed;
}

function ensureParents(dir, file) {
  let at = dir;
  for (const part of path.relative(dir, path.dirname(file)).split(path.sep).filter(Boolean)) {
    at = path.join(at, part);
    const s = lstat(at);
    if (s?.isDirectory()) continue;
    if (s) removeEntry(at);
    fs.mkdirSync(at, { mode: 0o755 });
  }
}

function prepareSnapshotDir({ repo, root, managedRoot, device }) {
  guardRoot(root, managedRoot, { device });
  fs.mkdirSync(root, { recursive: true, mode: 0o700 });
  const rootStat = lstat(root);
  if (!rootStat?.isDirectory()) throw new SnapshotError("refused", `snapshot root ${root} is not a directory (a link is never followed)`);
  const dir = path.join(root, repo.key);
  if (inside(dir, repo.checkout) || inside(repo.checkout, dir)) throw new SnapshotError("refused", `snapshot ${dir} and checkout ${repo.checkout} overlap`);
  return { dir };
}

export function takeSnapshotLock({ checkout, root = snapshotRoot(), managedRoot = hostManagedRootFor(root), device, lock = {}, run = null } = {}) {
  const repo = repositoryOf(checkout);
  const { dir } = prepareSnapshotDir({ repo, root, managedRoot, device });
  return acquireSnapshotLock(`${dir}.lock`, {}, { body: lock.body ?? null, judge: lock.judge ?? null, run, ...(lock.identityOf ? { identityOf: lock.identityOf } : {}) });
}

export const lockView = (release) => ({ token: release.token, lockFile: release.lockFile, held: release.held, joined: true, ...(release.coHeld ? { coHeld: true } : {}) });

// ---- Per-snapshot staging lock (L5, NN-28) --------------------------------------------------------------------
// The snapshot lock (`<dir>.lock`) says who owns the snapshot for a run; co-holders of the same commit share it.
// Staging web assets, sidecars and the Windows identity writes INTO the snapshot, so two co-holders must not do it
// at once. This lock serializes those writes across processes. It is a sibling file of the snapshot directory,
// named so it can never be mistaken for a co-holder lock (`<key>.<token>.lock`) or a staging directory.
export const STAGING_LOCK_SUFFIX = ".staging.lck";
export const snapshotStagingLockFile = (snapshotRoot) => `${path.resolve(snapshotRoot)}${STAGING_LOCK_SUFFIX}`;
const heldStagingLocks = new Map();
const sleepSync = (ms) => { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Math.max(1, ms)); };
const sleepAsync = (ms) => new Promise((resolve) => setTimeout(resolve, Math.max(1, ms)));

function stagingHolderState(raw, { identityOf, kill }) {
  let holder = null;
  try { holder = JSON.parse(raw); } catch { holder = null; }
  if (!holder || !Number.isInteger(holder.pid) || holder.pid <= 0 || typeof holder.host !== "string" || !holder.host) return { unreadable: true };
  if (holder.host !== os.hostname()) return { live: true, holder };
  let probe = null;
  try { kill(holder.pid, 0); } catch (e) { probe = e.code ?? String(e); }
  if (probe === null && typeof holder.birth === "string" && holder.birth) {
    let now = null; try { now = identityOf(holder.pid); } catch { now = null; }
    if (typeof now === "string" && now && now !== holder.birth) probe = "ESRCH";
  }
  if (probe === null) return { live: true, holder };
  if (probe === "ESRCH") return { live: false, holder };
  return { live: true, holder, unprovable: probe };
}

function stagingLockAttempt(file, { identityOf, kill, reentrant = false }) {
  const held = heldStagingLocks.get(file);
  if (held && !reentrant) return { busy: {}, why: "held by this process", inProcess: true };
  if (held) {
    held.count += 1;
    let released = false;
    return { release: Object.assign(() => { if (released) return; released = true; held.count -= 1; if (held.count === 0) held.free(); }, { lockFile: file, token: held.token, held: () => heldStagingLocks.get(file) === held && held.owns() }) };
  }
  const token = crypto.randomUUID();
  let birth = null; try { birth = identityOf(process.pid) ?? null; } catch { birth = null; }
  const body = JSON.stringify({ schema: 1, pid: process.pid, host: os.hostname(), startedAt: new Date().toISOString(), token, ...(typeof birth === "string" && birth ? { birth } : {}) });
  const publishExclusive = (target) => {
    const tmp = `${target}.${crypto.randomUUID()}.tmp`;
    fs.writeFileSync(tmp, body, { flag: "wx", mode: 0o600 });
    try { fs.linkSync(tmp, target); return true; }
    catch (e) { if (e.code === "EEXIST") return false; throw new SnapshotError("error", `cannot create the staging lock ${target}: ${e.message}`); }
    finally { fs.rmSync(tmp, { force: true }); }
  };
  const read = (target) => { try { return fs.readFileSync(target, "utf8"); } catch (e) { if (e.code === "ENOENT") return null; throw new SnapshotError("error", `cannot read the staging lock ${target}: ${e.message}`); } };
  if (publishExclusive(file)) {
    const owns = () => read(file) === body;
    const entry = { count: 1, token, owns, free: () => { if (owns()) fs.rmSync(file, { force: true }); heldStagingLocks.delete(file); } };
    heldStagingLocks.set(file, entry);
    let released = false;
    return { release: Object.assign(() => { if (released) return; released = true; entry.count -= 1; if (entry.count === 0) entry.free(); }, { lockFile: file, token, held: () => heldStagingLocks.get(file) === entry && owns() }) };
  }
  const observed = read(file);
  if (observed === null) return { retry: true };
  const state = stagingHolderState(observed, { identityOf, kill });
  if (state.unreadable) throw new SnapshotError("busy", `the staging lock ${file} cannot be read as a lock; remove it only if no staging is running`);
  if (state.live) return { busy: state.holder, why: state.unprovable ? `holder pid ${state.holder.pid} cannot be proven gone (${state.unprovable})` : `held by pid ${state.holder.pid} on ${state.holder.host} since ${state.holder.startedAt}` };
  // The holder is gone: reclaim under an exclusive reclaim file so two newcomers never both remove and re-create it.
  const reclaim = `${file}.reclaim`;
  if (!publishExclusive(reclaim)) {
    const other = read(reclaim);
    const otherState = other === null ? null : stagingHolderState(other, { identityOf, kill });
    if (other !== null && (!otherState || otherState.unreadable || otherState.live === false)) { fs.rmSync(reclaim, { force: true }); return { retry: true }; }
    return { busy: {}, why: "being reclaimed by another process" };
  }
  try { if (read(file) === observed) fs.rmSync(file, { force: true }); }
  finally { fs.rmSync(reclaim, { force: true }); }
  return { retry: true, reclaimedFrom: `pid ${state.holder.pid}` };
}

// acquireSnapshotStagingLock(snapshotRoot, { timeoutMs = 600000, pollMs = 250, reentrant = false, sleep, identityOf, kill })
//   -> release()  (idempotent; also has .lockFile, .token, .held()). Blocks (synchronously) until the lock is free,
//   recovers a lock whose holder process is gone, and throws SnapshotError("busy") after timeoutMs. A second acquire of
//   the same snapshot inside this process throws busy at once (it would wait on itself forever) unless { reentrant: true },
//   which shares the one lock (freed by the last release): use it only for nested calls, never for concurrent tasks.
// acquireSnapshotStagingLockAsync(...) is the same without blocking the event loop (a concurrent in-process task waits its turn);
//   withSnapshotStagingLock(snapshotRoot, fn, opts) runs `fn` (sync or async) under the lock and always releases.
const stagingDeps = (o = {}) => ({ identityOf: o.identityOf ?? ((pid) => processIdentity(pid, { platform: process.platform, spawnSync: (c, a, op) => spawnSync(c, a, op), memoSelf: true })), kill: o.kill ?? ((pid, sig) => process.kill(pid, sig)), reentrant: o.reentrant === true });
const stagingTimeout = (file, last, ms) => new SnapshotError("busy", `the snapshot staging lock ${file} is ${last ?? "held"}; gave up after ${ms}ms (another run is staging into this snapshot)`);
export function acquireSnapshotStagingLock(snapshotRoot, { timeoutMs = 600000, pollMs = 250, sleep = sleepSync, ...o } = {}) {
  const file = snapshotStagingLockFile(snapshotRoot);
  const deps = stagingDeps(o);
  const start = Date.now();
  let last = null;
  for (;;) {
    const r = stagingLockAttempt(file, deps);
    if (r.release) return r.release;
    if (r.inProcess) throw new SnapshotError("busy", `the snapshot staging lock ${file} is already held by this process; pass { reentrant: true } for a nested acquire`);
    if (r.busy) last = r.why;
    if (Date.now() - start >= timeoutMs) throw stagingTimeout(file, last, timeoutMs);
    if (!r.retry) sleep(pollMs);
  }
}
export async function acquireSnapshotStagingLockAsync(snapshotRoot, { timeoutMs = 600000, pollMs = 250, sleep = sleepAsync, ...o } = {}) {
  const file = snapshotStagingLockFile(snapshotRoot);
  const deps = stagingDeps(o);
  const start = Date.now();
  let last = null;
  for (;;) {
    const r = stagingLockAttempt(file, deps);
    if (r.release) return r.release;
    if (r.busy) last = r.why;
    if (Date.now() - start >= timeoutMs) throw stagingTimeout(file, last, timeoutMs);
    if (!r.retry) await sleep(pollMs);
  }
}
export async function withSnapshotStagingLock(snapshotRoot, fn, opts = {}) {
  const release = await acquireSnapshotStagingLockAsync(snapshotRoot, opts);
  try { return await fn(); } finally { release(); }
}

// ---- Co-holder arriving while the primary is still syncing (L5, NN-28) -------------------------------------------
// The primary writes `<dir>.syncing` (naming the exact lock text it held) for the length of its sync and removes it in
// its finally. A co-holder that arrives mid-sync waits for the marker to go away, then proves the finished snapshot;
// a marker whose lock is no longer the live primary lock (the primary died) is stale and ignored.
const syncMarkerOf = (dir) => `${dir}.syncing`;
function primaryIsSyncing(dir) {
  let marker = null;
  try { marker = JSON.parse(fs.readFileSync(syncMarkerOf(dir), "utf8")); } catch { return false; }
  if (typeof marker?.lock !== "string" || !marker.lock) return false;
  try { return fs.readFileSync(`${dir}.lock`, "utf8") === marker.lock; } catch { return false; }
}
function awaitPrimarySync({ dir, stateFile, commit, tree, assertLockHeld, wait: { waitMs, graceMs, pollMs, sleep } }) {
  const start = Date.now();
  for (;;) {
    assertLockHeld();
    const syncing = primaryIsSyncing(dir);
    const prior = readState(stateFile);
    const synced = Boolean(prior && prior.commit === commit && prior.tree === tree);
    if (synced && !syncing) return { prior, stillSyncing: false };
    const elapsed = Date.now() - start;
    if (elapsed >= (syncing ? waitMs : graceMs)) return { prior, stillSyncing: syncing };
    sleep(pollMs);
  }
}


export function syncSnapshot({ checkout, rev = "HEAD", root = snapshotRoot(), managedRoot = hostManagedRootFor(root), device, now = () => Date.now(), lock = {}, resident = managedRoot ? serveRequest : null, coHoldWait = {} } = {}) {
  const coWait = { waitMs: 300000, graceMs: 2000, pollMs: 200, sleep: sleepSync, ...coHoldWait };
  const started = now();
  const repo = repositoryOf(checkout);
  const { commit, tree } = resolveCommit(repo.checkout, rev);
  const entries = treeEntries(repo.checkout, commit);
  refuseCaseCollisions(entries, commit);
  const { dir } = prepareSnapshotDir({ repo, root, managedRoot, device });
  const joined = lock.held ?? null;
  if (joined) {
    const validLock = joined.lockFile === `${dir}.lock` || (joined.coHeld === true && isCoHolderLockFile(joined.lockFile, `${dir}.lock`));
    if (typeof joined.held !== "function" || !validLock) throw new SnapshotError("error", `the snapshot lock ${joined.lockFile ?? "(none)"} is not the lock of ${dir}`);
    if (!joined.held()) throw new SnapshotError("busy", `snapshot lock ${joined.lockFile} is not held by this process`);
  }
  const release = joined ?? acquireSnapshotLock(`${dir}.lock`, {}, { body: lock.body ?? null, judge: lock.judge ?? null, ...(lock.identityOf ? { identityOf: lock.identityOf } : {}) });
  const assertLockHeld = () => { if (!release.held()) throw new SnapshotError("busy", `snapshot lock ${release.lockFile ?? `${dir}.lock`} is no longer held by this sync`); };
  let syncMarkerWritten = null;
  try {
    const stateFile = `${dir}.state.json`;
    if (joined?.coHeld === true) {
      // A co-holder never writes. It may arrive while the primary is still syncing: wait for that sync to finish
      // (bounded), then prove the finished snapshot. It never reads a half-synced tree or a state from before the sync.
      for (let attempt = 0; ; attempt += 1) {
        const { prior, stillSyncing } = awaitPrimarySync({ dir, stateFile, commit, tree, assertLockHeld, wait: coWait });
        if (stillSyncing) throw new SnapshotError("busy", `the primary holder of snapshot ${dir} is still syncing after ${coWait.waitMs}ms; the co-held run for commit ${commit} did not wait longer (retry once that sync ends)`);
        if (!prior || prior.commit !== commit || prior.tree !== tree) {
          throw new SnapshotError("mismatch", `snapshot ${dir} is not synced to commit ${commit} (state=${prior?.commit ?? "none"}) for co-held run`);
        }
        try { verifySnapshot({ checkout: repo.checkout, rev: commit, root, dir, managedRoot, device, resident, admitNew: true }); }
        catch (error) {
          // The primary began another sync between our state read and the verify: that is not a mismatch, wait again.
          if (attempt < 8 && error instanceof SnapshotError && primaryIsSyncing(dir)) continue;
          throw error;
        }
        assertLockHeld();
        return { schema: SNAPSHOT_SCHEMA, path: dir, repoKey: repo.key, commit, tree, written: 0, removed: 0, removedPaths: [], modesFixed: 0, unchanged: entries.length, linksRemoved: 0, hardLinksReplaced: 0, casesFixed: 0, coHeld: true, preservedDirs: [], preservedEntries: [], ms: now() - started };
      }
    }
    const prior = readState(stateFile);
    assertLockHeld();
    {
      let lockText = ""; try { lockText = fs.readFileSync(release.lockFile ?? `${dir}.lock`, "utf8"); } catch {  }
      const marker = syncMarkerOf(dir);
      fs.writeFileSync(marker, JSON.stringify({ schema: 1, pid: process.pid, commit, lock: lockText, at: new Date().toISOString() }), { mode: 0o600 });
      syncMarkerWritten = marker;
    }
    const existing = lstat(dir);
    if (existing && !existing.isDirectory()) removeEntry(dir);
    fs.mkdirSync(dir, { recursive: true, mode: 0o755 });
    const wanted = new Map(entries.map((e) => [e.path, e]));
    const cache = prior?.stat ?? {};
    let removed = 0, written = 0, modesFixed = 0, unchanged = 0, linksRemoved = 0, hardLinksReplaced = 0, casesFixed = 0;
    const caseListing = new Map();

    const realDir = fs.realpathSync.native(dir);
    if (inside(realDir, repo.checkout) || inside(repo.checkout, realDir)) throw new SnapshotError("refused", `snapshot ${realDir} and checkout ${repo.checkout} overlap`);
    const landsSafely = (p) => { let real; try { real = fs.realpathSync.native(p); } catch { return false; } return inside(real, realDir) && !inside(real, repo.checkout); };
    const parentSafe = (target) => {
      if (!landsSafely(path.dirname(target))) throw new SnapshotError("refused", `${path.relative(dir, target)}: its directory resolves out of the snapshot; nothing is written through it`);
    };

    const sweepLinks = (keep = new Set()) => {
      for (const link of linksUnder(dir)) if (!keep.has(link) && !landsSafely(link)) { removeEntry(link); linksRemoved++; }
    };

    assertLockHeld();
    sweepLinks();

    const need = [];
    const links = [];
    const nextStat = {};
    for (const e of entries) {
      const target = path.join(dir, ...e.path.split("/"));
      if (e.mode === LINK_MODE) { links.push(e); continue; }
      casesFixed += exactCase(dir, e.path, caseListing);
      ensureParents(dir, target);
      const s = lstat(target);
      if (s?.isFile() && s.nlink > 1n) hardLinksReplaced++;
      else if (s?.isFile()) {
        const known = cache[e.path];
        const same = known && known.oid === e.oid && known.stat === statKey(s) ? true : blobId(fs.readFileSync(target), repo.objectFormat) === e.oid;
        if (same) {
          const exec = (Number(s.mode) & 0o111) !== 0;
          if (process.platform !== "win32" && exec !== (e.mode === "100755")) { fs.chmodSync(target, e.mode === "100755" ? 0o755 : 0o644); modesFixed++; }
          else unchanged++;
          nextStat[e.path] = { oid: e.oid, stat: statKey(lstat(target)) };
          continue;
        }
      }
      need.push(e);
    }
    // Only the primary holder of the snapshot lock stages (a co-holder returned above), and that lock is reclaimed only once
    // its holder is proven gone: with it held here, every staging folder of this snapshot belongs to a sync that died.
    assertLockHeld();
    const stagingName = `${path.basename(dir)}.staging`;
    for (const e of fs.readdirSync(path.dirname(dir), { withFileTypes: true })) {
      if (e.isDirectory() && (e.name === stagingName || e.name.startsWith(`${stagingName}-`))) fs.rmSync(path.join(path.dirname(dir), e.name), { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    }
    const stagingRoot = `${dir}.staging-${release.token ?? crypto.randomUUID()}`;
    fs.rmSync(stagingRoot, { recursive: true, force: true });
    const staging = path.join(stagingRoot, crypto.randomUUID());
    fs.mkdirSync(staging, { recursive: true, mode: 0o700 });
    try {
      let serial = 0;
      for (let i = 0; i < need.length; i += BLOB_CHUNK) {
        const chunk = need.slice(i, i + BLOB_CHUNK);
        const blobs = readBlobs(repo.checkout, chunk.map((e) => e.oid));
        for (const e of chunk) {
          assertLockHeld();
          const target = path.join(dir, ...e.path.split("/"));
          ensureParents(dir, target);
          parentSafe(target);
          const s = lstat(target);
          if (s && !s.isFile()) removeEntry(target);
          const tmp = path.join(staging, String(serial++));
          fs.writeFileSync(tmp, blobs.get(e.oid), { mode: e.mode === "100755" ? 0o755 : 0o644 });
          if (process.platform !== "win32") fs.chmodSync(tmp, e.mode === "100755" ? 0o755 : 0o644);
          fs.renameSync(tmp, target);
          nextStat[e.path] = { oid: e.oid, stat: statKey(lstat(target)) };
          written++;
        }
      }
      assertLockHeld();
      const linkBlobs = readBlobs(repo.checkout, links.map((e) => e.oid));
      for (const e of links) {
        const target = path.join(dir, ...e.path.split("/"));
        const to = linkBlobs.get(e.oid).toString("utf8");
        if (path.isAbsolute(to) || path.win32.isAbsolute(to)) throw new SnapshotError("refused", `commit ${commit} links ${e.path} -> ${to}: an absolute link cannot stay inside the snapshot`);
        casesFixed += exactCase(dir, e.path, new Map());
        ensureParents(dir, target);
        parentSafe(target);
        const s = lstat(target);
        if (s?.isSymbolicLink() && linkText(fs.readlinkSync(target)) === to) { unchanged++; continue; }
        if (s) removeEntry(target);
        try { fs.symlinkSync(to, target); }
        catch (err) { throw new SnapshotError("error", `cannot create the link ${e.path} -> ${to}: ${err.code ?? err.message}${process.platform === "win32" ? " (Windows creates symbolic links only with Developer Mode or elevation; a commit holding a link cannot be synced without it)" : ""}`); }
        written++;
      }
      const unsafe = links.map((e) => e.path).filter((p) => !landsSafely(path.join(dir, ...p.split("/"))));
      if (unsafe.length) {
        for (const p of unsafe) removeEntry(path.join(dir, ...p.split("/")));
        throw new SnapshotError("refused", `commit ${commit} has links that do not land inside the snapshot: ${unsafe.join(", ")}`);
      }
      sweepLinks(new Set(links.map((e) => path.join(dir, ...e.path.split("/")))));
    } finally {
      fs.rmSync(staging, { recursive: true, force: true });
      try { fs.rmdirSync(stagingRoot); } catch {  }
    }

    assertLockHeld();
    let identityBytes = null;
    const identity = { file: SOURCE_IDENTITY_FILE, written: false, kept: false, reason: null };
    if (repo.objectFormat !== "sha1") identity.reason = `the repository's object format is ${repo.objectFormat}, and the source identity records SHA-1 ids`;
    else if (wanted.has(SOURCE_IDENTITY_FILE)) identity.reason = `the commit itself tracks ${SOURCE_IDENTITY_FILE}`;
    else {
      try { identityBytes = sourceIdentityBytes({ checkout: repo.checkout, commit, entries }); }
      catch (e) { throw new SnapshotError("error", `the source identity of commit ${commit} cannot be computed: ${e.message}`); }
    }
    const identityPath = path.join(dir, SOURCE_IDENTITY_FILE);
    const keepIdentity = (() => {
      if (!identityBytes) return false;
      const s = lstat(identityPath);
      return !!s?.isFile() && s.nlink === 1n && (process.platform === "win32" || (Number(s.mode) & 0o111) === 0) && fs.readFileSync(identityPath).equals(identityBytes);
    })();
    const keepGit = (() => {
      try {
        if (entries.some((e) => e.path === ".git" || e.path.startsWith(".git/"))) return false;
        const g = path.join(dir, ".git"); const st = lstat(g);
        if (!st?.isDirectory() || st.isSymbolicLink()) return false;
        const names = fs.readdirSync(g); if (names.length !== 1 || names[0] !== "config") return false;
        const c = lstat(path.join(g, "config")); if (!c?.isFile() || c.nlink !== 1n) return false;
        const origin = originUrlOf(repo.checkout);
        return Boolean(origin) && fs.readFileSync(path.join(g, "config"), "utf8") === gateGitConfigBody(origin);
      } catch { return false; }
    })();
    const keepDeps = dependencyDirs(entries, process.platform);
    if (keepGit) keepDeps.add(foldFor(process.platform)(".git"));
    const removedPaths = [];
    removed += pruneToTree(dir, entries, process.platform, keepIdentity ? new Set([foldFor(process.platform)(SOURCE_IDENTITY_FILE)]) : new Set(), keepDeps, removedPaths);
    if (identityBytes) {
      if (!neutralIgnored(dir, [SOURCE_IDENTITY_FILE]).has(SOURCE_IDENTITY_FILE)) {
        identity.reason = `the commit's own ignore rules do not ignore /${SOURCE_IDENTITY_FILE}; add it to the commit's .gitignore and no source identity is written to this snapshot until then`;
        if (keepIdentity) fs.unlinkSync(identityPath);
      } else if (keepIdentity) identity.kept = true;
      else {
        assertLockHeld();
        const stagingRoot2 = `${dir}.staging-${release.token ?? "identity"}`;
        const tmp = path.join(stagingRoot2, `identity-${crypto.randomUUID()}`);
        fs.mkdirSync(stagingRoot2, { recursive: true, mode: 0o700 });
        try {
          fs.writeFileSync(tmp, identityBytes, { mode: 0o644, flag: "wx" });
          if (process.platform !== "win32") fs.chmodSync(tmp, 0o644);
          fs.renameSync(tmp, identityPath);
          identity.written = true;
        } finally {
          fs.rmSync(tmp, { force: true });
          try { fs.rmdirSync(stagingRoot2); } catch {  }
        }
      }
    }

    assertLockHeld();
    let residentGeneration = resident ? beginResidentProof(dir, { ask: resident }) : null;
    const staleDeps = [];
    const preservedDirs = [];
    const inspectAfterSync = (staleList = staleDeps) => {
      const problem = snapshotProblem({ dir, entries, checkout: repo.checkout, commit, staleDeps: staleList });
      return { problem, admitted: [] };
    };
    let checked = inspectAfterSync(staleDeps);
    for (let round = 0; !checked.problem && staleDeps.length && round < 64; round += 1) {
      for (const depDir of new Set(staleDeps.splice(0))) {
        const st = fs.lstatSync(depDir, { throwIfNoEntry: false });
        if (!st) continue;
        if (!st.isDirectory() || !inside(depDir, dir)) throw new SnapshotError("mismatch", `snapshot ${dir}: the dependency directory ${depDir} holds a link that does not resolve and is not a real directory inside the snapshot`);
        fs.rmSync(depDir, { recursive: true, force: true });
        removed += 1; removedPaths.unshift(`${path.relative(dir, depDir).split(path.sep).join("/")}/ (an installed dependency directory holding a link that resolves nowhere)`);
      }
      residentGeneration = resident ? beginResidentProof(dir, { ask: resident }) : null;
      checked = inspectAfterSync(staleDeps);
    }
    if (!checked.problem && staleDeps.length) checked = inspectAfterSync(undefined);
    if (checked.problem) throw new SnapshotError("mismatch", `snapshot ${dir} is not exactly commit ${commit} after sync: ${checked.problem}`);
    const preservedEntries = (checked.admitted ?? []).filter((e) => e.type === "file");
    const actual = snapshotTree({ checkout: repo.checkout, dir, baseTree: tree, repo });
    if (actual !== tree) throw new SnapshotError("mismatch", `snapshot ${dir} is tree ${actual} after sync, not tree ${tree} of commit ${commit}`);
    if (residentGeneration !== null) resident({ op: "record", dir, tree, generation: residentGeneration });
    writeState(stateFile, { schema: STATE_SCHEMA, repo: repo.checkout, repoKey: repo.key, commit, tree, paths: [...wanted.keys()], stat: nextStat, syncedAt: new Date(now()).toISOString() });
    return { schema: SNAPSHOT_SCHEMA, path: dir, repoKey: repo.key, commit, tree, written, removed, removedPaths: removedPaths.slice(0, 8), modesFixed, unchanged, linksRemoved, hardLinksReplaced, casesFixed, identity, preservedDirs, preservedEntries, ms: now() - started };
  } finally {
    if (syncMarkerWritten) { try { fs.rmSync(syncMarkerWritten, { force: true }); } catch {  } }
    if (!joined) release();
    if (!joined && release.kept) console.error(`snapshot: the lock is kept, its holder still counts: ${release.kept.join(", ")}`);
  }
}

export function verifySnapshot({ checkout, rev = "HEAD", root = snapshotRoot(), dir, managedRoot = hostManagedRootFor(root), device, environment, ledger, admitNew, resident = serveRequest, changeProof = null } = {}) {
  const repo = repositoryOf(checkout);
  const { commit, tree } = resolveCommit(repo.checkout, rev);
  if (managedRoot) requireManagedRoot(managedRoot, { device });
  const at = dir ?? path.join(root, repo.key);
  if (path.resolve(path.dirname(at)) === path.resolve(root)) requirePrivateRoot(root, lstat(root));
  if (!lstat(at)?.isDirectory()) throw new SnapshotError("mismatch", `no snapshot directory at ${at}`);
  const nothingAdmitted = (ledger === undefined || (Array.isArray(ledger) && ledger.length === 0)) && environment === undefined;
  let residentGeneration = null;
  const c = noteChangeSource(typeof resident === "function" ? resident({ op: "check", dir: at, tree }, { root: path.dirname(path.resolve(at)) }) : null);
  if (nothingAdmitted && c?.clean === true) { SNAPSHOT_PROOF_COUNTS.residentProofs += 1; return { schema: SNAPSHOT_SCHEMA, path: at, repoKey: repo.key, commit, tree, ...(ledger !== undefined || admitNew ? { ledger: [] } : {}) }; }
  if (Number.isInteger(c?.generation)) residentGeneration = c.generation;
  const entries = treeEntries(repo.checkout, commit);
  // A stage close that rebuilt its ledger from the watcher's change list (`changeProof.generation`, the generation it read) needs no full walk
  // here: when nothing changed since that generation and the tracked paths stand after those changes, the ledger it hands in is the snapshot's
  // untracked content. Anything else (another generation, no change list, an environment check) takes the full walk below.
  if (changeProof && Number.isInteger(changeProof.generation) && c?.generation === changeProof.generation && Array.isArray(ledger) && environment === undefined
    && treeProvenByChanges({ reply: c, dir: at, tree, entries })) {
    resident({ op: "tree-record", dir: at, tree, generation: c.generation });
    return { schema: SNAPSHOT_SCHEMA, path: at, repoKey: repo.key, commit, tree, ledger };
  }
  const inspected = snapshotProblem({ dir: at, entries, checkout: repo.checkout, commit, ledger, admitNew });
  const extra = ledger !== undefined || admitNew ? inspected.problem : inspected;
  if (extra) throw new SnapshotError("mismatch", `the snapshot at ${at} is not exactly commit ${commit}${ledger !== undefined || admitNew ? " plus its stage-output ledger" : ""}: ${extra}`);
  const actual = treeProvenByChanges({ reply: c, dir: at, tree, entries }) ? tree : snapshotTree({ checkout: repo.checkout, dir: at, baseTree: tree, repo });
  if (actual !== tree) throw new SnapshotError("mismatch", `the snapshot at ${at} is tree ${actual}, not tree ${tree} of commit ${commit}`);
  if (residentGeneration !== null) resident({ op: ledger === undefined && admitNew !== true && environment === undefined ? "record" : "tree-record", dir: at, tree, generation: residentGeneration });
  if (environment !== undefined) {
    if (!environment || !/^[0-9a-f]{64}$/.test(String(environment.expected ?? "")) || typeof environment.compute !== "function") throw new SnapshotError("error", "verify with an environment needs { expected: <64 hex env digest>, compute: <function> }");
    let now;
    try { now = environment.compute({ checkout: repo.checkout, dir: at, commit, tree }); }
    catch (e) { throw new SnapshotError("error", `the environment digest of the snapshot at ${at} cannot be computed: ${e.message}`); }
    if (now !== environment.expected) throw new SnapshotError("mismatch", `the installed environment of the snapshot at ${at} changed: env=${now}, recorded env=${environment.expected}`);
  }
  return { schema: SNAPSHOT_SCHEMA, path: at, repoKey: repo.key, commit, tree, ...(environment !== undefined ? { env: environment.expected } : {}), ...(ledger !== undefined || admitNew ? { ledger: inspected.admitted } : {}) };
}

export function snapshotCommand(o, args, deps = {}) {
  const allowed = new Set(["--commit", "--verify", "--json", "--env"]);
  for (let i = 0; i < args.length; i++) {
    if (!allowed.has(args[i])) { o.err(`rightkit-gate: snapshot takes only --commit <rev>, --verify, --env <sha256> and --json, not ${JSON.stringify(args[i])}`); return 2; }
    if (args[i] === "--commit") { if (!args[i + 1] || args[i + 1].startsWith("--")) { o.err("rightkit-gate: snapshot --commit needs a revision"); return 2; } i++; }
    if (args[i] === "--env") { if (!/^[0-9a-f]{64}$/.test(args[i + 1] ?? "")) { o.err("rightkit-gate: snapshot --env needs the 64-hex digest `rightkit-gate env-digest --snapshot` printed"); return 2; } i++; }
  }
  const verify = args.includes("--verify");
  const envAt = args.indexOf("--env");
  if (envAt >= 0 && !verify) { o.err("rightkit-gate: snapshot --env only checks a snapshot: it needs --verify"); return 2; }
  if (envAt >= 0 && typeof deps.environmentDigest !== "function") { o.err("rightkit-gate: snapshot --env cannot compute the environment digest in this process"); return 2; }
  const i = args.indexOf("--commit");
  const rev = i >= 0 ? args[i + 1] : "HEAD";
  let code = 2;
  try {
    const platform = o.platform ?? process.platform;
    const root = o.snapshotRoot ?? snapshotRoot({ platform, env: o.env, ...(o.home ? { home: o.home } : {}), ...(o.configFile ? { configFile: o.configFile } : {}) });
    const managedRoot = o.managedRoot !== undefined ? o.managedRoot : hostManagedRootFor(root, { platform });
    guardRoot(root, managedRoot, { device: o.device });
    let lock = {};
    if (!verify && typeof deps.lockFor === "function") {
      const taken = deps.lockFor({ checkout: o.cwd, commit: resolveCommit(repositoryOf(o.cwd).checkout, rev).commit, root });
      if (taken?.refusal) { o.err(taken.refusal); return 1; }
      lock = taken?.lock ?? {};
    }
    const r = verify ? verifySnapshot({ checkout: o.cwd, rev, root, managedRoot, device: o.device, ...(envAt >= 0 ? { environment: { expected: args[envAt + 1], compute: deps.environmentDigest } } : {}) })
      : syncSnapshot({ checkout: o.cwd, rev, root, managedRoot, device: o.device, lock: { body: lock.body ?? null, judge: lock.judge ?? null, ...(lock.identityOf ? { identityOf: lock.identityOf } : {}) } });
    if (args.includes("--json")) o.out(JSON.stringify(r));
    else o.out(`rightkit-gate: snapshot ${r.path} commit=${r.commit} tree=${r.tree}${"written" in r ? ` written=${r.written} removed=${r.removed} modes=${r.modesFixed} links=${r.linksRemoved} unchanged=${r.unchanged} ms=${r.ms}` : " verified"}`);
    code = 0;
  } catch (e) {
    o.err(`rightkit-gate: snapshot ${e.code ?? "error"}${e.reason ? ` (${e.reason})` : ""}: ${e.message}`);
    code = e instanceof SnapshotError && e.code !== "error" ? 1 : 2;
  }
  return code;
}
