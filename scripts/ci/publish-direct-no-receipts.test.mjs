// The signed build receipts are retired (orthic#36 RK-03, bogusyogi/rightkit#2242-#2244): publish-direct.yml takes no acceptance folder and runs no
// gate-admission job. The per-version waiver (bogusyogi/rightkit#2051) stays the only hosted way to upload @rightkit/release. Read from the committed workflow.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

const FILE = fileURLToPath(new URL("../../.github/workflows/publish-direct.yml", import.meta.url));
const TEXT = fs.readFileSync(FILE, "utf8");
const load = () => parseYaml(TEXT);

export function assertNoReceipts(doc) {
  const inputs = doc.on.workflow_dispatch.inputs;
  assert.equal(inputs.gate_acceptance, undefined, "the workflow takes no acceptance folder");
  assert.ok(inputs.gate_acceptance_waiver, "the per-version waiver input stays");
  assert.equal(doc.jobs["gate-admission"], undefined, "no gate-admission job");
  assert.deepEqual(Object.keys(doc.jobs).sort(), ["main-green", "upload"]);
  assert.equal(doc.jobs.upload.needs, "main-green", "the upload waits for main-green alone");
  assert.doesNotMatch(String(doc.jobs.upload.if), /gate-admission/);
  const env = JSON.stringify(doc.jobs.upload.steps);
  assert.doesNotMatch(env, /RK_GATE_ADMISSION_RECORD/, "no step names an admission record");
  assert.doesNotMatch(env, /download-artifact/, "no step fetches a record artifact");
  assert.match(env, /RK_GATE_ADMISSION_WAIVER/, "the waiver still reaches the upload steps");
  return true;
}

test("the committed publish-direct workflow has no gate_acceptance input and no gate-admission job; the waiver stays", () => {
  assert.equal(assertNoReceipts(load()), true);
  assert.doesNotMatch(TEXT, /gate_acceptance:|gate-admission:|needs\.gate-admission/);
});

const mutations = [
  ["the acceptance input returns", (d) => { d.on.workflow_dispatch.inputs.gate_acceptance = { type: "string" }; }],
  ["the gate-admission job returns", (d) => { d.jobs["gate-admission"] = { "runs-on": "ubuntu-24.04", steps: [] }; }],
  ["the waiver input goes", (d) => { delete d.on.workflow_dispatch.inputs.gate_acceptance_waiver; }],
  ["the upload needs the retired job", (d) => { d.jobs.upload.needs = ["main-green", "gate-admission"]; }],
  ["a step names a record again", (d) => { d.jobs.upload.steps[0].env = { RK_GATE_ADMISSION_RECORD: "x" }; }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertNoReceipts(doc));
  });
}
