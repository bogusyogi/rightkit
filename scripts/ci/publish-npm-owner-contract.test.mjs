// publish-npm-owner publishes the exact commit the owner selected: its main-green job must hold the commit rule, and the
// publish job must wait for it and keep its exclusions and provenance. Read from the committed workflow, not a copy.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

const FILE = fileURLToPath(new URL("../../.github/workflows/publish-npm-owner.yml", import.meta.url));
const load = () => parseYaml(fs.readFileSync(FILE, "utf8"));
const text = (job) => (job.steps ?? []).map((s) => String(s.run ?? "")).join("\n");

// Every mutation is a way the exact-commit admission could be undone; each must be caught.
export function assertOwnerDoc(doc) {
  const green = doc.jobs["main-green"]; const publish = doc.jobs.publish;
  const gate = green.steps.find((s) => String(s.run ?? "").includes("scripts/ci/main-green.mjs"));
  assert.ok(gate, "main-green runs scripts/ci/main-green.mjs");
  assert.equal(gate["continue-on-error"], undefined, "main-green must not be allowed to fail");
  assert.equal(green["continue-on-error"], undefined);
  assert.equal(gate.env.COMMIT, "${{ inputs.commit }}", "main-green receives the selected commit");
  assert.match(gate.run, /node scripts\/ci\/main-green\.mjs --commit "\$COMMIT"/);
  assert.match(gate.run, /\^\[0-9a-f\]\{40\}\$/, "the 40-hex shape is checked before the API call");
  assert.equal(publish.needs, "main-green");
  assert.equal(publish["continue-on-error"], undefined);
  assert.equal(publish.permissions["id-token"], "write");
  const run = text(publish);
  assert.match(run, /"\$PACKAGE" == "packages\/release"/);
  assert.match(run, /"\$name" == "@rightkit\/release"/);
  assert.match(run, /npm publish --provenance --access public --ignore-scripts/);
  assert.match(run, /\^@rightkit\/\[a-z0-9-\]\+\$/, "the package name must be an @rightkit package");
  assert.match(run, /private/, "a private package is refused");
  assert.match(run, /package\.json/, "the package folder must exist");
  assert.match(run, /merge-base --is-ancestor "\$COMMIT" origin\/main/);
  return true;
}

test("the committed publish-npm-owner workflow admits the exact commit and the package", () => {
  assert.equal(assertOwnerDoc(load()), true);
});

const mutations = [
  ["main-green drops --commit", (d) => { d.jobs["main-green"].steps[1].run = d.jobs["main-green"].steps[1].run.replace(' --commit "$COMMIT"', ""); }],
  ["main-green loses COMMIT", (d) => { delete d.jobs["main-green"].steps[1].env.COMMIT; }],
  ["main-green ignores failure", (d) => { d.jobs["main-green"].steps[1]["continue-on-error"] = "true"; }],
  ["main-green job ignores failure", (d) => { d.jobs["main-green"]["continue-on-error"] = "true"; }],
  ["publish does not wait for main-green", (d) => { delete d.jobs.publish.needs; }],
  ["publish ignores failure", (d) => { d.jobs.publish["continue-on-error"] = "true"; }],
  ["the gate package exclusion by folder goes", (d) => { d.jobs.publish.steps[0].run = d.jobs.publish.steps[0].run.replace('"$PACKAGE" == "packages/release"', '"$PACKAGE" == "packages/none"'); }],
  ["the gate package exclusion by name goes", (d) => { const s = d.jobs.publish.steps.at(-1); s.run = s.run.replace('"$name" == "@rightkit/release"', '"$name" == "@rightkit/none"'); }],
  ["provenance goes", (d) => { const s = d.jobs.publish.steps.at(-1); s.run = s.run.replace("--provenance ", ""); }],
  ["id-token goes", (d) => { d.jobs.publish.permissions["id-token"] = "read"; }],
  ["the package check goes", (d) => { d.jobs.publish.steps = d.jobs.publish.steps.filter((s) => !/@rightkit\/\[a-z0-9-\]/.test(String(s.run ?? "")) || /main-green/.test(String(s.run ?? ""))); }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertOwnerDoc(doc));
  });
}
