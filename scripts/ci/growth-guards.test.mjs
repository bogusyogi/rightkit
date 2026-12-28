import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { ungatedPackages, unrunNodeTests, vitestInclude } from "./unrun-node-tests.mjs";

const unrun = (gate, tree) => unrunNodeTests({ files: Object.keys(tree), gate, read: (f) => tree[f] ?? "", readJson: (f) => (tree[f] ? JSON.parse(tree[f]) : null) }).map((p) => `${p.subject} ${p.file}`);
const node = (tests) => ({ workspace: { a: { dir: "packages/a", kind: "node", tests } } });
const pkg = (scripts) => JSON.stringify({ scripts });

test("a workspace that names some files leaves the rest unrun", () => {
  const tree = { "packages/a/one.test.mjs": "", "packages/a/gate/two.test.mjs": "", "packages/a/package.json": pkg({ test: "node --test one.test.mjs gate/two.test.mjs" }) };
  assert.deepEqual(unrun(node(["node --test one.test.mjs"]), tree), ["never-run packages/a/gate/two.test.mjs"]);
  assert.deepEqual(unrun(node(["pnpm run test"]), tree), []);
  assert.equal(unrun(node([]), tree).length, 2);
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
