import test from "node:test";
import { withoutGit } from "./test-support/fixture-git.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { RULES, runAppCheck } from "./app-check.mjs";

const git = (cwd, ...args) => {
  if (withoutGit(cwd, args)) return "";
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
  assert.doesNotMatch(text(runAppCheck({ repo, mode: "commit", commit: head, rules })), new RegExp(trunk.slice(0, 12)), "on a branch, a commit the trunk already has was judged when it landed");
  git(repo, "update-ref", "refs/remotes/origin/main", head);
  assert.match(text(runAppCheck({ repo, mode: "commit", commit: head, rules })), new RegExp(trunk.slice(0, 12)), "a push to the trunk judges its whole range, the trunk commit included");
});

test("G28 range: a branch that merged the trunk in is not judged for the trunk's commits (orthic#36, #2171 re-flagged c1362c6)", (t) => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-g28-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q", "-b", "main");
  fs.mkdirSync(path.join(repo, "docs"));
  fs.writeFileSync(path.join(repo, "docs", "CONTRACT.md"), "# Contract\n\n## C1\n");
  const c0 = commit(repo, "a.mjs", "export const a = 0;\n", "start (#1)\n\nContract: docs/CONTRACT.md#C1");
  git(repo, "checkout", "-q", "-b", "topic");
  const before = commit(repo, "b.mjs", "export const b = 0;\n", "branch work (#2)\n\nContract: docs/CONTRACT.md#C1");
  git(repo, "checkout", "-q", "main");
  const landed = commit(repo, "a.mjs", "export const a = 1;\n", "a trunk commit with no citation");
  git(repo, "update-ref", "refs/remotes/origin/main", landed);
  git(repo, "checkout", "-q", "topic");
  git(repo, "merge", "-q", "--no-edit", "main");
  const bad = commit(repo, "b.mjs", "export const b = 1;\n", "branch work with no contract line (#2)");
  const rules = RULES.filter((r) => r.id === "commit-citations");
  const saved = process.env.RK_PUSH_BEFORE;
  t.after(() => { if (saved === undefined) delete process.env.RK_PUSH_BEFORE; else process.env.RK_PUSH_BEFORE = saved; });
  process.env.RK_PUSH_BEFORE = before;
  const out = (() => { const r = runAppCheck({ repo, mode: "commit", commit: bad, rules }); return [...(r.lines ?? []), ...(r.errLines ?? [])].join("\n"); })();
  assert.doesNotMatch(out, new RegExp(landed.slice(0, 12)), "the trunk's commit the merge brought in is not judged again");
  assert.match(out, new RegExp(bad.slice(0, 12)), "the branch's own new commit still is");
  void c0;
});
