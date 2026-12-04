import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { makeRepo, read } from "./helpers.mjs";

const bin = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "bin", "rightkit-lint.mjs");
const run = (...args) => spawnSync(process.execPath, [bin, ...args], { encoding: "utf8" });

test("no arguments: usage on stderr, exit 64", () => {
  const result = run();
  assert.equal(result.status, 64);
  assert.match(result.stderr, /usage: rightkit-lint/);
});

test("comments and docs reject unknown commands and flags with 64", () => {
  assert.equal(run("comments").status, 64);
  assert.equal(run("comments", "bogus", "--root", ".").status, 64);
  assert.equal(run("comments", "count", "--nope").status, 64);
  assert.equal(run("docs", "bogus").status, 64);
});

test("comments check and count honour --root, not the script location", () => {
  const root = makeRepo({ "a.rs": "// x\nfn a() {}\n" });
  assert.equal(run("comments", "check", "--root", root).status, 1);
  const adopted = run("comments", "check", "--update", "--root", root);
  assert.equal(adopted.status, 0);
  assert.match(adopted.stdout, /baseline written: 1 comment lines in 1 files/);
  assert.equal(JSON.parse(read(root, "ci/comment-baseline.json")).total, 1);
  assert.equal(run("comments", "check", "--root", root).status, 0);
  assert.match(run("comments", "count", "--root", root).stdout, /1\tcomment lines in 1 files/);
  const listed = run("comments", "list", "a.rs", "--root", root);
  assert.equal(JSON.parse(listed.stdout.trim()).id, "a.rs:1");
});

test("docs check and report honour --root", () => {
  const root = makeRepo({ "AGENTS.md": "x".repeat(20) });
  assert.equal(run("docs", "check", "--root", root).status, 1);
  assert.equal(run("docs", "check", "--update", "--root", root).status, 0);
  assert.equal(run("docs", "check", "--root", root).status, 0);
  const report = JSON.parse(run("docs", "report", "--root", root).stdout);
  assert.equal(report.total, 20);
  assert.equal(report.budget.headroom, 0);
});
