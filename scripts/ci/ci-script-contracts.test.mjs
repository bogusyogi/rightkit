import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const WORKFLOWS = ["check-live-consumer.yml"];

/** The test files named by the ci-script-contracts command in .gate.toml, which is what preflight runs. */
function listedTests() {
  const gate = fs.readFileSync(path.join(ROOT, ".gate.toml"), "utf8");
  const start = gate.indexOf('id = "ci-script-contracts"');
  assert.ok(start >= 0, ".gate.toml has a ci-script-contracts entry");
  const cmd = /^cmd = "([^"]*)"/m.exec(gate.slice(start));
  assert.ok(cmd, "ci-script-contracts has a cmd line");
  return new Set(cmd[1].split(/\s+/).filter((token) => token.startsWith("scripts/ci/") && token.endsWith(".test.mjs")));
}

/** The scripts the workflows run (every scripts/ci/*.mjs they name). */
function ownedScripts() {
  const names = new Set();
  for (const file of WORKFLOWS) {
    const text = fs.readFileSync(path.join(ROOT, ".github", "workflows", file), "utf8");
    for (const match of text.matchAll(/scripts\/ci\/([A-Za-z0-9._-]+)\.mjs/g)) names.add(`${match[1]}.mjs`);
  }
  return [...names].filter((name) => !name.endsWith(".test.mjs")).sort();
}

test("every test of a script that check-live-consumer runs is named in ci-script-contracts", () => {
  const listed = listedTests();
  const missing = [];
  for (const script of ownedScripts()) {
    const testFile = script.replace(/\.mjs$/, ".test.mjs");
    if (!fs.existsSync(path.join(ROOT, "scripts", "ci", testFile))) continue;
    if (!listed.has(`scripts/ci/${testFile}`)) missing.push(`scripts/ci/${testFile} (for ${script})`);
  }
  assert.deepEqual(missing, [], "add these test files to the ci-script-contracts command in .gate.toml");
});
