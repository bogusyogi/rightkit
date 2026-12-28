import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";
import { assertSwiftDoc, proveSwiftMutations, SWIFT_MUTATIONS } from "./swift-workflow-contract.mjs";

test("publish-swift.yml satisfies its contract and every weakening is rejected", () => {
  const doc = parseYaml(fs.readFileSync(new URL("../../.github/workflows/publish-swift.yml", import.meta.url), "utf8"));
  assert.equal(assertSwiftDoc(doc), true);
  assert.deepEqual(proveSwiftMutations(doc), []);
  assert.ok(SWIFT_MUTATIONS.length >= 40);
  const names = SWIFT_MUTATIONS.map(([name]) => name);
  for (const required of ["verify gains contents write", "tag runs for a dry run", "dry run defaults to false", "publications stop sharing one lock", "checkout follows an input", "dispatch value in shell source", "repository secret in the tag step", "extra step in the write job", "preflight missing", "qualify missing", "qualify moved into the tag job", "verify gains the release environment", "verify gains a job secret"]) assert.ok(names.includes(required), required);
});

test("contents: write appears only in the tag job, and the push token is the job token", () => {
  const text = fs.readFileSync(new URL("../../.github/workflows/publish-swift.yml", import.meta.url), "utf8");
  assert.equal(text.match(/contents: write/g).length, 1);
  assert.ok(text.indexOf("contents: write") > text.indexOf("\n  tag:"));
  assert.ok(!/secrets\./.test(text) && !/git push/.test(text.replace(/^#.*$/gm, "")));
});
