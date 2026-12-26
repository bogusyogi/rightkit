// Contract of .github/workflows/measure-build.yml: dispatch only, read-only, no secret, pinned actions, the job limits and the inputs.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const FILE = path.join(ROOT, ".github/workflows/measure-build.yml");
const text = fs.readFileSync(FILE, "utf8");
const workflow = parseYaml(text);
const jobs = workflow.jobs;

test("the workflow starts only by hand, with read-only permissions and no secret", () => {
  assert.deepEqual(Object.keys(workflow.on), ["workflow_dispatch"]);
  assert.deepEqual(workflow.permissions, { contents: "read" });
  assert.doesNotMatch(text, /secrets\./);
  assert.doesNotMatch(text, /pull_request|push:|schedule:/);
});

test("the title is quoted, since it holds ': '", () => {
  assert.match(text, /^run-name: ".*: .*"$/m);
});

test("every action is pinned to a full commit SHA", () => {
  for (const job of Object.values(jobs)) {
    for (const step of job.steps) {
      if (step.uses) assert.match(step.uses, /@[0-9a-f]{40}/, `${step.uses} is not pinned`);
    }
  }
});

test("each job is at or below the 60-minute limit, and every job runs bash", () => {
  assert.equal(jobs.plan["timeout-minutes"], "10");
  assert.equal(jobs.measure["timeout-minutes"], "60");
  for (const job of Object.values(jobs)) assert.equal(job.defaults.run.shell, "bash");
});

test("the inputs are the ones asked for, with their choices", () => {
  const inputs = workflow.on.workflow_dispatch.inputs;
  assert.deepEqual(Object.keys(inputs), ["commit", "mode", "crates", "system", "profile", "parallel"]);
  assert.deepEqual(inputs.mode.options, ["crate", "together"]);
  assert.equal(inputs.mode.default, "crate");
  assert.equal(inputs.commit.required, "true");
  assert.deepEqual(inputs.system.options, ["linux", "macos", "windows"]);
  assert.equal(inputs.system.default, "linux");
  assert.deepEqual(inputs.profile.options, ["release", "dev", "both"]);
  assert.equal(inputs.profile.default, "release");
});

test("the systems map to their runners, and the crate jobs take the matrix and the parallel input", () => {
  assert.match(jobs.measure["runs-on"], /'linux' && 'ubuntu-24\.04' \|\| inputs\.system == 'macos' && 'macos-26' \|\| 'windows-2025'/);
  assert.equal(jobs.measure.strategy["max-parallel"], "${{ fromJSON(inputs.parallel) }}");
  assert.equal(jobs.measure.strategy.matrix, "${{ fromJSON(needs.plan.outputs.matrix) }}");
  assert.equal(jobs.measure.strategy["fail-fast"], "false");
});

test("the measurement runs the script for one crate, one profile, one system, and keeps only its JSON", () => {
  const run = jobs.measure.steps.find((s) => s.run && s.run.includes("measure-build.mjs run"));
  assert.ok(run, "a step runs measure-build.mjs run");
  for (const flag of ["--crate", "--profile", "--system", "--commit", "--out"]) assert.match(run.run, new RegExp(flag));
  const upload = jobs.measure.steps.find((s) => s.uses && s.uses.startsWith("actions/upload-artifact@"));
  assert.match(upload.with.path, /measure-build\.json$/);
  assert.equal(upload.with["if-no-files-found"], "error");
});

test("the together mode is one job for the named crates: one measuring step gated by each mode, and the plan's matrix holds one entry", () => {
  const steps = jobs.measure.steps;
  const crate = steps.find((s) => s.run && s.run.includes("measure-build.mjs run --crate"));
  const together = steps.find((s) => s.run && s.run.includes("measure-build.mjs together --crates"));
  assert.ok(crate && together, "both measuring steps exist");
  assert.equal(crate.if, "${{ inputs.mode == 'crate' }}");
  assert.equal(together.if, "${{ inputs.mode == 'together' }}");
  assert.equal(jobs.measure.env.CRATES, "${{ inputs.crates }}");
  const matrix = jobs.plan.steps.find((s) => s.id === "crates");
  assert.match(matrix.run, /measure-build\.mjs matrix "\$CRATES" "\$MODE"/);
  assert.equal(matrix.env.MODE, "${{ inputs.mode }}");
});

test("the together job gets the Vulkan SDK and the Windows Search switch its builds need, as the per-crate job does", () => {
  const vulkan = jobs.measure.steps.find((s) => s.name && s.name.startsWith("Provision the pinned Vulkan SDK"));
  const search = jobs.measure.steps.find((s) => s.name && s.name.startsWith("Switch Windows Search"));
  assert.match(vulkan.if, /inputs\.mode == 'together'/);
  assert.match(search.if, /inputs\.mode == 'together'/);
});

test("the plan refuses a commit that is not a full SHA and a parallel count that is not 1 to 99, before any job", () => {
  const check = jobs.plan.steps.find((s) => s.name === "Check the inputs");
  assert.match(check.run, /\^\[0-9a-f\]\{40\}\$/);
  assert.match(check.run, /\^\(\[1-9\]\[0-9\]\?\)\$/);
});
