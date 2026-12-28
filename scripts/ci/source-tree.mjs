// The files a check reads: a commit's or the working tree's, written to a scratch folder, or read straight from git.
import { spawnSync as spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { readBytes } from "./run-files.mjs";

const spawnSync = (command, args, options) => spawn(command, args, { windowsHide: true, ...options });
export const readText = (root, rel) => readBytes(root, rel)?.toString("utf8") ?? null;
export const readJson = (root, rel) => { const text = readText(root, rel); try { return text === null ? null : JSON.parse(text); } catch { return null; } };
const GIT_LOCATION = /^GIT_(?:DIR|WORK_TREE|INDEX_FILE|COMMON_DIR|PREFIX|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|NAMESPACE)$/i;
export const gitEnv = (extra = {}) => ({ ...Object.fromEntries(Object.entries(process.env).filter(([key]) => !GIT_LOCATION.test(key))), ...extra });
export function git(args, { cwd, input, env = gitEnv(), encoding = "utf8", maxBuffer = 512 * 1024 * 1024 } = {}) {
  const r = spawnSync("git", args, { cwd, input, env, encoding, maxBuffer });
  if (r.error || r.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${r.error?.message ?? String(r.stderr).trim()}`);
  return r.stdout;
}
/** `<rev>:<path>` objects in two git processes however many there are (a process per file cost minutes on Windows). Returns
 * Map(spec -> { type, bytes }) with the raw object bytes; a spec git does not resolve has no entry. Sizes are asked first, so each
 * content batch fits its buffer. A spec a batch line cannot carry, or that git resolves against the working folder (`rev:./x`,
 * where `rev:../x` ends the whole batch), is read on its own. */
export function readObjects(repo, specs, { batchBytes = BATCH_BYTES } = {}) {
  const out = new Map();
  const listed = [];
  for (const spec of new Set(specs)) {
    if (!/\n|\r$|:\.\.?[\/\\]/.test(spec)) { listed.push(spec); continue; }
    try {
      const type = git(["cat-file", "-t", spec], { cwd: repo }).trim();
      out.set(spec, { type, bytes: git(["cat-file", type, spec], { cwd: repo, encoding: null }) });
    } catch { /* not resolved */ }
  }
  if (!listed.length) return out;
  const answers = git(["cat-file", "--batch-check"], { cwd: repo, input: `${listed.join("\n")}\n` }).split("\n");
  if (answers.length !== listed.length + 1) throw new Error(`git cat-file --batch-check answered ${answers.length - 1} of ${listed.length} names`);
  const objects = new Map();
  const found = [];
  listed.forEach((spec, i) => {
    const m = /^([0-9a-f]{40,64}) (blob|tree|commit|tag) (\d+)$/.exec(answers[i]);
    if (!m) return;
    found.push([spec, m[1]]);
    objects.set(m[1], { type: m[2], size: Number(m[3]) });
  });
  const oids = [...objects.keys()];
  for (let from = 0; from < oids.length;) {
    let to = from, bytes = 0;
    while (to < oids.length && (to === from || bytes + objects.get(oids[to]).size <= batchBytes)) bytes += objects.get(oids[to++]).size;
    const batch = oids.slice(from, to);
    from = to;
    const raw = git(["cat-file", "--batch"], { cwd: repo, input: `${batch.join("\n")}\n`, encoding: null, maxBuffer: bytes + batch.length * 128 + 1024 * 1024 });
    let at = 0;
    for (const oid of batch) {
      const object = objects.get(oid);
      const eol = raw.indexOf(10, at);
      const header = eol < 0 ? "" : raw.toString("latin1", at, eol);
      if (header !== `${oid} ${object.type} ${object.size}`) throw new Error(`git cat-file did not return object ${oid}: ${JSON.stringify(header.slice(0, 120))}`);
      object.bytes = raw.subarray(eol + 1, eol + 1 + object.size);
      at = eol + 2 + object.size;
    }
  }
  for (const [spec, oid] of found) out.set(spec, objects.get(oid));
  return out;
}
export function exportTarget(dest, rel) {
  const parts = rel.split("/");
  const unsafe = !rel || rel.startsWith("/") || rel.includes("\0") || parts.some((s) => s === "" || s === "." || s === ".." || s.toLowerCase() === ".git")
    || (process.platform === "win32" && /[\\:]/.test(rel));
  if (unsafe) throw new Error(`refusing to export the unsafe path ${JSON.stringify(rel)}`);
  return path.join(dest, ...parts);
}
const BATCH_BYTES = 64 * 1024 * 1024;
export function exportCommit(repo, commit, dest, { batchBytes = BATCH_BYTES } = {}) {
  const entries = git(["ls-tree", "-r", "-z", "-l", commit], { cwd: repo }).split("\0").filter(Boolean).map((record) => {
    const tab = record.indexOf("\t");
    const m = /^(\d+) (\w+) ([0-9a-f]{40,64}) +(\d+|-)$/.exec(record.slice(0, Math.max(0, tab)));
    if (!m) throw new Error(`unexpected git ls-tree output: ${JSON.stringify(record.slice(0, 120))}`);
    return { mode: m[1], type: m[2], oid: m[3], size: m[4] === "-" ? 0 : Number(m[4]), path: record.slice(tab + 1) };
  });
  fs.mkdirSync(dest, { recursive: true });
  const blobs = new Map();
  for (const entry of entries) {
    const target = exportTarget(dest, entry.path);
    if (entry.type === "commit") { fs.mkdirSync(target, { recursive: true }); continue; }
    if (entry.type !== "blob") throw new Error(`unexpected ${entry.type} ${JSON.stringify(entry.path)} in the tree`);
    if (!blobs.has(entry.oid)) blobs.set(entry.oid, { size: entry.size, targets: [] });
    blobs.get(entry.oid).targets.push({ target, mode: entry.mode === "100755" && process.platform !== "win32" ? 0o755 : 0o644 });
  }
  const oids = [...blobs.keys()];
  for (let from = 0; from < oids.length;) {
    let to = from, bytes = 0;
    while (to < oids.length && (to === from || bytes + blobs.get(oids[to]).size <= batchBytes)) bytes += blobs.get(oids[to++]).size;
    const batch = oids.slice(from, to);
    from = to;
    const out = git(["cat-file", "--batch"], { cwd: repo, input: Buffer.from(`${batch.join("\n")}\n`), encoding: "buffer", maxBuffer: bytes + batch.length * 128 + 1024 * 1024 });
    let at = 0;
    for (const oid of batch) {
      const eol = out.indexOf(10, at);
      const header = eol < 0 ? "" : out.toString("latin1", at, eol);
      const m = /^([0-9a-f]+) blob (\d+)$/.exec(header);
      if (!m || m[1] !== oid) throw new Error(`git cat-file did not return blob ${oid}: ${JSON.stringify(header.slice(0, 120))}`);
      const end = eol + 1 + Number(m[2]);
      const body = out.subarray(eol + 1, end);
      at = end + 1;
      for (const { target, mode } of blobs.get(oid).targets) {
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.writeFileSync(target, body, { mode });
      }
    }
  }
  return entries.map((entry) => entry.path);
}
export function listCommitFiles(repo, commit) {
  return git(["ls-tree", "-r", "-z", "--name-only", commit], { cwd: repo }).split("\0").filter(Boolean);
}
export function exportWorktree(repo, dest) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-check-index-"));
  try {
    const env = gitEnv({ GIT_INDEX_FILE: path.join(scratch, "index") });
    const run = (args) => git(args, { cwd: repo, env, maxBuffer: 64 * 1024 * 1024 }).trim();
    run(["read-tree", "HEAD"]);
    run(["add", "-A"]);
    const tree = run(["write-tree"]);
    return { tree, files: exportCommit(repo, tree, dest) };
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
}
export function resolveCommit(repo, rev) {
  if (String(rev).startsWith("-")) throw new Error(`${JSON.stringify(rev)} is not a revision`);
  const resolved = git(["rev-parse", "--verify", "--end-of-options", String(rev)], { cwd: repo }).trim();
  const object = git(["rev-parse", "--verify", `${resolved}^{}`], { cwd: repo }).trim();
  const type = git(["cat-file", "-t", object], { cwd: repo }).trim();
  if (type !== "commit" && type !== "tree") throw new Error(`${JSON.stringify(rev)} is not a commit or tree (got ${type})`);
  return object;
}
