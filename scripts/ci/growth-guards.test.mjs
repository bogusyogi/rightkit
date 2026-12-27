import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { SLACK_BYTES, releaseSizeProblems } from "./release-size.mjs";
import { ungatedPackages, unrunNodeTests, vitestInclude } from "./unrun-node-tests.mjs";

const unrun = (gate, tree) => unrunNodeTests({ files: Object.keys(tree), gate, read: (f) => tree[f] ?? "", readJson: (f) => (tree[f] ? JSON.parse(tree[f]) : null) }).map((p) => `${p.subject} ${p.file}`);
const node = (tests) => ({ workspace: { a: { dir: "packages/a", kind: "node", tests } } });
const pkg = (scripts) => JSON.stringify({ scripts });

test("the release package's own case: a workspace that names some files leaves the rest unrun; its runner finds all", () => {
  const tree = { "packages/release/one.test.mjs": "", "packages/release/gate/two.test.mjs": "", "packages/release/package.json": pkg({ test: "node scripts/run-tests.mjs one.test.mjs" }) };
  const gate = (tests) => ({ workspace: { "release-package": { dir: "packages/release", kind: "node", tests } } });
  assert.deepEqual(unrun(gate(["node --test one.test.mjs"]), tree), ["never-run packages/release/gate/two.test.mjs"]);
  assert.deepEqual(unrun(gate(["pnpm run test"]), tree), []);
  assert.equal(unrun(gate([]), tree).length, 2);
});

test("globs, folders, compiled tests and package scripts are followed; a narrowed or unknown run covers nothing", () => {
  const tree = { "packages/a/test/x.test.mjs": "", "packages/a/src/deep/y.test.ts": "" };
  const left = (script) => unrun(node(["pnpm run test"]), { ...tree, "packages/a/package.json": pkg({ test: script }) }).length;
  assert.equal(left('node --test test/*.test.mjs && tsc -p t.json && node --test "dist-test/**/*.test.js"'), 0);
  assert.equal(left("node --test test/ dist-test/*.test.js"), 1, "one star does not cross a folder");
  assert.equal(left("vitest run"), 0);
  for (const narrow of ["vitest run test/x.test.mjs", "node --test --test-name-pattern=one test/*.test.mjs", "mocha", "pnpm run test", "echo node_test"]) assert.equal(left(narrow), 2, narrow);
});

test("a vitest include list is read, and a selection it cannot read is a finding", () => {
  assert.deepEqual(vitestInclude('test: { include: ["test/**/*.test.{ts,tsx}", "src/*.test.ts"] }'), ["test/**/*.test.{ts,tsx}", "src/*.test.ts"]);
  assert.deepEqual(vitestInclude("test: {}"), []);
  for (const text of ["include: files", 'include: ["a", ...more]', 'include: ["a"], exclude: ["b"]']) assert.equal(vitestInclude(text), null, text);
  const tree = { "packages/a/src/x.test.ts": "", "packages/a/package.json": pkg({ test: "vitest run" }), "packages/a/vitest.config.mjs": 'test: { include: ["test/**/*.test.{ts,tsx}"] }' };
  assert.deepEqual(unrun(node(["pnpm run test"]), tree), ["never-run packages/a/src/x.test.ts"]);
  assert.deepEqual(unrun(node(["pnpm run test"]), { ...tree, "packages/a/vitest.config.mjs": "include: files" }), ["vitest-selection packages/a/vitest.config.mjs", "never-run packages/a/src/x.test.ts"]);
});

test("a package that can be published needs a gate workspace (@rightkit/i18n 0.2.2 had none)", () => {
  const packages = new Map([["@rightkit/a", { manifest: {}, dir: "packages/a", file: "packages/a/package.json" }], ["@rightkit/b", { manifest: { private: true }, dir: "packages/b", file: "packages/b/package.json" }]]);
  assert.equal(ungatedPackages({ packages, gate: { workspace: {} } }).length, 1);
  assert.equal(ungatedPackages({ packages, gate: node([]) }).length, 0);
});

test("the release tool only gets smaller, and the limit cannot be raised in the same change", () => {
  const limit = { maxBytes: 100_000, maxFiles: 2, commands: ["package", "upload"] };
  const judge = (over) => releaseSizeProblems({ files: ["packages/release/a.mjs", "packages/release/b.mjs", "packages/release/a.test.mjs", "packages/other/c.mjs"], size: () => 45_000, commands: ["package", "upload"], limit, before: limit, ...over }).map((p) => p.subject);
  assert.deepEqual(judge({}), [], "tests and other packages are not counted");
  assert.deepEqual(judge({ size: () => 50_001 }), ["bytes"]);
  assert.deepEqual(judge({ files: ["a", "b", "c"].map((f) => `packages/release/${f}.sh`), size: () => 30_000 }), ["files"]);
  assert.deepEqual(judge({ size: () => (100_000 - SLACK_BYTES) / 2 - 1 }), ["lower-bytes"], "freed space is given back");
  assert.deepEqual(judge({ commands: ["package", "upload", "scan"] }), ["command:scan"]);
  assert.deepEqual(judge({ commands: ["upload"] }), ["gone:package"]);
  assert.deepEqual(judge({ limit: { ...limit, maxBytes: 110_000, maxFiles: 3 } }), ["raised:maxBytes", "raised:maxFiles"]);
  assert.deepEqual(judge({ commands: ["package", "upload", "scan"], limit: { ...limit, commands: ["package", "upload", "scan"] } }), ["added:scan"]);
  assert.deepEqual(judge({ limit: null }), ["limit"], "deleting the limit does not lift it");
});

test("this repository holds its own limit file", () => {
  const limit = JSON.parse(fs.readFileSync(new URL("../../ci/release-size.json", import.meta.url), "utf8"));
  assert.ok(limit.commands.includes("upload") && Number.isInteger(limit.maxBytes));
});
