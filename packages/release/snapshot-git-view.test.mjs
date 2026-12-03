// snapshot-git-view.mjs: a gate-owned git view of the snapshot's commit, outside the snapshot (Pulse Tier 1 t7, test:npm:pulse).
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { cleanGitEnv, seatSnapshotGitView } from "./snapshot-git-view.mjs";

const env = cleanGitEnv({ ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@example.invalid", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@example.invalid" });
const git = (cwd, args, extra = {}) => {
  const r = spawnSync("git", args, { cwd, encoding: "utf8", env: { ...env, ...extra } });
  return { status: r.status, out: String(r.stdout ?? "").trim(), err: String(r.stderr ?? "").trim() };
};

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "snapview-"));
  const checkout = path.join(root, "checkout");
  fs.mkdirSync(path.join(checkout, "src"), { recursive: true });
  git(checkout, ["init", "-q"]);
  fs.writeFileSync(path.join(checkout, "package.json"), '{"name":"demo"}\n');
  fs.writeFileSync(path.join(checkout, "src", "a.js"), "export const a = 1;\n");
  fs.writeFileSync(path.join(checkout, ".gitignore"), "node_modules/\n");
  git(checkout, ["add", "-A"]);
  git(checkout, ["commit", "-q", "-m", "one"]);
  const first = git(checkout, ["rev-parse", "HEAD"]).out;
  fs.writeFileSync(path.join(checkout, "src", "b.js"), "export const b = 2;\n");
  git(checkout, ["add", "-A"]);
  git(checkout, ["commit", "-q", "-m", "two"]);
  const second = git(checkout, ["rev-parse", "HEAD"]).out;
  // The snapshot: the commit's files and an untracked, ignored dependency folder; no .git.
  const snapshot = path.join(root, "snapshots", "abc123");
  fs.mkdirSync(path.join(snapshot, "src"), { recursive: true });
  fs.mkdirSync(path.join(snapshot, "node_modules", "x"), { recursive: true });
  for (const f of ["package.json", "src/a.js", "src/b.js", ".gitignore"]) fs.copyFileSync(path.join(checkout, f), path.join(snapshot, f));
  fs.writeFileSync(path.join(snapshot, "node_modules", "x", "index.js"), "1\n");
  return { root, checkout, snapshot, first, second, viewRoot: path.join(root, "snapshot-git") };
}

test("the view answers ls-files, show HEAD: and status for exactly the snapshot's commit", () => {
  const f = fixture();
  assert.notEqual(git(f.snapshot, ["ls-files"]).status, 0, "the snapshot alone is not a repository");
  const view = seatSnapshotGitView({ checkout: f.checkout, snapshot: f.snapshot, commit: f.second, viewRoot: f.viewRoot, originUrl: "https://example.invalid/demo.git", env });
  assert.equal(view.files, 4);
  assert.equal(view.dir, path.join(f.viewRoot, "abc123"));
  assert.deepEqual(git(f.snapshot, ["ls-files"], view.env).out.split("\n").sort(), [".gitignore", "package.json", "src/a.js", "src/b.js"]);
  assert.equal(git(f.snapshot, ["-C", f.snapshot, "show", "HEAD:src/b.js"], view.env).out, "export const b = 2;");
  assert.equal(git(f.snapshot, ["rev-parse", "HEAD"], view.env).out, f.second);
  assert.equal(git(f.snapshot, ["status", "--porcelain"], view.env).out, "", "tracked files match and node_modules is ignored");
  assert.equal(git(f.snapshot, ["ls-files", "-co", "--exclude-standard"], view.env).out.split("\n").length, 4);
  assert.equal(git(f.snapshot, ["config", "--get", "remote.origin.url"], view.env).out, "https://example.invalid/demo.git");
  assert.equal(fs.existsSync(path.join(f.snapshot, ".git")), false, "nothing is written into the snapshot");
});

test("seating again moves the view to another commit and keeps working", () => {
  const f = fixture();
  seatSnapshotGitView({ checkout: f.checkout, snapshot: f.snapshot, commit: f.second, viewRoot: f.viewRoot, env });
  fs.rmSync(path.join(f.snapshot, "src", "b.js"));
  const back = seatSnapshotGitView({ checkout: f.checkout, snapshot: f.snapshot, commit: f.first, viewRoot: f.viewRoot, env });
  assert.equal(back.files, 3);
  assert.equal(git(f.snapshot, ["rev-parse", "HEAD"], back.env).out, f.first);
  assert.equal(git(f.snapshot, ["status", "--porcelain"], back.env).out, "");
});

test("a short or unknown commit is refused, and inherited git variables never reach the view's own commands", () => {
  const f = fixture();
  assert.throws(() => seatSnapshotGitView({ checkout: f.checkout, snapshot: f.snapshot, commit: "abc", viewRoot: f.viewRoot, env }), /not a full commit id/);
  assert.throws(() => seatSnapshotGitView({ checkout: f.checkout, snapshot: f.snapshot, commit: "f".repeat(40), viewRoot: f.viewRoot, env }), /update-ref .*nonexistent object/);
  assert.deepEqual(Object.keys(cleanGitEnv({ GIT_DIR: "x", git_work_tree: "y", GIT_INDEX_FILE: "z", GIT_AUTHOR_NAME: "a", PATH: "p" })).sort(), ["GIT_AUTHOR_NAME", "PATH"]);
  const view = seatSnapshotGitView({ checkout: f.checkout, snapshot: f.snapshot, commit: f.second, viewRoot: f.viewRoot, env: { ...env, GIT_DIR: path.join(f.root, "elsewhere") } });
  assert.equal(view.files, 4);
});
