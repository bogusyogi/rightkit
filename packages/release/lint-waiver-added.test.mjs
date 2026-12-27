import test from "node:test";
import { withoutGit } from "./test-support/fixture-git.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { runRules } from "./app-check.mjs";

const git = (cwd, ...args) => {
  if (withoutGit(cwd, args)) return "";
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

test("R12: with no trunk ref (the gate's commit copy) the base is the commit's first parent, not a failure", () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-waiver-copy-"));
  try {
    git(repo, "init", "-q", "-b", "main");
    fs.writeFileSync(path.join(repo, "a.rs"), "#[allow(dead_code)]\nfn a() {}\n");
    git(repo, "add", "-A"); git(repo, "commit", "-q", "-m", "first");
    fs.writeFileSync(path.join(repo, "a.rs"), "#[allow(dead_code)]\n#[allow(unused)]\nfn a() {}\n");
    git(repo, "add", "-A"); git(repo, "commit", "-q", "-m", "adds a waiver");
    const commit = git(repo, "rev-parse", "HEAD");
    git(repo, "update-ref", "-d", "refs/remotes/origin/main");
    assert.equal(spawnSync("git", ["rev-parse", "--verify", "--quiet", "origin/main"], { cwd: repo }).status, 1, "no trunk ref in this copy");
    const { failures } = runRules({ root: repo, commit, files: ["a.rs"], repo, only: ["lint-waiver-added"] });
    assert.equal(failures.length, 1);
    assert.doesNotMatch(failures[0].problem, /cannot tell which lint waivers/);
    assert.match(failures[0].problem, /its first parent/);
    assert.match(failures[0].problem, /1 added/);
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});

test("M13: a packaging command inside the gate's post-Class-A lanes does not repeat the app check; elsewhere it does", async () => {
  const { guardCommand } = await import("./app-check.mjs");
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-guard-"));
  try {
    git(repo, "init", "-q", "-b", "main");
    fs.writeFileSync(path.join(repo, "a.txt"), "x\n");
    git(repo, "add", "-A"); git(repo, "commit", "-q", "-m", "c");
    const head = git(repo, "rev-parse", "HEAD");
    let ran = 0;
    const run = () => { ran += 1; return { exitCode: 0, lines: [], errLines: [] }; };
    const stage = { GATE_COMMIT: head, GATE_HOME: path.join(repo, ".gate"), GATE_LANE: "package" };
    assert.equal(guardCommand({ args: ["package", "--app-root", repo], cwd: repo, run, env: stage }), null);
    assert.equal(ran, 0, "inside the package lane Class A's verdict stands and the policy check is not run again");
    guardCommand({ args: ["package", "--app-root", repo], cwd: repo, run, env: { ...stage, GATE_LANE: "check" } });
    assert.equal(ran, 1, "outside a post-Class-A lane the check runs");
    guardCommand({ args: ["package", "--app-root", repo], cwd: repo, run, env: { ...stage, GATE_COMMIT: "0".repeat(40) } });
    assert.equal(ran, 2, "a different commit than the gate's gets no skip");
  } finally { fs.rmSync(repo, { recursive: true, force: true }); }
});
