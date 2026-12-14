// Run the cited RightKit controls against this checkout. These tests include
// policy and negative controls. Only the native jobs can prove a real build.
import assert from "node:assert/strict";
import { relative } from "node:path";
import { run } from "node:test";
import { root, rightkitCases, linuxJourneys, requirePasses } from "../gate-regressions.mjs";

const journeys = linuxJourneys();
const controls = process.argv[2] === "--e2e" ? [] : rightkitCases();
assert.ok(process.argv.length === 2 || (process.argv.length === 3 && ["--candidate", "--e2e"].includes(process.argv[2])));
if (process.argv[2] === "--candidate") {
  // #2382 failed here on the real RightKit roots, after the isolated generator
  // controls passed. Requires Cargo metadata, so keep it out of file-only checks.
  controls.push("packages/release/gate/check-reads.test.mjs:every check's key holds the tools on the machine and the checker's code: the step list names them as fingerprints");
}
const expected = [...controls, ...journeys].sort();
const files = [...new Set(expected.map(key => key.slice(0, key.indexOf(":"))))];
const testNamePatterns = expected.map(key => new RegExp("^" + RegExp.escape(key.slice(key.indexOf(":") + 1)) + "$"));
const passed = [];
let failed = false;
for await (const { type, data } of run({ files, cwd: root, testNamePatterns })) {
  if (type === "test:fail") {
    failed = true;
    console.error(data.file, data.name, data.details.error);
  }
  if (type === "test:diagnostic" && data.file?.includes("hosted/")) console.log(data.message);
  if (type !== "test:pass" || data.nesting !== 0 || data.skip || data.todo) continue;
  const id = relative(root, data.file).replaceAll("\\", "/") + ":" + data.name;
  if (expected.includes(id)) passed.push(id);
}
assert.ok(!failed, "RightKit regression failure");
requirePasses(expected, passed);
for (const id of journeys) console.log("E2E pass", id);
console.log("Passed", journeys.length, "Linux journeys and", controls.length, "supporting checks");
