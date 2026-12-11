// orthic#36 proposal 75: preflight runs the publish route's own contract on a push that touches the workflows or the CI scripts.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { publishRouteContract } from "../preflight.mjs";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

// The committed workflows and CI scripts, exported into a scratch root the rule runs the contract in.
function tree(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-publish-route-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const skip = (src) => !src.split(path.sep).includes("node_modules");
  for (const sub of [".github", "scripts", "packages/release"]) fs.cpSync(path.join(REPO, sub), path.join(dir, sub), { recursive: true, filter: skip });
  return dir;
}
const range = (changed) => ({ base: "b", head: "h", one: () => changed.join("\n") });

test("a workflow change whose publish.yml drops the contract step fails preflight by name", (t) => {
  const root = tree(t);
  const file = path.join(root, ".github/workflows/publish.yml");
  const text = fs.readFileSync(file, "utf8");
  const mutated = text.replace(/\n\s*- name: Check the publish route's own contract\n(?:\s*#[^\n]*\n)?\s*run: node scripts\/ci\/publish-preflight\.mjs\n/, "\n");
  assert.notEqual(mutated, text, "the fixture must remove publish.yml's publish-preflight step");
  fs.writeFileSync(file, mutated);
  const problems = publishRouteContract({ root, range: range([".github/workflows/publish.yml"]) });
  assert.equal(problems.length, 1, JSON.stringify(problems));
  assert.match(problems[0].problem, /workflow-contract\.mjs \.github\/workflows\/publish\.yml/);
  assert.match(problems[0].problem, /publish-preflight/);
});

test("the committed publish route passes when a CI script changes", (t) => {
  assert.deepEqual(publishRouteContract({ root: tree(t), range: range(["scripts/ci/gate.mjs"]) }), []);
});

test("a push that touches neither the workflows nor the CI scripts runs nothing", () => {
  let ran = 0;
  const spawn = () => { ran += 1; return { status: 1 }; };
  assert.deepEqual(publishRouteContract({ root: "/nonexistent", range: range(["docs/CI.md", "crates/x/src/lib.rs"]), spawn }), []);
  assert.equal(ran, 0);
});

test("an app repository's workflow change runs nothing: the contract scripts are RightKit's own", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-publish-route-app-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.mkdirSync(path.join(dir, ".github/workflows"), { recursive: true });
  let ran = 0;
  assert.deepEqual(publishRouteContract({ root: dir, range: range([".github/workflows/release-candidate.yml"]), spawn: () => { ran += 1; return { status: 1 }; } }), []);
  assert.equal(ran, 0);
});

test("no push range (nothing to compare) runs nothing", () => {
  let ran = 0;
  assert.deepEqual(publishRouteContract({ root: "/nonexistent", range: null, spawn: () => { ran += 1; return { status: 1 }; } }), []);
  assert.equal(ran, 0);
});
