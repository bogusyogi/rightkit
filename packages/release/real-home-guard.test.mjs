// No import of the guard here: scripts/run-tests.mjs loads it into every test file, and this fails when it did not.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import os, { userInfo } from "node:os";
import path from "node:path";
import test from "node:test";
import { signingAgentPaths } from "./rightkit-signing-agent.mjs";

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
