import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { npmUnitCommands, runNpmUnit, testFiles } from "./npm-unit.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const packages = execFileSync("git", ["-C", ROOT, "ls-files", "packages/*/package.json"], { encoding: "utf8" }).split("\n").filter((f) => /^packages\/[^/]+\/package\.json$/.test(f))
  .map((f) => ({ dir: path.dirname(f), manifest: JSON.parse(fs.readFileSync(path.join(ROOT, f), "utf8")) })).filter((p) => p.manifest.private !== true);

test("every public package of this repository has its commands: its closure is built, and its own test script runs", () => {
  assert.ok(packages.length > 40, `${packages.length} packages`);
  for (const { dir, manifest } of packages) {
    const { build, test: tests } = npmUnitCommands(dir, manifest);
    assert.ok(build[1].includes(`${manifest.name}...`), `${manifest.name} is built with what it needs`);
    assert.deepEqual(tests, manifest.scripts?.test ? ["pnpm", ["--dir", dir, "run", "test"]] : null, manifest.name);
  }
});

test("a build that fails is a fail and its tests do not run; a red test is a fail; no test script is said", () => {
  const withTests = packages.find((p) => p.manifest.scripts?.test).dir;
  const without = packages.find((p) => !p.manifest.scripts?.test)?.dir;
  const calls = [];
  const answers = (...codes) => (command, args) => { calls.push(args.at(-1)); return codes.shift(); };
  assert.equal(runNpmUnit(withTests, { run: answers(1) }), "fail");
  assert.deepEqual(calls.splice(0), ["build"]);
  assert.equal(runNpmUnit(withTests, { run: answers(0, 1) }), "fail");
  assert.equal(runNpmUnit(withTests, { run: answers(0, 0) }), "pass");
  assert.deepEqual(calls.splice(0), ["build", "test", "build", "test"]);
  if (without) assert.equal(runNpmUnit(without, { run: answers(0), report: () => {} }), testFiles(path.join(ROOT, without)).length ? "fail" : "allowed-no-test");
  assert.throws(() => runNpmUnit("../elsewhere", { run: answers(0) }), /packages\/<name>/);
});

test("a package with no test script but with test files is a fail, and names them; without test files it is allowed with no test", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "npm-unit-"));
  try {
    const folder = path.join(root, "packages", "fx");
    const write = (file, text = "x\n") => { fs.mkdirSync(path.dirname(path.join(folder, file)), { recursive: true }); fs.writeFileSync(path.join(folder, file), text); };
    write("package.json", JSON.stringify({ name: "@rightkit/fx", version: "1.0.0" }));
    write("src/index.mjs", "export const a = 1;\n");
    write("src/index.test.mjs", "import test from 'node:test';\n");
    write("src/deep/a.spec.ts", "export {};\n");
    write("node_modules/dep/b.test.js", "x\n");
    const messages = [];
    const run = () => 0;
    assert.equal(runNpmUnit("packages/fx", { root, run, report: (text) => messages.push(text) }), "fail");
    assert.match(messages.join("\n"), /packages\/fx\/src\/index\.test\.mjs/);
    assert.match(messages.join("\n"), /packages\/fx\/src\/deep\/a\.spec\.ts/);
    assert.doesNotMatch(messages.join("\n"), /node_modules/, "a dependency's test files are not the package's");
    fs.rmSync(path.join(folder, "src/index.test.mjs"));
    fs.rmSync(path.join(folder, "src/deep"), { recursive: true });
    assert.equal(runNpmUnit("packages/fx", { root, run, report: (text) => messages.push(text) }), "allowed-no-test");
    assert.equal(messages.length, 1, "nothing is reported without test files");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
