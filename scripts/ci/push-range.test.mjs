import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { pushRange } from "../preflight.mjs";

// bogusyogi/orthic#36: #2179 merged main in, and G34 then judged main's own #2180 change as the branch's.
function fixture() {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "push-range-"));
  const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("GIT_")));
  const git = (...args) => {
    const r = spawnSync("git", args, { cwd: repo, encoding: "utf8", env: { ...env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  const commit = (file, text) => { fs.writeFileSync(path.join(repo, file), text); git("add", file); git("commit", "-q", "-m", file); return git("rev-parse", "HEAD"); };
  git("init", "-q", "-b", "main");
  const root = commit("a.txt", "1");
  git("checkout", "-q", "-b", "topic");
  const topic1 = commit("branch.txt", "1");
  git("checkout", "-q", "main");
  const main2 = commit("trunk.txt", "2");
  git("checkout", "-q", "topic");
  git("merge", "-q", "--no-edit", "main");
  const merged = git("rev-parse", "HEAD");
  const changed = (base, head) => git("diff", "--name-only", base, head).split("\n").filter(Boolean).sort();
  return { repo, root, topic1, main2, merged, changed, git };
}

test("a branch that merged the trunk in is judged from where it leaves the trunk, not from its previous tip", () => {
  const f = fixture();
  const range = pushRange({ repo: f.repo, commit: f.merged, trunk: "main", env: { RK_PUSH_BEFORE: f.topic1 } });
  assert.equal(range.base, f.main2);
  assert.deepEqual(f.changed(range.base, range.head), ["branch.txt"]);
  // Without the rule the previous tip would be the base, and the trunk's trunk.txt would count as the branch's change.
  assert.deepEqual(f.changed(f.topic1, f.merged), ["trunk.txt"]);
});

test("a push to the trunk keeps its previous tip as the base", () => {
  const f = fixture();
  const range = pushRange({ repo: f.repo, commit: f.main2, trunk: "main", env: { RK_PUSH_BEFORE: f.root } });
  assert.equal(range.base, f.root);
  assert.deepEqual(f.changed(range.base, range.head), ["trunk.txt"]);
});

test("with no trunk to resolve, the previous tip is used as before", () => {
  const f = fixture();
  const range = pushRange({ repo: f.repo, commit: f.merged, trunk: "nowhere", env: { RK_PUSH_BEFORE: f.topic1 } });
  assert.equal(range.base, f.topic1);
});
