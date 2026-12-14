// orthic#36 proposal 75: preflight runs the publish route's own contract on a push that touches the workflows or the CI scripts.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { publishRouteContract } from "../preflight.mjs";
import { PUBLISH_ROUTE_SUITES } from "./publish-preflight.mjs";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

// The committed workflows and CI scripts, exported into a scratch root the rule runs the contract in.
function tree(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-publish-route-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const skip = (src) => !src.split(path.sep).includes("node_modules");
  for (const sub of [".github", "scripts", "packages/release", "packages/ci/manifest.mjs", "desktop-app-template/package.json", "e2e-app/package.json"]) fs.cpSync(path.join(REPO, sub), path.join(dir, sub), { recursive: true, filter: skip });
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

test("preflight catches a workflow change that would break RustRight C1 before main is pushed", (t) => {
  const root = tree(t);
  const file = ".github/workflows/ci.yml";
  const check = () => publishRouteContract({ root, range: range([file]), checks: [] });
  assert.deepEqual(check(), []);
  fs.appendFileSync(path.join(root, file), "\n# another toolchain install\n");
  assert.match(check()[0].problem, /GC-T25.*C1/);
  fs.unlinkSync(path.join(root, file));
  assert.match(check()[0].problem, /GC-T25.*C1/);
});

test("#2366 requires the reviewed limit split even when the total still fits G16", (t) => {
  const root = tree(t);
  const file = ".github/workflows/ci.yml";
  const pathToWorkflow = path.join(root, file);
  const original = fs.readFileSync(pathToWorkflow, "utf8");
  const native = original.replaceAll("&& 46 || 60", "&& 45 || 60");
  assert.notEqual(native, original, "fixture must reduce the native limit");
  const changed = native.replace("&& 4 || 45", "&& 5 || 45");
  assert.notEqual(changed, native, "fixture must move that minute to hygiene");
  fs.writeFileSync(pathToWorkflow, changed);
  const problems = publishRouteContract({ root, range: range([file]), checks: [] });
  assert.match(problems[0]?.problem ?? "", /workflow differs from the reviewed dispatch plan/);
});

test("GC-T25 forbids automatic push and PR triggers even on another workflow or extension", (t) => {
  const root = tree(t);
  const file = ".github/workflows/extra.yaml";
  for (const on of ["push", "[workflow_dispatch, push]", "pull_request", "pull_request_target", "\n  push:\n    branches: [main]"]) {
    fs.writeFileSync(path.join(root, file), `on: ${on}\n`);
    const problems = publishRouteContract({ root, range: range([file]), checks: [] });
    assert.match(problems[0]?.problem ?? "", /GC-T25/, on);
  }
});

test("the committed publish route passes when a CI script changes", (t) => {
  assert.deepEqual(publishRouteContract({ root: tree(t), range: range(["scripts/ci/gate.mjs"]) }), []);
});

test("either side of the gate contract pin must pass the release checks before dispatch", (t) => {
  const root = tree(t);
  const file = "docs/GATE-CONTRACT.md";
  const pin = "packages/release/contract-nn.json";
  fs.mkdirSync(path.join(root, "docs"), { recursive: true });
  fs.copyFileSync(path.join(REPO, file), path.join(root, file));
  assert.deepEqual(publishRouteContract({ root, range: range([file]) }), []);
  fs.appendFileSync(path.join(root, file), "\nchanged\n");
  for (const changed of [[file], [pin], [file, pin, "scripts/ci/select.mjs"]]) {
    const problems = publishRouteContract({ root, range: range(changed) });
    assert.equal(problems.length, 1);
    assert.match(problems[0].problem, /gate-contract-links.*app-acceptance-admission/);
  }
});

test("a push outside workflows, CI scripts and the pinned contract runs nothing", () => {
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

// rightkit#2228 and rightkit#2261: a package that publishes through this route has its own suite run by it, because
// no other pull-request or push job runs it.
test("the publish route runs the suites of @rightkit/release and @rightkit/ci, every test file of each", () => {
  const globs = PUBLISH_ROUTE_SUITES.filter(([command, args]) => command === "node" && args[0] === "--test").flatMap(([, args]) => args.slice(1));
  for (const glob of ["packages/release/*.test.mjs", "packages/release/gate/*.test.mjs", "packages/ci/*.test.mjs", "scripts/ci/*.test.mjs"]) assert.ok(globs.includes(glob), `${glob} is run`);
  // @rightkit/ci's package.json lists its test files by name; the route's glob must not run fewer.
  const listed = JSON.parse(fs.readFileSync(path.join(REPO, "packages/ci/package.json"), "utf8")).scripts.test.split(/\s+/).filter((word) => word.endsWith(".test.mjs"));
  const present = fs.readdirSync(path.join(REPO, "packages/ci")).filter((name) => name.endsWith(".test.mjs"));
  assert.ok(listed.length > 0);
  for (const name of listed) assert.ok(present.includes(name), `${name}, listed in packages/ci/package.json, is a file the glob runs`);
});

test("G37 refuses a CI caller missing from AA20 before dispatch (#2345)", (t) => {
  const root = tree(t);
  const file = "scripts/ci/qualify-gate-package.mjs";
  const renamed = "scripts/ci/unregistered-gate.mjs";
  fs.renameSync(path.join(root, file), path.join(root, renamed));
  const problems = publishRouteContract({ root, range: range([file, renamed]) });
  assert.ok(problems.some((p) => p.problem.includes("acceptance-callers.test.mjs")));
});
