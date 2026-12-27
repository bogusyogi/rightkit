import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { execFileSync } from "./background-process.mjs";
import { withoutGit } from "./test-support/fixture-git.mjs";

const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
const folder = (t) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-fixture-git-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
};

test("a fixture repository made without git is the one git makes", (t) => {
  for (const init of [["init", "-q"], ["init", "-q", "-b", "trunk"], ["init", "--initial-branch", "main"]]) {
    const steps = [init, ["config", "user.name", 'a "b" \\ c # d'], ["config", "core.autocrlf", "false"], ["remote", "add", "origin", "https://example.invalid/a.git"]];
    const [ours, gits] = [folder(t), folder(t)];
    for (const args of steps) { assert.equal(withoutGit(ours, args), true, args.join(" ")); git(gits, ...args); }
    // git adds core.autocrlf to the [core] it already has; the order of two different settings means nothing.
    const settings = (dir) => git(dir, "config", "--local", "--list").split("\n").sort();
    assert.deepEqual(settings(ours), settings(gits));
    for (const ask of [["symbolic-ref", "HEAD"], ["remote", "-v"], ["status", "--porcelain=v2", "--branch"]]) assert.equal(git(ours, ...ask), git(gits, ...ask));
    assert.deepEqual(readdirSync(path.join(ours, ".git")).sort(), readdirSync(path.join(gits, ".git")).sort());
  }
});

test("anything else is left to git", (t) => {
  const dir = folder(t);
  assert.equal(withoutGit(dir, ["config", "user.name", "t"]), false, "no repository yet");
  assert.equal(withoutGit(path.join(dir, "gone"), ["init", "-q"]), false, "no folder");
  assert.equal(withoutGit(dir, ["init", "--bare"]), false);
  assert.equal(withoutGit(dir, ["init", "-q"]), true);
  mkdirSync(path.join(dir, "sub"));
  for (const args of [["init", "-q"], ["config", "user.name"], ["config", "--unset", "user.name"], ["config", "core.bare", "true"], ["add", "-A"], ["remote", "-v"], ["remote", "add", "-f", "origin", "x"]])
    assert.equal(withoutGit(dir, args), false, args.join(" "));
  assert.equal(withoutGit(path.join(dir, "sub"), ["config", "user.name", "t"]), false, "a folder inside the repository");
  assert.equal(withoutGit(dir, ["config", "user.name", "t"]), true);
  assert.equal(withoutGit(dir, ["config", "user.name", "u"]), false, "a value that is already set");
  assert.equal(withoutGit(dir, ["remote", "add", "origin", "x"]), true);
  assert.equal(withoutGit(dir, ["remote", "add", "origin", "y"]), false, "a remote that is already there");
});
