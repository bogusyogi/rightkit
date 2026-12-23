// publish-npm-owner publishes the exact commit the owner selected. No green ci run is required (GC-T23a), so the workflow
// has one publish job, no gate on another job, and keeps its own admission checks and provenance. Read from the committed workflow, not a copy.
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
  const publish = doc.jobs.publish;
  assert.ok(publish, "the publish job exists");
  assert.equal(doc.jobs["main-green"], undefined, "no main-green job: a publication never waits for a green ci run");
  assert.deepEqual(Object.keys(doc.jobs), ["publish"], "the only job is publish");
  assert.doesNotMatch(JSON.stringify(doc), /main-green/, "nothing in the workflow references main-green");
  assert.equal(publish.needs, undefined, "publish waits on no other gate");
  assert.equal(publish["continue-on-error"], undefined);
  assert.equal(publish.environment, "release", "publish stays behind the release environment");
  assert.match(text(publish), /\^\[0-9a-f\]\{40\}\$/, "the 40-hex shape is checked before the publish");
  assert.equal(publish.permissions["id-token"], "write");
  const run = text(publish);
  // S6: @rightkit/release publishes here like any other npm package; no folder or name is singled out.
  assert.doesNotMatch(run, /"\$PACKAGE" == "packages\/|"\$name" == "@rightkit\//);
  assert.match(run, /npm publish --provenance --access public --ignore-scripts --tag "\$tag" "\$RUNNER_TEMP\/packed\/package\.tgz"/, "the built archive is published, a prerelease under its own label");
  assert.match(run, /bash scripts\/ci\/pack-npm\.sh "\$PACKAGE" "\$RUNNER_TEMP\/packed"/, "the package is built and packed first");
  assert.match(run, /\^@rightkit\/\[a-z0-9-\]\+\$/, "the package name must be an @rightkit package");
  assert.match(run, /private/, "a private package is refused");
  assert.match(run, /package\.json/, "the package folder must exist");
  assert.match(run, /merge-base --is-ancestor "\$COMMIT" origin\/main/);
  return true;
}

test("the committed publish-npm-owner workflow admits the package with no green-run gate", () => {
  assert.equal(assertOwnerDoc(load()), true);
  assert.doesNotMatch(fs.readFileSync(FILE, "utf8"), /main-green/);
});

const mutations = [
  ["a second job gates publish again", (d) => { d.jobs.gate = { "runs-on": "ubuntu-24.04", steps: [{ run: "true" }] }; d.jobs.publish.needs = "gate"; }],
  ["publish ignores failure", (d) => { d.jobs.publish["continue-on-error"] = "true"; }],
  ["a package exclusion by folder returns", (d) => { d.jobs.publish.steps[0].run += '\nif [[ "$PACKAGE" == "packages/release" ]]; then exit 1; fi'; }],
  ["a package exclusion by name returns", (d) => { const s = d.jobs.publish.steps.at(-1); s.run = 'if [[ "$name" == "@rightkit/release" ]]; then exit 1; fi\n' + s.run; }],
  ["provenance goes", (d) => { const s = d.jobs.publish.steps.at(-1); s.run = s.run.replace("--provenance ", ""); }],
  ["the package is published unbuilt", (d) => { d.jobs.publish.steps = d.jobs.publish.steps.filter((s) => !/pack-npm/.test(String(s.run ?? ""))); }],
  ["a prerelease goes out as latest", (d) => { const s = d.jobs.publish.steps.at(-1); s.run = s.run.replace('--tag "$tag" ', ""); }],
  ["id-token goes", (d) => { d.jobs.publish.permissions["id-token"] = "read"; }],
  ["the package check goes", (d) => { d.jobs.publish.steps = d.jobs.publish.steps.filter((s) => !/@rightkit\/\[a-z0-9-\]/.test(String(s.run ?? ""))); }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertOwnerDoc(doc));
  });
}
