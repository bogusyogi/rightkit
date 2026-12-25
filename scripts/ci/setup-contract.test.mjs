import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { parseYaml } from "./workflow-yaml.mjs";
import { planningWorkflow } from "./shards.mjs";

const readYaml = (file) => parseYaml(fs.readFileSync(new URL(file, import.meta.url), "utf8"));
const ACTION = readYaml("../../.github/actions/rk-setup/action.yml");
const WORKFLOW = readYaml("../../.github/workflows/ci.yml");
const CLOSURE = readYaml("../../.github/workflows/ci-closure.yml");
// ci.yml's jobs plus the closure jobs, which live in ci-closure.yml with its own summary.
const NATIVE = planningWorkflow(WORKFLOW, CLOSURE).jobs;
const PNPM_VERSION = JSON.parse(fs.readFileSync(new URL("../../package.json", import.meta.url), "utf8")).packageManager.match(/^pnpm@([0-9.]+)/)[1];
const setup = (job) => job.steps.find((step) => step.uses === "./.github/actions/rk-setup");

test("CI starts only by correlated dispatch", () => {
  // No push or pull_request trigger (7f88aa123, 9e9f6a23f).
  assert.deepEqual(Object.keys(WORKFLOW.on), ["workflow_dispatch"]);
  for (const input of ["request_id", "expected_sha"]) {
    assert.equal(WORKFLOW.on.workflow_dispatch.inputs[input].required, "true");
    assert.equal(WORKFLOW.on.workflow_dispatch.inputs[input].type, "string");
  }
  assert.match(WORKFLOW["run-name"], /inputs.request_id/);
  const guard = WORKFLOW.jobs["private-repo-guard"].steps[0];
  assert.equal(guard.if, "${{ github.event_name == 'workflow_dispatch' }}");
  assert.deepEqual(guard.env, { RK_REQUEST_ID: "${{ inputs.request_id }}", RK_EXPECTED_SHA: "${{ inputs.expected_sha }}", RK_EXPECTED_TREE: "${{ inputs.expected_tree }}" });
  assert.match(guard.run, /test "\$RK_EXPECTED_SHA" = "\$GITHUB_SHA"/);
  assert.doesNotMatch(guard.run, /\$\{\{/);
  for (const name of ["shards-windows", "shards-macos", "closure-windows", "closure-macos", "mark-green-windows", "mark-green-macos"]) assert.match((NATIVE[name]).if,/github.event_name == 'workflow_dispatch'/);
  assert.equal(setup(WORKFLOW.jobs.ownership).with["ignore-install-scripts"], "true");
  assert.equal(WORKFLOW.jobs.summary.steps.find((step) => step.id === "verdict").if, "${{ github.event_name == 'workflow_dispatch' }}");
});

test("Android compilation has no automatic trigger & validates correlation before setup", () => {
  const android = readYaml("../../.github/workflows/android.yml");
  assert.deepEqual(Object.keys(android.on), ["workflow_dispatch"]);
  for (const input of ["request_id", "expected_sha"]) assert.equal(android.on.workflow_dispatch.inputs[input].required, "true");
  const guard = android.jobs["cargo-ndk-check"].steps[0];
  assert.equal(guard.env.RK_EXPECTED_SHA, "${{ inputs.expected_sha }}");
  assert.match(guard.run, /test "\$RK_EXPECTED_SHA" = "\$GITHUB_SHA"/);
  assert.doesNotMatch(guard.run, /\$\{\{/);
});

test("shared setup keeps install enabled by default and caches only pnpm store", () => {
  assert.equal(ACTION.inputs["install-dependencies"].default, "true");
  assert.equal(ACTION.inputs["install-filter"].default, "");
  assert.equal(ACTION.inputs["ignore-install-scripts"].default, "false");
  const steps = ACTION.runs.steps;
  const install = steps.find((step) => step.name === "Install frozen pnpm dependencies");
  assert.equal(install.if, "${{ inputs.install-dependencies == 'true' }}");
  assert.match(install.run, /pnpm "\$\{args\[@\]\}"/);
  assert.match(install.run, /--frozen-lockfile/);
  assert.equal(install.env.RK_INSTALL_FILTER, "${{ inputs.install-filter }}");
  assert.equal(install.env.RK_IGNORE_INSTALL_SCRIPTS, "${{ inputs.ignore-install-scripts }}");
  const diagnostic = steps.find((step) => step.name === "Print pnpm-lock.yaml patch when the lockfile is stale");
  assert.match(diagnostic.run, /--lockfile-only/);
  assert.match(diagnostic.run, /pnpm "\$\{args\[@\]\}"/);
  assert.deepEqual(diagnostic.env, install.env);
  const cache = steps.find((step) => step.name === "Cache pnpm store");
  assert.equal(cache.uses, "actions/cache@0400d5f644dc74513175e3cd8d07132dd4860809");
  assert.equal(cache.with.path, "${{ steps.pnpm-store.outputs.path }}");
  assert.equal(cache.with.key, `\${{ runner.os }}-pnpm-${PNPM_VERSION}-\${{ hashFiles('pnpm-lock.yaml') }}`);
  assert.equal(steps.find((step) => step.id === "pnpm-store").run, 'echo "path=$(pnpm store path)" >> "$GITHUB_OUTPUT"');
});

test("Swift cache targets SwiftPM build directories with scoped compatibility keys", () => {
  const cache = ACTION.runs.steps.find((step) => step.name === "Cache SwiftPM build products");
  assert.equal(cache.with.path.trimEnd(), ".build\nswift/RightKitSwift/.build");
  assert.match(cache.with.key, /rust-toolchain\.toml/);
  assert.match(cache.with.key, /Package\.resolved/);
  assert.match(cache.with.key, /Package\.swift/);
  assert.match(cache.with.key, /swift\/\*\*\/\*\.swift/);
  assert.doesNotMatch(cache.with.path, /DerivedData/);
});

test("every native job installs the workspace; hygiene installs the release closure without scripts", () => {
  // Rust shards run gate build, whose preflight imports the release package's dependencies (47c4846eb, #2430).
  const jobs = NATIVE;
  for (const name of ["shards-windows", "shards-macos"]) {
    assert.equal(setup(jobs[name]).with["install-dependencies"], "true");
  }
  for (const name of ["closure-windows", "closure-macos"]) assert.equal(setup(jobs[name]).with["install-dependencies"], "true");
  assert.equal(setup(jobs.hygiene).with["install-dependencies"], undefined);
  assert.equal(setup(jobs.hygiene).with["install-filter"], "--filter @rightkit/release...");
  assert.equal(setup(jobs.hygiene).with["ignore-install-scripts"], "true");
  for (const name of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) {
    assert.match(setup(jobs[name]).with.rust, /matrix\.rust|true/);
  }
});

test("shared native matrices wait for hygiene while hygiene stays independent", () => {
  const jobs = NATIVE;
  assert.deepEqual(jobs.hygiene.needs, ["plan"]);
  for (const name of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) {
    assert.deepEqual(jobs[name].needs, ["plan", "hygiene"]);
  }
  assert.ok(jobs.summary.needs.includes("hygiene"));
  assert.ok(CLOSURE.jobs.summary.needs.includes("hygiene"));
  for (const name of ["shards-windows", "shards-macos"]) assert.ok(jobs.summary.needs.includes(name));
  for (const name of ["closure-windows", "closure-macos"]) assert.ok(CLOSURE.jobs.summary.needs.includes(name));
});

test("no dispatch cancels another; ownership stays required outside compile admission", () => {
  assert.equal(WORKFLOW.concurrency["cancel-in-progress"], "false");
  const jobs = WORKFLOW.jobs;
  assert.deepEqual(jobs.ownership.needs, ["plan"]);
  assert.ok(!jobs.hygiene.steps.some((step) => step.run?.includes("right-release ownership")));
  assert.ok(jobs.ownership.steps.some((step) => step.run?.includes("right-release ownership --app .")));
  assert.ok(jobs.summary.needs.includes("ownership"));
  for (const host of ["windows", "macos"]) {
    const marker = jobs[`mark-green-${host}`];
    assert.ok(!marker.needs.includes("ownership"));
    assert.doesNotMatch(marker.if, /needs\.ownership/);
    // ci.yml runs no closure job: ci-closure.test.mjs holds that a run leaving dependents over proves no baseline.
    for (const prerequisite of ["private-repo-guard", "plan", "hygiene", "summary", `shards-${host}`]) assert.ok(marker.needs.includes(prerequisite));
    assert.ok(marker.if.includes(`needs.summary.outputs.${host}_green == 'true'`));
    assert.ok(marker.if.includes(`needs.shards-${host}.result == 'success'`));
    assert.ok(marker.if.includes("needs.plan.outputs.proves_baseline == 'true'"));
    for (const prerequisite of ["private-repo-guard", "plan", "hygiene"]) assert.ok(marker.if.includes(`needs.${prerequisite}.result == 'success'`));
  }
  const scan = jobs.hygiene.steps.find((step) => step.name === "Secret scan (selected crates & packages)");
  assert.match(scan.if, /scan_packages != ''/);
  assert.match(scan.run, /--dirs "\$SCAN_PACKAGES"/);
  assert.equal(scan.env.SCAN_PACKAGES, "${{ needs.plan.outputs.scan_packages }}");
  assert.equal(jobs.plan.outputs.scan_packages, "${{ steps.plan.outputs.scan_packages }}");
});

test("ownership failure or omission blocks aggregate while empty compile baselines remain valid", () => {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-summary-"));
  try {
    const outputs = {
      windows_shard_count: "0", windows_closure_count: "0", macos_shard_count: "0", macos_closure_count: "0", evidence: "[]",
    };
    const fixture = () => ({
      "private-repo-guard": { result: "success" }, plan: { result: "success", outputs }, hygiene: { result: "success" }, ownership: { result: "success" },
      "shards-windows": { result: "skipped" }, "closure-windows": { result: "skipped" }, "shards-macos": { result: "skipped" }, "closure-macos": { result: "skipped" },
    });
    for (const result of ["success", "failure", "cancelled", "skipped", undefined]) {
      const needs = fixture();
      if (result === undefined) delete needs.ownership; else needs.ownership.result = result;
      const out = path.join(scratch, "outputs"); fs.writeFileSync(out, "");
      const run = spawnSync(process.execPath, [fileURLToPath(new URL("./ci-summary.mjs", import.meta.url))], {
        encoding: "utf8", env: { ...process.env, NEEDS: JSON.stringify(needs), GITHUB_SHA: "a".repeat(40), GITHUB_OUTPUT: out, EVIDENCE_DIR: scratch },
      });
      assert.equal(run.status, result === "success" ? 0 : 1, run.stderr);
      assert.equal(fs.readFileSync(out, "utf8"), "windows_green=true\nmacos_green=true\n");
    }
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
});

test("the evidence plan travels to the summary as the ci-plan artifact, never as a job output", () => {
  // Run 40034020934: a 132 KB `evidence` output made the summary step's NEEDS string too long to start bash.
  const plan = WORKFLOW.jobs.plan;
  assert.equal(plan.outputs.evidence, undefined);
  const upload = plan.steps.find((step) => step.name === "Upload evidence plan");
  assert.equal(upload.if, "${{ github.event_name == 'workflow_dispatch' }}");
  assert.equal(upload.with.name, "ci-plan");
  assert.equal(upload.with.path, "${{ runner.temp }}/ci-plan/evidence.json");
  assert.equal(upload.with["if-no-files-found"], "error");
  const summary = WORKFLOW.jobs.summary.steps;
  const download = summary.find((step) => step.with?.name === "ci-plan");
  assert.ok(download?.uses?.startsWith("actions/download-artifact@"));
  assert.equal(download.with.path, "ci-plan");
  assert.ok(summary.indexOf(download) < summary.findIndex((step) => step.id === "verdict"));
  assert.equal(summary.find((step) => step.id === "verdict").env.EVIDENCE_PLAN, "ci-plan/evidence.json");
  for (const job of Object.values(WORKFLOW.jobs)) for (const value of Object.values(job.outputs ?? {})) assert.doesNotMatch(String(value), /outputs\.evidence/);
});

test("the plan job reads no Actions history & no cache marker proves a green run", () => {
  // The last-green resolve step and its `actions: read` went with the automatic triggers (9e9f6a23f).
  const plan = WORKFLOW.jobs.plan;
  assert.deepEqual(plan.permissions, { contents: "read" });
  assert.equal(plan.steps.find((step) => /ci-plan\.mjs/.test(step.run ?? "")).run, 'node scripts/ci/ci-plan.mjs --family shards --evidence-out "$RUNNER_TEMP/ci-plan/evidence.json"');
  for (const job of [plan, WORKFLOW.jobs["mark-green-windows"], WORKFLOW.jobs["mark-green-macos"]]) {
    assert.ok(!job.steps.some((step) => step.uses?.startsWith("actions/cache")), "cache cannot transport green proof");
  }
});

test("shared CI and crates qualification run the same native Windows OpenSSL scripts", () => {
  const publish = readYaml("../../.github/workflows/publish.yml");
  const scripts = [
    ["Select native Windows Perl for vendored OpenSSL", "select-native-perl.ps1"],
    ["Locate native Windows OpenSSL for SQLCipher system crypto", "locate-native-openssl.ps1"],
  ];
  for (const [name, file] of scripts) {
    const call = `& "$env:GITHUB_WORKSPACE/scripts/ci/${file}"`;
    const shared = ACTION.runs.steps.find((step) => step.name === name);
    const qualification = publish.jobs.verify.steps.find((step) => step.name === name);
    assert.equal(shared.if, "${{ inputs.rust == 'true' && runner.os == 'Windows' }}");
    assert.equal(shared.run.trim(), call);
    assert.equal(qualification.if, "${{ needs.plan.outputs.registry == 'crates' && runner.os == 'Windows' }}");
    assert.equal(qualification.run.trim(), call);
    assert.equal(shared.shell, "pwsh");
    assert.equal(qualification.shell, "pwsh");
    const source = fs.readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
    assert.ok(!/secrets|GITHUB_TOKEN|Invoke-WebRequest|Invoke-RestMethod/i.test(source), `${file} must stay offline and secret-free`);
  }
  const locate = fs.readFileSync(new URL("./locate-native-openssl.ps1", import.meta.url), "utf8");
  for (const name of ["OPENSSL_INCLUDE_DIR", "OPENSSL_LIB_DIR"]) assert.ok(locate.includes(name), name);
});
