import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { runRules } from "./app-check.mjs";

const git = (cwd, ...args) => {
  const r = spawnSync("git", args, { cwd, encoding: "utf8", env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};

test("lint-waiver-added compares only the files the commit changes since the anchor (rightkit#2053, GC-A27)", () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-waiver-"));
  try {
    git(repo, "init", "-q", "-b", "main");
    fs.writeFileSync(path.join(repo, "a.rs"), "#[allow(dead_code)]\nfn a() {}\n");
    fs.writeFileSync(path.join(repo, "b.rs"), "fn b() {}\n");
    git(repo, "add", "-A"); git(repo, "commit", "-q", "-m", "anchor");
    const anchor = git(repo, "rev-parse", "HEAD");
    git(repo, "update-ref", "refs/remotes/origin/main", anchor);
    fs.writeFileSync(path.join(repo, "b.rs"), "#[allow(dead_code)]\nfn b() {}\n");
    git(repo, "add", "-A"); git(repo, "commit", "-q", "-m", "adds a waiver to b.rs");
    const commit = git(repo, "rev-parse", "HEAD");
    const { failures, timings } = runRules({ root: repo, commit, files: ["a.rs", "b.rs"], repo, only: ["lint-waiver-added"] });
    assert.deepEqual(failures.map((f) => f.file), ["b.rs"], "the unchanged a.rs keeps its waiver and is not reported; the changed b.rs gained one");
    assert.equal(timings.length, 1);
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});
