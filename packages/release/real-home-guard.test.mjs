// No import of the guard here: scripts/run-tests.mjs loads it into every test file, and this fails when it did not.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import os, { userInfo } from "node:os";
import path from "node:path";
import test from "node:test";
import { signingAgentPaths } from "./rightkit-signing-agent.mjs";
import { tempRoot } from "./test-support/temp-roots.mjs";

test("a test file that never imports the guard still resolves only the scratch home", () => {
  const home = os.userInfo().homedir;
  // No path in the message: a failing run would otherwise print the account's home.
  assert.ok(path.basename(home).startsWith("rk-home-guard-"), "the runner did not load test-support/real-home-guard.mjs");
  assert.ok(userInfo().homedir === home && os.homedir() === home, "every way of asking gives the same scratch home");
  assert.ok(!path.relative(home, signingAgentPaths().directory).startsWith(".."));
});

test("a node child process that is given no home resolves the same scratch home", () => {
  const child = spawnSync(process.execPath, ["-p", "require('node:os').userInfo().homedir"], { encoding: "utf8" });
  assert.ok(child.stdout.trim() === os.userInfo().homedir, "the child resolved another home");
});

test("git commit in a fixture leaves no repack running: it would write into the folder the test is deleting", () => {
  const dir = tempRoot("rk-no-maintenance-");
  const git = (...args) => spawnSync("git", args, { cwd: dir, encoding: "utf8", env: { ...process.env, GIT_TRACE: "1" } });
  git("init", "-q");
  const commit = git("commit", "-q", "--allow-empty", "-m", "fixture");
  assert.equal(commit.status, 0, commit.stderr);
  assert.match(commit.stderr, /built-in: git commit/, "the trace is on");
  assert.doesNotMatch(commit.stderr, /maintenance run|gc --auto/);
});
