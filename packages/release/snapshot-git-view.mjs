// A read view of git for the gate's snapshot, kept outside it.
//
// The gate runs an app's local test scripts in its snapshot of the commit, and the snapshot is not a git repository: its
// integrity check admits no `.git` beyond the one-file `.git/config` the gate writes (snapshot.mjs). App checks read git as
// they do in a checkout or in CI. Pulse Tier 1 t7 (gate 0.6.97 candidate, 2026-12-03) failed `test:npm:pulse` on
// `git -C <snapshot> ls-files` (scripts/comments/comments.mjs:393; it also reads `git show HEAD:<file>`, and
// scripts/lint/no-fake-data.mjs runs `git ls-files -co --exclude-standard`): "fatal: not a git repository", exit 128.
// CodeRight's scripts/comments/comments.mjs has the same call.
//
// The view is a small repository in its own directory: its objects come from the checkout through `objects/info/alternates`
// (read only; nothing is written to the checkout), HEAD is the snapshot's commit, detached, and the index is that commit's
// tree. A scan gets it as GIT_DIR, GIT_WORK_TREE (the snapshot) and GIT_INDEX_FILE, so `ls-files`, `show HEAD:<file>`,
// `status` and `diff` answer as a checkout of exactly that commit would. A write a script makes lands in the view, never in
// the snapshot or the checkout. The index keeps the stat data of unchanged entries from run to run (`read-tree -m`), so
// only changed files are hashed again.
import fs from "node:fs";
import path from "node:path";
import { spawnSync as defaultSpawn } from "./background-process.mjs";

const GIT_ENV_KEYS = /^GIT_(?:DIR|WORK_TREE|INDEX_FILE|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|COMMON_DIR|NAMESPACE|CEILING_DIRECTORIES|DISCOVERY_ACROSS_FILESYSTEM)$/i;

/** The environment for the view's own git commands: the caller's, without any variable that would point git elsewhere. */
export function cleanGitEnv(env = process.env) {
  return Object.fromEntries(Object.entries(env).filter(([key]) => !GIT_ENV_KEYS.test(key)));
}

/**
 * Seat (or refresh) the view of `commit` for `snapshot`. Returns { dir, env, files, ms } where env is what a scan adds.
 * Throws when git refuses a step; the caller reports it and runs the scans without a view.
 */
export function seatSnapshotGitView({ checkout, snapshot, commit, viewRoot, originUrl = "", spawn = defaultSpawn, env = process.env, now = Date.now }) {
  if (!/^[0-9a-f]{40}(?:[0-9a-f]{24})?$/.test(String(commit ?? ""))) throw new Error(`snapshot git view: ${commit} is not a full commit id`);
  const started = now();
  const dir = path.join(viewRoot, path.basename(snapshot));
  const base = cleanGitEnv(env);
  const git = (args, { cwd, extraEnv = {}, allow = [0] } = {}) => {
    const r = spawn("git", args, { cwd, encoding: "utf8", windowsHide: true, env: { ...base, ...extraEnv }, maxBuffer: 256 * 1024 * 1024 });
    if (r?.error || !allow.includes(r?.status)) throw new Error(`snapshot git view: git ${args.join(" ")} failed (${r?.error?.message ?? `exit ${r?.status}`}): ${String(r?.stderr ?? "").trim().slice(0, 400)}`);
    return String(r.stdout ?? "");
  };
  const common = git(["rev-parse", "--path-format=absolute", "--git-common-dir"], { cwd: checkout }).trim();
  const objects = path.join(common, "objects");
  if (!fs.existsSync(objects)) throw new Error(`snapshot git view: the checkout's object directory ${objects} does not exist`);
  const fresh = !fs.existsSync(path.join(dir, "HEAD"));
  if (fresh) {
    fs.mkdirSync(dir, { recursive: true });
    git(["--git-dir", dir, "init", "--quiet"]);
    git(["--git-dir", dir, "config", "core.bare", "false"]);
  }
  fs.mkdirSync(path.join(dir, "objects", "info"), { recursive: true });
  const alternates = path.join(dir, "objects", "info", "alternates");
  const wanted = `${objects.replace(/\\/g, "/")}\n`;
  if (!fs.existsSync(alternates) || fs.readFileSync(alternates, "utf8") !== wanted) fs.writeFileSync(alternates, wanted);
  if (originUrl) git(["--git-dir", dir, "config", "remote.origin.url", originUrl]);
  git(["--git-dir", dir, "update-ref", "--no-deref", "HEAD", commit]);
  const index = path.join(dir, "index");
  const view = { GIT_DIR: dir, GIT_WORK_TREE: snapshot, GIT_INDEX_FILE: index };
  // One tree with -m keeps the stat data of entries whose content is unchanged; a first or damaged index is read plainly.
  try { git(["read-tree", ...(fresh || !fs.existsSync(index) ? [] : ["-m"]), commit], { cwd: snapshot, extraEnv: view }); }
  catch { git(["read-tree", commit], { cwd: snapshot, extraEnv: view }); }
  // Exit 1 means some tracked file differs from the commit; the snapshot check has already proved it does not, and the scan
  // sees the same answer git would give, so it is not an error here.
  git(["update-index", "-q", "--refresh"], { cwd: snapshot, extraEnv: view, allow: [0, 1] });
  const files = git(["ls-files", "-z"], { cwd: snapshot, extraEnv: view }).split("\0").filter(Boolean).length;
  return { dir, env: view, files, ms: now() - started };
}
