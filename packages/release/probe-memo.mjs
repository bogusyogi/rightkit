import childProcess from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import module from "node:module";
import path from "node:path";

const SHA = /^[0-9a-f]{40}([0-9a-f]{24})?$/;
const REV_FLAGS = new Set(["--show-toplevel", "--absolute-git-dir", "--show-object-format", "--git-common-dir", "--git-dir"]);

export function pureQuestion(cmd, args) {
  if (typeof cmd !== "string" || !Array.isArray(args) || !args.every((a) => typeof a === "string")) return false;
  const name = path.basename(cmd.replaceAll("\\", "/")).toLowerCase().replace(/\.(exe|cmd|bat)$/, "");
  if (name === "where" || name === "which") return args.length === 1 && /^[A-Za-z0-9._-]+$/.test(args[0]);
  if (name === "rustright") return args.length === 2 && args[0] === "status" && /^[0-9a-f-]{36}$/.test(args[1]);
  if (FIXED_VERSION_TOOLS.has(name) && args.length === 1 && TOOL_VERSION_FLAGS.has(args[0])) return true;
  if (name !== "git") return false;
  let rest = args; while (rest[0] === "-c" && typeof rest[1] === "string" && rest[1].includes("=")) rest = rest.slice(2);
  if (rest[0] === "rev-parse") {
    const tail = rest.slice(1).filter((a) => a !== "--path-format=absolute");
    if (tail.length === 1 && REV_FLAGS.has(tail[0])) return true;
    if (tail.length === 3 && tail[0] === "--verify" && tail[1] === "--quiet") { const m = /^([0-9a-f]+)\^\{(commit|tree)\}$/.exec(tail[2]); return Boolean(m && SHA.test(m[1])); }
    if (tail.length === 3 && tail[0] === "--verify" && tail[1] === "--end-of-options") return SHA.test(tail[2]);
    if (tail.length === 2 && tail[0] === "--verify") { const m = /^([0-9a-f]+)\^\{\}$/.exec(tail[1]); return Boolean(m && SHA.test(m[1])); }
    if (tail.length === 1) { const m = /^([0-9a-f]+)\^\{(commit|tree)\}$/.exec(tail[0]); return Boolean(m && SHA.test(m[1])); }
    return false;
  }
  if (rest[0] === "cat-file") return rest.length === 3 && rest[1] === "-t" && SHA.test(rest[2]);
  if (rest[0] === "config") return rest.length === 3 && rest[1] === "--get" && rest[2] === "remote.origin.url";
  if (rest[0] === "show") return rest.length === 2 && /^[0-9a-f]{40}([0-9a-f]{24})?:[^\0]+$/.test(rest[1]) && !rest[1].includes("..");
  if (rest[0] === "ls-tree") return treeListOf(args) !== null || (rest.length >= 2 && SHA.test(rest[rest.length - 1]) && rest.slice(1, -1).every((f) => LS_TREE_FLAGS.has(f)));
  return false;
}
const TOOL_VERSION_FLAGS = new Set(["--version", "-version", "-V"]);
const FIXED_VERSION_TOOLS = new Set(["actionlint", "shellcheck", "oxlint", "cargo-deny", "cargo-audit"]);
export function folderFree(cmd, args) {
  const name = path.basename(String(cmd).replaceAll("\\", "/")).toLowerCase().replace(/\.(exe|cmd|bat)$/, "");
  if (name !== "git") return FIXED_VERSION_TOOLS.has(name) && args.length === 1 && TOOL_VERSION_FLAGS.has(args[0]);
  let rest = args; while (rest[0] === "-c" && typeof rest[1] === "string" && rest[1].includes("=")) rest = rest.slice(2);
  if (rest[0] === "show") return rest.length === 2 && /^[0-9a-f]{40}([0-9a-f]{24})?:/.test(rest[1]);
  if (rest[0] === "cat-file") return rest.length === 3 && SHA.test(rest[2]);
  if (rest[0] === "ls-tree") return rest.length >= 2 && SHA.test(rest[rest.length - 1]);
  if (rest[0] === "rev-parse") { const tail = rest.slice(1); return tail.length >= 1 && /^[0-9a-f]{40}/.test(tail[tail.length - 1]) && !tail.some((a) => a === "--show-toplevel" || a === "HEAD"); }
  return false;
}
const LS_TREE_FLAGS = new Set(["-r", "-z", "-l", "-t", "--name-only", "--full-tree", "--long"]);

export function pureGrep(cmd, args) {
  if (typeof cmd !== "string" || !Array.isArray(args) || !args.every((a) => typeof a === "string")) return false;
  const name = path.basename(cmd.replaceAll("\\", "/")).toLowerCase().replace(/\.(exe|cmd|bat)$/, "");
  if (name !== "git") return false;
  let rest = args; while (rest[0] === "-c" && typeof rest[1] === "string" && rest[1].includes("=")) rest = rest.slice(2);
  if (rest[0] !== "grep" || rest[rest.length - 1] !== "--" || !SHA.test(rest[rest.length - 2] ?? "")) return false;
  const flags = rest.slice(1, -2); const e = flags.indexOf("-e");
  return e >= 0 && e === flags.length - 2 && flags.slice(0, e).every((f) => /^-[A-Za-z]$/.test(f));
}

export function batchInputKey(cmd, args, options) {
  if (typeof cmd !== "string" || !Array.isArray(args) || options?.input === undefined) return null;
  const name = path.basename(cmd.replaceAll("\\", "/")).toLowerCase().replace(/\.(exe|cmd|bat)$/, "");
  if (name !== "git") return null;
  let rest = args; while (rest[0] === "-c" && typeof rest[1] === "string" && rest[1].includes("=")) rest = rest.slice(2);
  if (rest.length !== 2 || rest[0] !== "cat-file" || rest[1] !== "--batch") return null;
  const text = Buffer.isBuffer(options.input) ? options.input.toString("utf8") : typeof options.input === "string" ? options.input : null;
  if (text === null) return null;
  const lines = text.split("\n").filter((l) => l !== "");
  if (!lines.length || !lines.every((l) => SHA.test(l))) return null;
  return createHash("sha256").update(text).digest("hex");
}

function treeListOf(args) {
  let rest = args; while (rest[0] === "-c" && typeof rest[1] === "string" && rest[1].includes("=")) rest = rest.slice(2);
  if (rest[0] !== "ls-tree" || !SHA.test(rest[rest.length - 1] ?? "")) return null;
  const flags = rest.slice(1, -1).join(" ");
  return flags === "-r --name-only -z" || flags === "-r -z --full-tree" ? rest : null;
}

export function treeListStore(storeDir, { maxEntries = 256 } = {}) {
  const store = contentStore(storeDir, { maxEntries });
  if (!store) return null;
  const keyOfList = (args, cwd) => { const q = treeListOf(args); return q ? JSON.stringify([path.resolve(cwd ?? process.cwd()), q]) : null; };
  return {
    get(args, cwd) { const k = keyOfList(args, cwd); return k ? store.get(k) : null; },
    put(args, cwd, bytes) { const k = keyOfList(args, cwd); if (k) store.put(k, bytes); },
  };
}

export function contentStore(storeDir, { maxEntries = 256 } = {}) {
  if (typeof storeDir !== "string" || !storeDir) return null;
  const fileOf = (key) => path.join(storeDir, `${createHash("sha256").update(String(key)).digest("hex")}.bin`);
  const seal = (key, body) => createHash("sha256").update(String(key)).update("\0").update(body).digest("hex");
  return {
    get(key) {
      try {
        const raw = fs.readFileSync(fileOf(key)); const body = raw.subarray(65);
        return raw.length >= 65 && raw[64] === 0x0a && raw.subarray(0, 64).toString("latin1") === seal(key, body) ? Buffer.from(body) : null;
      } catch { return null; }
    },
    put(key, bytes) {
      if (!Buffer.isBuffer(bytes)) return;
      const f = fileOf(key);
      try {
        fs.mkdirSync(storeDir, { recursive: true });
        const tmp = `${f}.${process.pid}.tmp`; fs.writeFileSync(tmp, Buffer.concat([Buffer.from(`${seal(key, bytes)}\n`, "latin1"), bytes])); fs.renameSync(tmp, f);
        const names = fs.readdirSync(storeDir).filter((n) => n.endsWith(".bin"));
        if (names.length > maxEntries) {
          const aged = names.map((n) => { try { return [n, fs.statSync(path.join(storeDir, n)).mtimeMs]; } catch { return [n, 0]; } }).sort((a, b) => a[1] - b[1]);
          for (const [n] of aged.slice(0, names.length - maxEntries)) fs.rmSync(path.join(storeDir, n), { force: true });
        }
      } catch {  }
    },
  };
}
const asEncoded = (bytes, encoding) => (encoding && encoding !== "buffer" ? bytes.toString(encoding) : Buffer.from(bytes));

export const FINAL_ONLY = (cmd, out) => {
  const name = path.basename(String(cmd).replaceAll("\\", "/")).toLowerCase().replace(/\.(exe|cmd|bat)$/, "");
  if (name !== "rustright") return true;
  try { const doc = JSON.parse(Buffer.isBuffer(out) ? out.toString("utf8") : String(out)); const r = doc?.receipt ?? doc; return typeof r?.terminalAt === "string" && r.terminalAt.length > 0; } catch { return false; }
};

const keyOf = (cmd, args, options) => {
  const env = Object.entries(options?.env && typeof options.env === "object" ? options.env : process.env).filter(([k]) => /^GIT_/i.test(k)).sort();
  return JSON.stringify([cmd, args, typeof options?.cwd === "string" ? options.cwd : process.cwd(), options?.encoding ?? null, options?.input === undefined ? null : "has-input", env]);
};
const copy = (v) => (Buffer.isBuffer(v) ? Buffer.from(v) : v);
const programNameOf = (cmd) => path.basename(String(cmd).replaceAll("\\", "/")).toLowerCase().replace(/\.(exe|cmd|bat)$/, "");
const questionKeyOf = (cmd, args, options) => {
  const env = Object.entries(options?.env && typeof options.env === "object" ? options.env : process.env).filter(([k]) => /^GIT_/i.test(k)).sort();
  const free = folderFree(cmd, Array.isArray(args) ? args : []);
  const pathVar = free && programNameOf(cmd) !== "git" ? Object.entries(options?.env && typeof options.env === "object" ? options.env : process.env).filter(([k]) => /^path$/i.test(k)).map(([, v]) => v) : [];
  return JSON.stringify([programNameOf(cmd), args, free ? pathVar : path.resolve(typeof options?.cwd === "string" ? options.cwd : process.cwd()), env]);
};
const piped = (options) => options?.stdio === undefined || options.stdio === "pipe";
const KEEP_MAX_BYTES = 8 * 1024 * 1024;
const bytesOf = (out, encoding) => (Buffer.isBuffer(out) ? Buffer.from(out) : typeof out === "string" ? Buffer.from(out, encoding && encoding !== "buffer" ? encoding : "utf8") : null);

let installed = false;
export function installProbeMemo({ storeDir = null } = {}) {
  if (installed) return null;
  installed = true;
  const stats = { asked: 0, answered: 0, stored: 0 };
  const store = treeListStore(storeDir);
  const seenSpawn = new Map(); const seenExec = new Map(); const answers = new Map();
  const spawnSync = childProcess.spawnSync;
  childProcess.spawnSync = function memoSpawnSync(cmd, args, options) {
    const opts = Array.isArray(args) ? options : args; const argv = Array.isArray(args) ? args : [];
    const batch = opts?.shell ? null : batchInputKey(cmd, argv, opts);
    const grep = !batch && opts?.input === undefined && !opts?.shell && pureGrep(cmd, argv);
    if (!batch && !grep && (opts?.input !== undefined || opts?.shell || !pureQuestion(cmd, argv))) return spawnSync.apply(this, arguments);
    stats.asked += 1; const key = keyOf(cmd, argv, opts) + (batch ? `\u0000${batch}` : ""); const hit = seenSpawn.get(key);
    if (hit) { stats.answered += 1; const stdout = copy(hit.stdout); const stderr = copy(hit.stderr); return { ...hit, stdout, stderr, output: [null, stdout, stderr] }; }
    if (batch || grep) {
      const r = spawnSync.apply(this, arguments);
      const answered = r && !r.error && r.signal === null && (r.status === 0 || (grep && r.status === 1));
      const missing = batch && r && /^[0-9a-f]{40,64} missing$/m.test(Buffer.isBuffer(r.stdout) ? r.stdout.toString("latin1") : String(r.stdout ?? ""));
      if (answered && !missing && (r.stdout?.length ?? 0) <= KEEP_MAX_BYTES) seenSpawn.set(key, { ...r, stdout: copy(r.stdout), stderr: copy(r.stderr) });
      return r;
    }
    if (absentAtCommit(cmd, argv)) {
      const r = spawnSync.apply(this, arguments);
      if (r && !r.error && r.signal === null && r.status === 128 && /does not exist in|exists on disk, but not in/.test(String(r.stderr ?? ""))) seenSpawn.set(key, { ...r, stdout: copy(r.stdout), stderr: copy(r.stderr) });
      else if (r && !r.error && r.status === 0 && (r.stdout?.length ?? 0) <= KEEP_MAX_BYTES) seenSpawn.set(key, { ...r, stdout: copy(r.stdout), stderr: copy(r.stderr) });
      return r;
    }
    const question = piped(opts) ? questionKeyOf(cmd, argv, opts) : null;
    const shared = question ? answers.get(question) : undefined;
    if (shared) {
      stats.answered += 1; const stdout = asEncoded(shared, opts?.encoding); const stderr = asEncoded(Buffer.alloc(0), opts?.encoding);
      const r = { pid: 0, status: 0, signal: null, stdout, stderr, output: [null, stdout, stderr] };
      seenSpawn.set(key, { ...r, stdout: copy(stdout), stderr: copy(stderr) }); return r;
    }
    const kept = store?.get(argv, opts?.cwd);
    if (kept) {
      stats.stored += 1; const stdout = asEncoded(kept, opts?.encoding); const stderr = asEncoded(Buffer.alloc(0), opts?.encoding);
      const r = { pid: 0, status: 0, signal: null, stdout, stderr, output: [null, stdout, stderr] };
      if (question) answers.set(question, Buffer.from(kept));
      seenSpawn.set(key, { ...r, stdout: copy(stdout), stderr: copy(stderr) }); return r;
    }
    const r = spawnSync.apply(this, arguments);
    if (r && !r.error && r.status === 0 && r.signal === null && FINAL_ONLY(cmd, r.stdout)) {
      const bytes = question ? bytesOf(r.stdout, opts?.encoding) : null;
      if (bytes) answers.set(question, bytes);
      seenSpawn.set(key, { ...r, stdout: copy(r.stdout), stderr: copy(r.stderr) });
      if (store) store.put(argv, opts?.cwd, Buffer.isBuffer(r.stdout) ? r.stdout : Buffer.from(String(r.stdout ?? ""), opts?.encoding && opts.encoding !== "buffer" ? opts.encoding : "utf8"));
    }
    return r;
  };
  const execFileSync = childProcess.execFileSync;
  childProcess.execFileSync = function memoExecFileSync(cmd, args, options) {
    const opts = Array.isArray(args) ? options : args; const argv = Array.isArray(args) ? args : [];
    if (opts?.input !== undefined || opts?.shell || !pureQuestion(cmd, argv)) return execFileSync.apply(this, arguments);
    stats.asked += 1; const key = keyOf(cmd, argv, opts);
    if (seenExec.has(key)) { stats.answered += 1; return copy(seenExec.get(key)); }
    const question = piped(opts) ? questionKeyOf(cmd, argv, opts) : null;
    const shared = question ? answers.get(question) : undefined;
    if (shared) { stats.answered += 1; const out = asEncoded(shared, opts?.encoding); seenExec.set(key, copy(out)); return out; }
    const kept = store?.get(argv, opts?.cwd);
    if (kept) { stats.stored += 1; const out = asEncoded(kept, opts?.encoding); if (question) answers.set(question, Buffer.from(kept)); seenExec.set(key, copy(out)); return out; }
    const out = execFileSync.apply(this, arguments);
    if (FINAL_ONLY(cmd, out)) {
      const bytes = question ? bytesOf(out, opts?.encoding) : null;
      if (bytes) answers.set(question, bytes);
      seenExec.set(key, copy(out));
      if (store) store.put(argv, opts?.cwd, Buffer.isBuffer(out) ? out : Buffer.from(String(out), opts?.encoding && opts.encoding !== "buffer" ? opts.encoding : "utf8"));
    }
    return out;
  };
  module.syncBuiltinESMExports();
  return stats;
}

export function absentAtCommit(cmd, argv) {
  return /(^|[\\/])git(\.exe)?$/i.test(String(cmd)) && argv.length === 2 && argv[0] === "show" && /^[0-9a-f]{40}:[^:]+$/.test(String(argv[1]));
}
