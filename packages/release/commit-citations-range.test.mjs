import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { RULES, runAppCheck } from "./app-check.mjs";

const git = (cwd, ...args) => {
  const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};
const commit = (cwd, file, body, message) => {
  fs.writeFileSync(path.join(cwd, file), body);
  git(cwd, "add", file);
  git(cwd, "commit", "-q", "-m", message);
  return git(cwd, "rev-parse", "HEAD");
};

test("G28 range: a previous tip that is not an ancestor (force push, pull request synchronize) falls back to the merge-base", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g28-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q", "-b", "main");
  fs.mkdirSync(path.join(repo, "docs"));
  fs.writeFileSync(path.join(repo, "docs", "CONTRACT.md"), "# Contract\n\n## C1\n");
  const c0 = commit(repo, "a.mjs", "export const a = 0;\n", "start (#1)\n\nContract: docs/CONTRACT.md#C1");
  const oldHead = commit(repo, "b.mjs", "export const b = 0;\n", "old branch head (#2)\n\nContract: docs/CONTRACT.md#C1");
  git(repo, "checkout", "-q", "--detach", c0);
  const trunk = commit(repo, "a.mjs", "export const a = 1;\n", "a trunk commit with no contract line (#3)");
  git(repo, "update-ref", "refs/remotes/origin/main", trunk);
  const head = commit(repo, "b.mjs", "export const b = 1;\n", "rebased branch head (#2)\n\nContract: docs/CONTRACT.md#C1");
  const rules = RULES.filter((r) => r.id === "commit-citations");
  assert.equal(rules.length, 1);
  const saved = process.env.RK_PUSH_BEFORE;
  t.after(() => { if (saved === undefined) delete process.env.RK_PUSH_BEFORE; else process.env.RK_PUSH_BEFORE = saved; });
  const run = (before) => { process.env.RK_PUSH_BEFORE = before; return runAppCheck({ repo, mode: "commit", commit: head, rules }); };
  const text = (r) => [...(r.lines ?? []), ...(r.errLines ?? [])].join("\n");
  const forced = run(oldHead);
  assert.doesNotMatch(text(forced), new RegExp(trunk.slice(0, 12)), "the trunk commit is not judged after a force push");
  const pushed = run(trunk);
  assert.doesNotMatch(text(pushed), new RegExp(trunk.slice(0, 12)), "an ancestor previous tip still bounds the range");
  process.env.RK_PUSH_BEFORE = c0;
  assert.match(text(runAppCheck({ repo, mode: "commit", commit: head, rules })), new RegExp(trunk.slice(0, 12)), "an ancestor before the trunk commit includes it");
});
