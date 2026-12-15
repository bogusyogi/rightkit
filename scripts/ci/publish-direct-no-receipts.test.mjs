// Retired signed build receipts stay retired. The current gate source transfers
// authenticated stored-output admission and native proof through the existing uploader.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

const FILE = fileURLToPath(new URL("../../.github/workflows/publish-direct.yml", import.meta.url));
const TEXT = fs.readFileSync(FILE, "utf8");
const load = () => parseYaml(TEXT);

export function assertJoinedGateRoute(doc) {
  const inputs = doc.on.workflow_dispatch.inputs;
  assert.equal(inputs.gate_acceptance, undefined, "no user-supplied acceptance folder");
  assert.ok(inputs.gate_acceptance_waiver, "the existing product-route waiver input is unchanged");
  assert.deepEqual(inputs.source_profile.options, ["product", "gate"]);
  assert.deepEqual(doc.on.workflow_run.workflows, ["publish", "Qualify the gate package on Windows and macOS"]);
  assert.equal(doc.jobs["gate-admission"], undefined, "qualification is not repeated during publication");
  assert.deepEqual(Object.keys(doc.jobs).sort(), ["main-green", "upload"]);
  assert.equal(doc.jobs.upload.needs, "main-green");
  assert.match(doc.jobs["main-green"].if, /inputs\.source_profile != 'gate'/);
  assert.match(doc.jobs.upload.if, /needs\.main-green\.result == 'skipped'/);
  assert.match(doc.jobs.upload.if, /inputs\.source_profile == 'gate'/);
  assert.match(doc.jobs.upload.if, /github\.ref == 'refs\/heads\/main'/);
  assert.equal(doc.jobs.upload.env.PUBLISH_QUALIFIED_SOURCE_DIR, "${{ github.workspace }}/qualified-source");
  const steps = doc.jobs.upload.steps;
  const checkouts = steps.filter((step) => step.uses?.startsWith("actions/checkout@"));
  assert.equal(checkouts.length, 2, "trusted verifier checkout and separate candidate data checkout");
  assert.equal(checkouts[0].with.ref, "${{ github.workflow_sha }}", "candidate input never selects the executable verifier");
  assert.equal(checkouts[0].with.path, undefined);
  assert.equal(checkouts[1].with.path, "qualified-source");
  assert.equal(String(checkouts[1].with["persist-credentials"]), "false");
  assert.deepEqual(checkouts[1].with["sparse-checkout"].trim().split("\n"), ["/Cargo.toml", "/Cargo.lock", "crates/*/Cargo.toml", "crates/*/Cargo.lock"], "candidate checkout contains only source metadata");
  for (const step of steps) assert.doesNotMatch(`${step.run ?? ""} ${step["working-directory"] ?? ""}`, /qualified-source/, "candidate data never supplies an executable step");
  const commands = steps.filter((step) => /reviewed-candidate\.mjs run-qualified/.test(step.run ?? ""));
  assert.equal(commands.length, 3, "identification and the two existing registry upload paths");
  for (const step of commands) {
    assert.match(step.env.PUBLISH_QUALIFIED_PROFILE, /Qualify the gate package on Windows and macOS/);
    assert.equal(step.env.RK_GATE_ADMISSION_RECORD, undefined, "no input or arbitrary path becomes an admission record");
  }
  assert.match(steps.find((step) => step.with?.["sparse-checkout"])?.with["sparse-checkout"], /scripts\/ci\/gate-qualification\.mjs/);
  assert.doesNotMatch(JSON.stringify(steps), /qualify-gate-package\.mjs|gate-release-admission\.mjs|\b(?:npm|pnpm) pack\b|go build|cargo build/, "promotion only verifies and uploads original bytes");
  return true;
}

test("publication accepts the authenticated joined gate source and retains the product source", () => {
  assert.equal(assertJoinedGateRoute(load()), true);
});

const mutations = [
  ["the acceptance input returns", (d) => { d.on.workflow_dispatch.inputs.gate_acceptance = { type: "string" }; }],
  ["the gate-admission job returns", (d) => { d.jobs["gate-admission"] = { "runs-on": "ubuntu-24.04", steps: [] }; }],
  ["the gate trigger goes", (d) => { d.on.workflow_run.workflows = ["publish"]; }],
  ["the profile binding goes", (d) => { delete d.jobs.upload.steps.find((step) => /run-qualified --identify/.test(step.run ?? "")).env.PUBLISH_QUALIFIED_PROFILE; }],
  ["a step names an arbitrary record", (d) => { d.jobs.upload.steps.find((step) => /run-qualified --identify/.test(step.run ?? "")).env.RK_GATE_ADMISSION_RECORD = "input.json"; }],
  ["candidate SHA selects the verifier code", (d) => { d.jobs.upload.steps.find((step) => step.uses?.startsWith("actions/checkout@")).with.ref = "${{ inputs.head_sha }}"; }],
  ["candidate scripts enter the metadata checkout", (d) => { d.jobs.upload.steps.find((step) => step.with?.path === "qualified-source").with["sparse-checkout"] += "\nscripts/ci\n"; }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertJoinedGateRoute(doc));
  });
}
