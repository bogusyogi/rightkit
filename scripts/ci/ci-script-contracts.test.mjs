import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
// The workflows whose scripts are checked by the list: the two owner workflows and the live-consumer check.
const WORKFLOWS = ["publish-crate-owner.yml", "publish-npm-owner.yml", "check-live-consumer.yml"];
// Scripts that the owner runs directly, not through a workflow file.
const DIRECT = ["start-checks.mjs", "publish-crate-batch.mjs", "publish-npm-batch.mjs"];

/** The test files named by the ci-script-contracts command in .gate.toml, which is what preflight runs. */
function listedTests() {
  const gate = fs.readFileSync(path.join(ROOT, ".gate.toml"), "utf8");
  const start = gate.indexOf('id = "ci-script-contracts"');
  assert.ok(start >= 0, ".gate.toml has a ci-script-contracts entry");
  const cmd = /^cmd = "([^"]*)"/m.exec(gate.slice(start));
  assert.ok(cmd, "ci-script-contracts has a cmd line");
  return new Set(cmd[1].split(/\s+/).filter((token) => token.startsWith("scripts/ci/") && token.endsWith(".test.mjs")));
}

/** The scripts the workflows run (every scripts/ci/*.mjs they name) and the direct ones. */
function ownedScripts() {
  const names = new Set(DIRECT);
  for (const file of WORKFLOWS) {
    const text = fs.readFileSync(path.join(ROOT, ".github", "workflows", file), "utf8");
    for (const match of text.matchAll(/scripts\/ci\/([A-Za-z0-9._-]+)\.mjs/g)) names.add(`${match[1]}.mjs`);
  }
  return [...names].filter((name) => !name.endsWith(".test.mjs")).sort();
}

test("the two scripts run directly by the owner are named in ci-script-contracts, with their tests", () => {
  const listed = listedTests();
  assert.ok(listed.has("scripts/ci/start-checks.test.mjs"));
  assert.ok(listed.has("scripts/ci/publish-npm-batch.test.mjs"));
});

test("every test of a script that the owner workflows, check-live-consumer, start-checks or publish-npm-batch run is named in ci-script-contracts", () => {
  const listed = listedTests();
  const missing = [];
  for (const script of ownedScripts()) {
    const testFile = script.replace(/\.mjs$/, ".test.mjs");
    if (!fs.existsSync(path.join(ROOT, "scripts", "ci", testFile))) continue;
    if (!listed.has(`scripts/ci/${testFile}`)) missing.push(`scripts/ci/${testFile} (for ${script})`);
  }
  assert.deepEqual(missing, [], "add these test files to the ci-script-contracts command in .gate.toml");
});
