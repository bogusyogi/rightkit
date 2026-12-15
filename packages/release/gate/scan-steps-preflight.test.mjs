import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { CLASS_A_RULES, generateSteps, plan, scanCommand } from "./scan-steps.mjs";

function repository(t, extra = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-preflight-plan-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const files = {
    "package.json": JSON.stringify({ private: true, packageManager: "pnpm@10.24.0" }),
    "pnpm-workspace.yaml": "packages:\n  - packages/*\n",
    "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "packages/app/package.json": JSON.stringify({ name: "@rightkit/app", version: "0.1.0", license: "MIT", scripts: { test: "node --test contract.test.mjs" } }),
    "packages/app/contract.test.mjs": "throw new Error('generation must not execute project tests');\n",
    "ci/gate.config.json": JSON.stringify({ npm: { "rightkit-app": { classATests: { evidence: "standalone Node tests; compiler access is forbidden" } } } }),
    ...extra,
  };
  for (const [name, contents] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true }); fs.writeFileSync(path.join(root, name), contents); }
  const git = (...args) => execFileSync("git", args, { cwd: root, stdio: "pipe" });
  git("init", "-q", "-b", "main"); git("add", "-A");
  git("-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "fixture");
  return root;
}

test("preflight generation preserves declared noncompiling tests in a test-only Node workspace", (t) => {
  const root = repository(t);
  const tests = plan(root, { includeTests: true }).scans.filter((row) => row.kind === "test");
  assert.equal(tests.length, 1); assert.equal(tests[0].class, "A", "the fixture reaches the old placement");
  for (const host of ["linux", "darwin", "win32"]) {
    const { list } = generateSteps(root, { host });
    assert.ok(list.checks.every((row) => row.kind === "node"));
    assert.ok(list.checks.every((row) => !row.id.startsWith("test")));
    const work = list.workspaces.flatMap((row) => [...row.b, ...row.build, ...row.tests]);
    assert.equal(work.length, 1, "exactly one later test, even without a build row");
    const w = list.workspaces[0];
    assert.equal(w.kind, "node"); assert.deepEqual(w.b, []); assert.equal(w.tests.length, 1);
    assert.match(w.tests[0], /pnpm --dir packages\/app run test/);
  }
});

test("preflight generation does not infer Node-only capability from an opaque npm test launcher", (t) => {
  const root = repository(t, { "ci/gate.config.json": "{}\n" });
  const { list } = generateSteps(root, { host: "linux" });
  assert.equal(list.workspaces.length, 1);
  assert.equal(list.workspaces[0].kind, "cargo", "undeclared scripts retain the native compile boundary");
  assert.equal(list.workspaces[0].b.length, 1); assert.deepEqual(list.workspaces[0].tests, []);
});

test("preflight generation retains quiet tests when no hosted shard is declared", (t) => {
  const root = repository(t, { "ci/gate.config.json": JSON.stringify({ npm: { "rightkit-app": { quietTests: true } } }) });
  assert.equal(plan(root, { includeTests: true }).scans.filter((row) => row.kind === "test").length, 0, "old planning left it to CI");
  const { list } = generateSteps(root, { host: "linux" });
  assert.equal(list.workspaces.flatMap((row) => row.b).filter((cmd) => /run test/.test(cmd)).length, 1);
});

test("preflight generation refuses a required deferred check instead of omitting it", (t) => {
  const root = repository(t, { "scripts/generate-index.mjs": "throw new Error('not executed');\n", "INDEX.md": "index\n" });
  assert.throws(() => generateSteps(root, { host: "linux" }), /required row generated-docs.*trusted-root/);
});

test("scan refuses legacy project-test ids before an empty plan could report success", async () => {
  const errors = [];
  assert.equal(CLASS_A_RULES.includes("test"), false);
  for (const id of ["test", "test:npm:app"]) assert.equal(await scanCommand([id], { out() {}, err: (line) => errors.push(line) }), 2);
  assert.ok(errors.every((line) => /project test execution, not preflight/.test(line)));
});
