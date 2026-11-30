import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";

export const SEALED_ATTRIBUTES = "* -text -ident -filter -working-tree-encoding !eol\n";

export const SEALED_CONFIG = Object.freeze([
  ["core.autocrlf", "false"], ["core.safecrlf", "false"], ["core.eol", "lf"],
  ["core.fileMode", "@FILEMODE"], ["core.symlinks", "true"],
  ["core.ignoreCase", "false"], ["core.precomposeUnicode", "false"],
  ["core.attributesFile", "@T/empty"], ["core.excludesFile", "@T/empty"], ["core.hooksPath", "@T/hooks"],
  ["core.fsmonitor", "false"], ["core.untrackedCache", "false"], ["core.splitIndex", "false"],
  ["core.sparseCheckout", "false"], ["index.sparse", "false"], ["core.useReplaceRefs", "false"],
].map((pair) => Object.freeze(pair)));

export const SEALED_ENV_FIXED = Object.freeze({
  GIT_CONFIG_NOSYSTEM: "1", GIT_ATTR_NOSYSTEM: "1", GIT_NO_REPLACE_OBJECTS: "1", GIT_NO_LAZY_FETCH: "1", GIT_TERMINAL_PROMPT: "0", GIT_OPTIONAL_LOCKS: "0",
});

export const SEALED_GIT = Object.freeze({
  attributes: SEALED_ATTRIBUTES,
  config: SEALED_CONFIG,
  envFixed: SEALED_ENV_FIXED,
  envBuilt: Object.freeze(["PATH", "HOME", "XDG_CONFIG_HOME", "LC_ALL", "GIT_CONFIG_GLOBAL", "GIT_INDEX_FILE", "GIT_DIR", "GIT_WORK_TREE", "SystemRoot", "WINDIR", "PATHEXT", "TEMP", "TMP"]),
  layout: Object.freeze({ head: "ref: refs/heads/none\n", alternates: "<git common dir>/objects", excludeIsEmpty: true, hooksIsEmpty: true, workingDirectory: "the snapshot" }),
  gitVersionNote: "GIT_NO_LAZY_FETCH needs git 2.45 or later; older git ignores it",
});

const MAX_BUFFER = 1 << 30;
const WINDOWS_ENV = ["SystemRoot", "WINDIR", "PATHEXT"];

export function sealedConfigArgs(T, platform = process.platform) {
  const out = [];
  for (const [key, value] of SEALED_CONFIG) {
    const v = value === "@FILEMODE" ? (platform === "win32" ? "false" : "true") : value.startsWith("@T/") ? path.join(T, value.slice(3)) : value;
    out.push("-c", `${key}=${v}`);
  }
  return out;
}

const fromEnv = (base, name) => { const k = Object.keys(base).find((x) => x.toLowerCase() === name.toLowerCase()); return k === undefined ? undefined : base[k]; };

export function sealedEnv(T, { snapshot, platform = process.platform, base = process.env, gitDir = T, index = true } = {}) {
  const env = {};
  const p = fromEnv(base, "PATH");
  if (p !== undefined) env.PATH = p;
  if (platform === "win32") {
    for (const name of WINDOWS_ENV) { const v = fromEnv(base, name); if (v !== undefined) env[name] = v; }
    env.TEMP = T; env.TMP = T;
  }
  env.HOME = T; env.XDG_CONFIG_HOME = T; env.LC_ALL = "C";
  env.GIT_CONFIG_GLOBAL = path.join(T, "empty");
  Object.assign(env, SEALED_ENV_FIXED);
  if (index) env.GIT_INDEX_FILE = path.join(T, "index");
  if (gitDir) env.GIT_DIR = gitDir;
  if (snapshot) env.GIT_WORK_TREE = snapshot;
  return env;
}

export function createSealedGitDir({ commonDir, objectFormat = "sha1" } = {}) {
  const T = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-sealed-git-")));
  try {
    for (const d of ["refs", path.join("objects", "info"), "info", "hooks"]) fs.mkdirSync(path.join(T, d), { recursive: true });
    fs.writeFileSync(path.join(T, "HEAD"), SEALED_GIT.layout.head);
    fs.writeFileSync(path.join(T, "config"), `[core]\n\trepositoryformatversion = ${objectFormat === "sha256" ? 1 : 0}\n\tbare = false\n${objectFormat === "sha256" ? "[extensions]\n\tobjectFormat = sha256\n" : ""}`);
    fs.writeFileSync(path.join(T, "info", "attributes"), SEALED_ATTRIBUTES);
    fs.writeFileSync(path.join(T, "info", "exclude"), "");
    fs.writeFileSync(path.join(T, "empty"), "");
    if (commonDir) fs.writeFileSync(path.join(T, "objects", "info", "alternates"), `${commonDir}/objects\n`);
  } catch (error) {
    fs.rmSync(T, { recursive: true, force: true });
    throw error;
  }
  return T;
}

const why = (r, args) => `git ${args.filter((a) => a !== "-c" && !/^(core|index)\./.test(a)).join(" ")}: ${r.error ? r.error.message : String(r.stderr ?? "").trim() || `exit ${r.status}`}`;

export function withSealedGit({ commonDir, objectFormat, snapshot, platform = process.platform } = {}, fn) {
  const T = createSealedGitDir({ commonDir, objectFormat });
  const env = sealedEnv(T, { snapshot, platform });
  const prefix = sealedConfigArgs(T, platform);
  const run = (args, { input, binary = false, cwd } = {}) => spawnSync("git", [...prefix, ...args], { cwd: cwd ?? snapshot ?? T, env, input, maxBuffer: MAX_BUFFER, ...(binary ? {} : { encoding: "utf8" }) });
  const ok = (args, options) => { const r = run(args, options); if (r.error || r.status !== 0) throw new Error(why(r, args)); return r.stdout; };
  try { return fn({ run, ok, T, env }); } finally { fs.rmSync(T, { recursive: true, force: true }); }
}

let home = null;
function discoveryHome() {
  if (home && fs.existsSync(home)) return home;
  home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-git-home-")));
  fs.writeFileSync(path.join(home, "empty"), "");
  const mine = home;
  process.once("exit", () => { try { fs.rmSync(mine, { recursive: true, force: true }); } catch {  } });
  return home;
}

export function discoverySafeArgs(cwd, platform = process.platform) {
  const dir = (platform === "win32" ? path.win32 : path).resolve(cwd);
  return ["-c", `safe.directory=${platform === "win32" ? dir.replaceAll("\\", "/") : dir}`, "-c", "core.fsmonitor=false"];
}

export function discoveryRun(cwd, args, { platform = process.platform, input } = {}) {
  const env = sealedEnv(discoveryHome(), { platform, gitDir: null, index: false });
  return spawnSync("git", [...discoverySafeArgs(cwd, platform), ...args], { cwd, env, input, encoding: "utf8", maxBuffer: MAX_BUFFER });
}
export function discoveryGit(cwd, args, options) {
  const r = discoveryRun(cwd, args, options);
  if (r.error || r.status !== 0) throw new Error(why(r, args));
  return r.stdout;
}

const infoCache = new Map();
export function sealedRepoInfo(checkout) {
  let key;
  try { key = fs.realpathSync.native(checkout); } catch { key = path.resolve(checkout); }
  const cached = infoCache.get(key);
  if (cached && fs.existsSync(path.join(cached.commonDir, "objects"))) return cached;
  let common;
  try { common = discoveryGit(key, ["rev-parse", "--path-format=absolute", "--git-common-dir"]).trim(); }
  catch { common = path.resolve(key, discoveryGit(key, ["rev-parse", "--git-common-dir"]).trim()); }
  const info = { commonDir: common, objectFormat: discoveryGit(key, ["rev-parse", "--show-object-format"]).trim() || "sha1" };
  infoCache.set(key, info);
  return info;
}

export function sealedRun(checkout, args, options = {}) {
  const info = options.repo ?? sealedRepoInfo(checkout);
  const memoKey = immutableListingKey(info, args, options);
  if (memoKey !== null && treeListingMemo.has(memoKey)) return { ...treeListingMemo.get(memoKey) };
  const kept = memoKey !== null && listingStore ? listingStore.get(memoKey) : null;
  if (kept) {
    const stdout = options.binary === true ? kept : kept.toString("utf8"); const stderr = options.binary === true ? Buffer.alloc(0) : "";
    const stored = { pid: 0, status: 0, signal: null, stdout, stderr, output: [null, stdout, stderr] };
    if (treeListingMemo.size >= TREE_LISTING_MEMO_MAX) treeListingMemo.delete(treeListingMemo.keys().next().value);
    treeListingMemo.set(memoKey, stored); listingStats.stored += 1;
    return { ...stored };
  }
  const result = withSealedGit({ ...info, snapshot: options.snapshot }, (git) => git.run(args, options));
  if (memoKey !== null && result && result.status === 0 && !result.error) {
    if (treeListingMemo.size >= TREE_LISTING_MEMO_MAX) treeListingMemo.delete(treeListingMemo.keys().next().value);
    treeListingMemo.set(memoKey, result);
    if (listingStore) listingStore.put(memoKey, Buffer.isBuffer(result.stdout) ? result.stdout : Buffer.from(String(result.stdout ?? ""), "utf8"));
  }
  return result;
}

let listingStore = null;
const listingStats = { stored: 0 };
export function setTreeListingStore(store) { listingStore = store && typeof store.get === "function" && typeof store.put === "function" ? store : null; listingStats.stored = 0; return listingStats; }

const TREE_LISTING_MEMO_MAX = 4;
const treeListingMemo = new Map();
function immutableListingKey(info, args, options) {
  if (!Array.isArray(args) || args[0] !== "ls-tree" || !args.includes("-r") || !args.includes("--full-tree")) return null;
  const target = args[args.length - 1];
  if (!/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(String(target))) return null;
  if (args.slice(1, -1).some((a) => !/^-/.test(String(a)))) return null;
  return JSON.stringify([info.commonDir, info.objectFormat, args, options.encoding ?? null, options.maxBuffer ?? null, options.binary === true]);
}
