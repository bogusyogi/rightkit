// publish-npm-owner publishes the exact commit the owner selected, with provenance, after its own admission checks. A check_only run
// lints, type-checks, tests and packs the named package from any branch, with no environment and no key, and publishes nothing. A run
// that is started again finds its version live: the same integrity counts as done, another integrity is refused. Each rule has a test
// that its refusal holds and one that the case it allows passes. The workflow is read with the repository's strict parser; the publish
// step runs here against the real npm CLI and a local registry that answers as npm's does, with a recorded stand-in for `npm publish`.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";
import { stepBash } from "./step-bash.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const FILE = path.join(ROOT, ".github", "workflows", "publish-npm-owner.yml");
const load = () => parseYaml(fs.readFileSync(FILE, "utf8"));
const CHECKOUT = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1";
const SETUP_NODE = "actions/setup-node@820762786026740c76f36085b0efc47a31fe5020";
const PNPM = "pnpm/action-setup@ea17c68df8912ef543352723c149a84f56e3d413";
const INPUTS = "Check the inputs";
const FOLDER = "The package folder is a public @rightkit package";
const CHECK_INPUTS = "Reject changed package inputs before building";
const SCRIPTS = "The package is an npm unit with a name";
const GATE = "Build the package's closure and run its tests, as the gate's npm unit does";
const VERDICT = "Read the gate's verdict for the package";
const REPORT = "Report the checks that were red";const PUBLISH = "Publish with provenance and read it back";
const INTEGRITY_STEP = "The packed archive's integrity";

const stepsOf = (job) => job.steps ?? [];
const runOf = (job) => stepsOf(job).map((s) => String(s.run ?? "")).join("\n");
export function stepNamed(job, name) {
  const found = stepsOf(job).filter((s) => s.name === name);
  assert.equal(found.length, 1, `exactly one step named "${name}"`);
  return found[0];
}

/** The contract of the workflow's shape. Throws an AssertionError naming the first statement that does not hold. */
export function assertOwnerDoc(doc) {
  const { proof, publish, check } = doc.jobs;
  assert.deepEqual(Object.keys(doc.jobs).sort(), ["check", "proof", "publish"], "a proof, a publication and a check, and no other job");
  assert.ok(doc.on.workflow_dispatch.inputs.proof_runs, "proof_runs is an input");
  assert.equal(doc.on.workflow_dispatch.inputs.proof_runs.type, "string");
  assert.equal(String(doc.on.workflow_dispatch.inputs.proof_runs.default ?? ""), "", "proof_runs is named by a publication and is empty otherwise");
  assert.notEqual(doc.on.workflow_dispatch.inputs.proof_runs.required, true, "the proof is asked of a publication by the proof job, not of a check");
  // The proof reads the named runs with no key: no environment, no secret, no id token, and it is the only job before the publication
  assert.equal(proof.if, "${{ !inputs.check_only }}", "a publication takes its proof");
  assert.equal(proof.environment, undefined, "the proof holds no environment and so no key");
  assert.deepEqual(proof.permissions, { actions: "read", contents: "read" }, "the proof reads the runs of its check, and nothing else");
  assert.equal(String(proof["timeout-minutes"]), "15");
  assert.doesNotMatch(JSON.stringify(proof), /secrets\.|id-token|environment/, "the proof holds no key");
  assert.match(runOf(proof), /node scripts\/ci\/publish-npm-proof\.mjs "\$COMMIT" "\$PACKAGE" "\$\{runs\[@\]\}"/, "the proof is read before anything is published");
  assert.match(stepNamed(proof, "A passed check of this package on this commit's code").env.GITHUB_TOKEN, /github\.token/);
  assert.equal(check.name, "check (${{ inputs.package }}${{ inputs.system != 'linux' && format(', {0}', inputs.system) || '' }})", "the check's job is named as publish-npm-proof.mjs reads it: linux as before");
  assert.equal(doc.jobs["main-green"], undefined, "no main-green job: a publication never waits for a green ci run");
  assert.doesNotMatch(JSON.stringify(doc), /main-green/, "nothing in the workflow references main-green");
  assert.equal(String(doc.on.workflow_dispatch.inputs.check_only.default), "false", "a run publishes unless asked only to check");
  assert.equal(doc.on.workflow_dispatch.inputs.check_only.type, "boolean");
  assert.equal(doc.on.workflow_dispatch.inputs.not_a_proof.type, "boolean");
  assert.equal(String(doc.on.workflow_dispatch.inputs.not_a_proof.default), "false", "the early check is on by default");
  assert.doesNotMatch(JSON.stringify([proof, publish]), /not_a_proof/, "diagnostics cannot change publication");
  assert.deepEqual(doc.permissions, { contents: "read" });
  assert.deepEqual(doc.concurrency, { group: "${{ inputs.check_only && format('publish-npm-check-{0}', github.run_id) || 'publish-npm' }}", queue: "max", "cancel-in-progress": "false" }, "a run queues as a whole: a check by its run, a publication with the other npm publications, and queue max keeps every waiting run");
  assert.equal(publish.if, "${{ !inputs.check_only }}");
  assert.equal(check.if, "${{ inputs.check_only }}");
  assert.equal(publish.needs, "proof", "publish starts only after the proof, and holds no key before it");
  assert.equal(check.needs, undefined, "a check waits on no other gate");
  assert.equal(publish["continue-on-error"], undefined);
  assert.equal(check["continue-on-error"], undefined);
  assert.equal(String(publish["timeout-minutes"]), "60", "a publication has 60 minutes");
  assert.equal(String(check["timeout-minutes"]), "60", "a check has 60 minutes");
  assert.equal(publish.concurrency, undefined, "no job has a queue: the run's queue is the one above");
  assert.equal(check.concurrency, undefined, "no job has a queue: the run's queue is the one above");
  assert.equal(publish.environment, "release", "publish stays behind the release environment");
  assert.equal(stepNamed(publish, PUBLISH)["working-directory"], "${{ inputs.package }}", "the archive is published from its package folder");
  assert.deepEqual(publish.permissions, { contents: "read", "id-token": "write" });
  assert.equal(check.environment, undefined, "a check has no environment");
  assert.equal(check.permissions, undefined, "a check reads only, as the workflow does");
  assert.doesNotMatch(JSON.stringify(check), /secrets\.|id-token|merge-base|environment/, "a check holds no key, no token and needs no main");
  for (const job of [proof, publish, check]) {
    assert.deepEqual(job.defaults, { run: { shell: "bash" } });
    for (const step of stepsOf(job)) {
      const reported = job === check && ["pack", "integrity", "consumer", "test", "typecheck", "tests-ran"].includes(step.id); // the report ends the job red; the integrity and consumer steps read the pack
      if (!reported) assert.equal(step["continue-on-error"], undefined);
      const condition = job === check && (step.name === REPORT || step.name === VERDICT) ? "${{ always() && steps.guard.outcome == 'success' }}" : job === check && step.name === INTEGRITY_STEP ? "${{ steps.pack.outcome == 'success' }}" : job === check && step.id === "consumer" ? "${{ steps.pack.outcome == 'success' }}" : job === check && step.id === "tests-ran" ? "${{ always() && steps.guard.outcome == 'success' }}" : undefined;
      const early = job === check && step.name === CHECK_INPUTS;
      assert.equal(step.if, early ? "${{ !inputs.not_a_proof && github.sha != inputs.commit }}" : condition, "no step is skipped except by its own condition");
      assert.doesNotMatch(String(step.run ?? ""), /\$\{\{/, "inputs reach a script through env only");
    }
  }
  const run = runOf(publish);
  assert.match(run, /\^\[0-9a-f\]\{40\}\$/, "the 40-hex shape is checked before the publish");
  assert.match(run, /^\s*if \[ -n "\$live" \]/m, "a version already live is read, not published again");
  assert.match(run, /\[ "\$live" = "\$mine" \] \|\| \{/, "a live version with another integrity is refused");
  // S6: @rightkit/release publishes here like any other npm package; no folder or name is singled out.
  assert.doesNotMatch(run, /"\$PACKAGE" == "packages\/|"\$name" == "@rightkit\//);
  assert.match(run, /npm publish --provenance --access public --ignore-scripts --tag "\$tag" "\$RUNNER_TEMP\/packed\/package\.tgz"/, "the built archive is published, a prerelease under its own label");
  assert.match(run, /bash scripts\/ci\/pack-npm\.sh "\$PACKAGE" "\$RUNNER_TEMP\/packed"/, "the package is built and packed first");
  assert.match(run, /\^@rightkit\/\[a-z0-9-\]\+\$/, "the package name must be an @rightkit package");
  assert.match(run, /private/, "a private package is refused");
  assert.match(run, /package\.json/, "the package folder must exist");
  assert.match(runOf(publish), /merge-base --is-ancestor "\$COMMIT" origin\/main/, "a publication is from main");
  // The check: admission, the package's own scripts, the build and pack, then lint, types and tests, with no key
  const checkRun = runOf(check);
  const early = stepNamed(check, CHECK_INPUTS);
  assert.deepEqual(early.env, { PACKAGE: "${{ inputs.package }}", COMMIT: "${{ inputs.commit }}" });
  assert.match(early.run, /npmStartDifferences\("\.", GITHUB_SHA, COMMIT, \[PACKAGE\]\)/);
  assert.match(early.run, /if \(changed\.length\) throw/);
  const at = stepsOf(check).indexOf(early);
  const setup = stepsOf(check).findIndex((step) => step.uses === SETUP_NODE);
  assert.ok(setup >= 0 && setup < at, "the early check runs with the selected Node version");
  for (const step of [stepsOf(check).find((s) => s.uses === PNPM), stepNamed(check, SCRIPTS), ...stepsOf(check).filter((s) => ["pack", "test", "typecheck"].includes(s.id))]) {
    assert.ok(at < stepsOf(check).indexOf(step), "the early check precedes setup, packaging and tests");
  }
  assert.match(checkRun, /\^\[0-9a-f\]\{40\}\$/, "the commit shape is checked for a check too");
  assert.match(checkRun, /bash scripts\/ci\/pack-npm\.sh "\$PACKAGE" "\$RUNNER_TEMP\/packed"/, "a check packs the package");
  assert.doesNotMatch(checkRun, /npm publish/, "a check publishes nothing");
  // The gate's npm unit runs the build of the closure and the package's test script (gate.mjs); the check reads the gate's verdict.
  const gate = stepNamed(check, GATE).run;
  assert.match(gate, /node scripts\/ci\/npm-unit\.mjs "\$PACKAGE" 2>&1 \| tee "\$RUNNER_TEMP\/test\.log"/, "the check runs the package as the gate's npm unit does");
  assert.match(checkRun, /git fetch -q --no-tags origin "\$GITHUB_SHA" && git checkout "\$GITHUB_SHA" -- scripts\/ci/, "a check brings its own scripts: the tested commit may be older");
  assert.doesNotMatch(checkRun, /run lint|run typecheck/, "the gate's npm unit has no lint or type-check step, so none runs here");
  const order = ["pack-npm.sh", "npm-unit.mjs"].map((s) => checkRun.indexOf(s));
  assert.ok(order.every((at, i) => at >= 0 && (i === 0 || at > order[i - 1])), "pack, then the gate's unit");
  assert.equal(stepNamed(check, VERDICT).env.STATUS, "${{ steps.test.outputs.status }}", "the verdict is the unit's own");
  // Each check after the guard runs whatever the one before found; the report at the end is the step that ends the job red, with a line per red check
  const guard = stepsOf(check).find((s) => s.name === SCRIPTS);
  assert.equal(guard.id, "guard", "the guard is named so the checks after it can read it");
  assert.match(String(stepsOf(check).find((s) => s.id === "typecheck").run), /pnpm --filter "\$name" run --if-present typecheck/, "the type-check runs after the closure is built");
  for (const id of ["pack", "test", "typecheck"]) {
    const step = stepsOf(check).find((s) => s.id === id);
    assert.ok(step, `a check step with id ${id}`);
    assert.equal(String(step["continue-on-error"]), "true", `${id} runs whatever the one before found`);
  }
  const report = stepNamed(check, REPORT);
  assert.equal(stepsOf(check).at(-1), report, "the report is the last step of a check");
  assert.equal(report.if, "${{ always() && steps.guard.outcome == 'success' }}", "the report runs when the guard passed, and not after a set-up that failed");
  assert.match(report.run, /exit "\$failed"/, "the job ends red when a check was red");
  assert.match(report.run, /red: /, "each red check is named on its own line");
  assert.deepEqual(publish.permissions, { contents: "read", "id-token": "write" }, "the publish job reads no run: the proof does");
  assert.equal(doc["run-name"], "publish-npm-owner ${{ inputs.check_only && 'check' || 'publish' }} @ ${{ inputs.commit }}: ${{ inputs.package }}", "the title names its kind and its commit first, so the commit lies within 120 characters");
  const integrity = stepNamed(check, INTEGRITY_STEP);
  assert.equal(integrity.id, "integrity", "the integrity step is named so the report can read it");
  assert.equal(integrity.if, "${{ steps.pack.outcome == 'success' }}", "the integrity is read from a packed archive only");
  assert.equal(String(integrity["continue-on-error"]), "true", "the integrity step does not stop the checks after it");
  assert.match(integrity.run, /GITHUB_STEP_SUMMARY/, "the integrity goes into the summary");
  assert.match(integrity.run, /createHash\("sha512"\)/, "the integrity is the sha512 npm stores");
  assert.equal(stepNamed(check, REPORT).env?.INTEGRITY, "${{ steps.integrity.outcome }}", "a failed integrity step is named by the report");
  assert.match(runOf(publish), /dist-tags\.latest/, "a stable version reads the live latest");
  assert.match(runOf(publish), /is not higher than the live latest/, "a stable version that is not higher than the live latest is refused");
  assert.match(runOf(publish), /--prefer-online/, "the registry is read again after the upload, not from a cached packument");
  assert.match(runOf(publish), /the registry does not hold the archive packed here/, "the registry's integrity is compared with the packed archive");
  assert.equal(stepsOf(check).some((s) => s.uses === SETUP_NODE), true);
  assert.equal(stepsOf(check).some((s) => s.uses === PNPM), true);
  assert.equal(stepsOf(check)[0].name, INPUTS);
  assert.equal(stepsOf(publish)[0].name, INPUTS);
  return true;
}

test("the committed publish-npm-owner workflow holds its contract", () => {
  assert.equal(assertOwnerDoc(load()), true);
  assert.doesNotMatch(fs.readFileSync(FILE, "utf8"), /main-green/);
});

const mutations = [
  ["the early check is absent", (d) => { d.jobs.check.steps = d.jobs.check.steps.filter((s) => s.name !== CHECK_INPUTS); }],
  ["the early check skips changed inputs", (d) => { stepNamed(d.jobs.check, CHECK_INPUTS).if = "${{ github.sha == inputs.commit }}"; }],
  ["diagnostics are enabled by default", (d) => { d.on.workflow_dispatch.inputs.not_a_proof.default = "true"; }],
  ["the early check ignores differences", (d) => { stepNamed(d.jobs.check, CHECK_INPUTS).run = "exit 0"; }],
  ["pnpm is installed before the early check", (d) => {
    const steps = d.jobs.check.steps;
    const [pnpm] = steps.splice(steps.findIndex((s) => s.uses === PNPM), 1);
    steps.splice(steps.indexOf(stepNamed(d.jobs.check, CHECK_INPUTS)), 0, pnpm);
  }],
  ["the early check runs after packing", (d) => {
    const steps = d.jobs.check.steps;
    const [early] = steps.splice(steps.indexOf(stepNamed(d.jobs.check, CHECK_INPUTS)), 1);
    steps.splice(steps.findIndex((s) => s.id === "pack") + 1, 0, early);
  }],
  ["a second job gates publish again", (d) => { d.jobs.gate = { "runs-on": "ubuntu-24.04", steps: [{ run: "true" }] }; d.jobs.publish.needs = "gate"; }],
  ["the publication no longer waits for its proof", (d) => { delete d.jobs.publish.needs; }],
  ["the proof holds the environment", (d) => { d.jobs.proof.environment = "release"; }],
  ["the proof takes the key", (d) => { d.jobs.proof.steps.push({ name: "Key", env: { NODE_AUTH_TOKEN: "${{ secrets.NPM_TOKEN }}" }, run: "true" }); }],
  ["the proof reads no run", (d) => { d.jobs.proof.steps = d.jobs.proof.steps.filter((x) => !/publish-npm-proof/.test(String(x.run ?? ""))); }],
  ["the proof is skipped for a publication", (d) => { delete d.jobs.proof.if; }],
  ["the check is not named by its package", (d) => { d.jobs.check.name = "check"; }],
  ["proof_runs is not an input", (d) => { delete d.on.workflow_dispatch.inputs.proof_runs; }],
  ["publish ignores failure", (d) => { d.jobs.publish["continue-on-error"] = "true"; }],
  ["a package exclusion by folder returns", (d) => { d.jobs.publish.steps[0].run += '\nif [[ "$PACKAGE" == "packages/release" ]]; then exit 1; fi'; }],
  ["a package exclusion by name returns", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH); s.run = 'if [[ "$name" == "@rightkit/release" ]]; then exit 1; fi\n' + s.run; }],
  ["provenance goes", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH); s.run = s.run.replace("--provenance ", ""); }],
  ["the package is published unbuilt", (d) => { d.jobs.publish.steps = stepsOf(d.jobs.publish).filter((s) => !/pack-npm/.test(String(s.run ?? ""))); }],
  ["a prerelease goes out as latest", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH); s.run = s.run.replace('--tag "$tag" ', ""); }],
  ["id-token goes", (d) => { d.jobs.publish.permissions["id-token"] = "read"; }],
  ["the package check goes", (d) => { d.jobs.publish.steps = stepsOf(d.jobs.publish).filter((s) => !/@rightkit\/\[a-z0-9-\]/.test(String(s.run ?? ""))); }],
  ["a live version is refused again, whatever its integrity", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH); s.run = s.run.replace(/if \[ -n "\$live" \][\s\S]*?\nfi\n/, 'if npm view "$name@$version" version >/dev/null 2>&1; then echo "::error::already on npm"; exit 1; fi\n'); }],
  ["a live version with another integrity is accepted as done", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH); s.run = s.run.replace('[ "$live" = "$mine" ] ||', "true ||"); }],
  ["a check takes the npm key", (d) => { d.jobs.check.env = { NODE_AUTH_TOKEN: "${{ secrets.NPM_TOKEN }}" }; }],
  ["a check takes the release environment", (d) => { d.jobs.check.environment = "release"; }],
  ["a check needs main", (d) => { d.jobs.check.steps.splice(1, 0, { name: "The commit is on main", run: 'git merge-base --is-ancestor "$COMMIT" origin/main' }); }],
  ["a check runs a lint step of its own", (d) => { d.jobs.check.steps.push({ name: "Lint", run: 'pnpm --dir "$PACKAGE" run lint' }); }],
  ["a check skips the gate unit", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => !/npm-unit\.mjs/.test(String(s.run ?? ""))); }],
  ["a check does not pack", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => !/pack-npm/.test(String(s.run ?? ""))); }],
  ["a check publishes", (d) => { d.jobs.check.steps.push({ name: "Publish", run: 'npm publish --provenance --access public "$RUNNER_TEMP/packed/package.tgz"' }); }],
  ["a check stops at its first red", (d) => { const step = stepsOf(d.jobs.check).find((s) => s.id === "test"); delete step["continue-on-error"]; }],
  ["the report is not last", (d) => { const steps = stepsOf(d.jobs.check); const at = steps.findIndex((s) => s.name === REPORT); const [report] = steps.splice(at, 1); steps.splice(steps.indexOf(steps.find((s) => s.id === "pack")), 0, report); }],
  ["the report runs with no guard", (d) => { stepNamed(d.jobs.check, REPORT).if = "${{ always() }}"; }],
  ["the report is left out", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => s.name !== REPORT); }],
  ["the publish job reads the runs", (d) => { d.jobs.publish.permissions.actions = "read"; }],
  ["a stable version takes latest without a look", (d) => { const step = stepNamed(d.jobs.publish, PUBLISH); step.run = step.run.replace("is not higher than the live latest", "is ignored"); }],
  ["the upload is not compared with the packed archive", (d) => { const step = stepNamed(d.jobs.publish, PUBLISH); step.run = step.run.replace("the registry does not hold the archive packed here", "the registry holds a version"); }],
  ["the registry is read from the cache after the upload", (d) => { const step = stepNamed(d.jobs.publish, PUBLISH); step.run = step.run.replace(" --prefer-online", ""); }],
  ["the integrity is not in the summary", (d) => { stepNamed(d.jobs.check, INTEGRITY_STEP).run = "set -euo pipefail"; }],
  ["the title leads with the package", (d) => { d["run-name"] = "publish-npm-owner ${{ inputs.package }} @ ${{ inputs.commit }}"; }],
  ["the publish queue is shared with the crates", (d) => { d.concurrency.group = "publish"; }],
  ["a check holds the publish queue", (d) => { d.concurrency.group = "publish-npm"; }],
  ["the queue drops the waiting runs", (d) => { delete d.concurrency.queue; }],
  ["the queue keeps fewer than every waiting run", (d) => { d.concurrency.queue = 1; }],
  ["a job queues on its own", (d) => { d.jobs.publish.concurrency = { group: "publish-npm", "cancel-in-progress": false }; }],
  ["publish has the old 15 minutes", (d) => { d.jobs.publish["timeout-minutes"] = 15; }],
  ["the archive is published from the repository root", (d) => { delete stepNamed(d.jobs.publish, PUBLISH)["working-directory"]; }],
  ["a check has the old 15 minutes", (d) => { d.jobs.check["timeout-minutes"] = 15; }],
  ["check_only is text, not a switch", (d) => { d.on.workflow_dispatch.inputs.check_only.type = "string"; }],
  ["a publication can be started without its environment", (d) => { delete d.jobs.publish.environment; }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertOwnerDoc(doc), (error) => error instanceof assert.AssertionError);
  });
}

// ---- behaviour: the admission, the package's scripts and the publish against a local registry ----------------------------------

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = (prefix) => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); made.push(dir); return dir; };
const SHA = "c".repeat(40);
const INPUT_DEFAULTS = { package: "packages/fx-npm", commit: SHA, check_only: "false", system: "linux" };
const CTX_SECRETS = { NPM_TOKEN: "stand-in-npm-token" };

const evaluate = (text, ctx) => {
  const whole = /^\$\{\{\s*([\w.]+)\s*\}\}$/.exec(String(text));
  if (whole) {
    const value = whole[1].split(".").reduce((node, key) => node?.[key], ctx);
    if (value === undefined) throw new Error(`the test has no value for ${whole[1]}`);
    return String(value);
  }
  if (String(text).includes("${{")) throw new Error(`the test does not evaluate ${text}`);
  return String(text);
};

/** Runs one named step of a job as the runner does: bash -eo pipefail, the step's env from the file, the test's values for the rest. */
async function runStep(doc, job, name, { cwd, inputs = {}, extra = {} }) {
  const step = stepNamed(doc.jobs[job], name);
  const ctx = { inputs: { ...INPUT_DEFAULTS, ...inputs }, github: { sha: SHA, run_id: "1", ref: inputs.ref ?? "refs/heads/main" }, secrets: CTX_SECRETS };
  const runnerTemp = tmp("rk-npm-runner-");
  const output = path.join(runnerTemp, "github-output");
  fs.writeFileSync(output, "");
  const bin = extra.bin;
  delete extra.bin;
  const env = {
    PATH: bin ? `${bin}${path.delimiter}${process.env.PATH}` : process.env.PATH, HOME: runnerTemp, RUNNER_TEMP: runnerTemp, GITHUB_OUTPUT: output,
    GITHUB_REPOSITORY: "bogusyogi/rightkit", ...Object.fromEntries(Object.entries(step.env ?? {}).map(([k, v]) => [k, evaluate(v, ctx)])),
    ...extra,
  };
  const file = path.join(tmp("rk-npm-step-"), "step.sh");
  fs.writeFileSync(file, String(step.run));
  return new Promise((resolve) => {
    const child = spawn(stepBash(), ["--noprofile", "--norc", "-eo", "pipefail", file], { cwd, env });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("close", (status) => resolve({ status, stdout, stderr, output: stdout + stderr }));
  });
}

/** A package folder as the owner names it, with the scripts a publication needs. */
function packageFolder({ scripts = { lint: "true", typecheck: "true", test: "true" }, name = "@rightkit/fx-npm", version = "1.2.3", privateFlag = false } = {}) {
  const dir = tmp("rk-npm-repo-");
  fs.mkdirSync(path.join(dir, "packages", "fx-npm"), { recursive: true });
  fs.writeFileSync(path.join(dir, "packages", "fx-npm", "package.json"), JSON.stringify({ name, version, private: privateFlag, scripts }));
  return dir;
}

const integrityOf = (bytes) => `sha512-${crypto.createHash("sha512").update(bytes).digest("base64")}`;

/** npm's registry as npm reads it: a packument with the versions that are live, 404 for an unknown package. */
function registry(live) {
  return (req, res) => {
    const name = decodeURIComponent((req.url ?? "/").slice(1)).split("?")[0];
    const versions = live[name];
    if (!versions) { res.writeHead(404, { "content-type": "application/json" }); res.end(JSON.stringify({ error: "Not found" })); return; }
    const body = { name, "dist-tags": { latest: Object.keys(versions).at(-1) }, versions };
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify(body));
  };
}

async function withRegistry(live, body) {
  const server = http.createServer(registry(live));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    return await body(`http://127.0.0.1:${server.address().port}/`);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

/** A stand-in `npm`: `publish` is recorded and succeeds, everything else is the real npm, reading the local registry only. */
function npmShim({ registryUrl, publishedFlag, log }) {
  const bin = tmp("rk-npm-bin-");
  const real = spawnSync(stepBash(), ["-c", "command -v npm"], { encoding: "utf8" }).stdout.trim();
  fs.writeFileSync(path.join(bin, "npm"), `#!/usr/bin/env bash\nif [ "$1" = publish ]; then echo "$*" >> "${log}"; touch "${publishedFlag}"; exit 0; fi\nexec "${real}" "$@"\n`, { mode: 0o755 });
  return { bin, env: { npm_config_registry: registryUrl, npm_config_cache: tmp("rk-npm-cache-"), npm_config_update_notifier: "false" } };
}

const packedFolder = (bytes) => {
  const runnerTemp = tmp("rk-npm-packed-");
  fs.mkdirSync(path.join(runnerTemp, "packed"));
  fs.writeFileSync(path.join(runnerTemp, "packed", "package.tgz"), bytes);
  return runnerTemp;
};

test("a) the admission: a package is an @rightkit package, not private; the commit is 40 hex; a check needs no main", async () => {
  const doc = load();
  const folder = packageFolder();
  const run = (inputs) => runStep(doc, "publish", INPUTS, { cwd: folder, inputs });
  assert.equal((await run({})).status, 0);
  assert.equal((await run({ commit: "abc" })).status, 1, "a short commit is refused");
  assert.equal((await run({ package: "packages/Bad_Name" })).status, 1, "a package folder outside packages/<name> is refused");
  const check = (inputs) => runStep(doc, "check", INPUTS, { cwd: folder, inputs: { check_only: "true", ...inputs } });
  assert.equal((await check({})).status, 0, "a check passes the same inputs");
  assert.equal((await check({ commit: "abc" })).status, 1, "a check refuses a short commit too");
  const branch = await runStep(doc, "publish", INPUTS, { cwd: folder, inputs: { ref: "refs/heads/feature" } });
  assert.equal(branch.status, 1, "a publication refuses a ref other than main by itself");
  assert.match(branch.output, /publish from main, not refs\/heads\/feature/);
  const notRightkit = packageFolder({ name: "other-scope" });
  const folderRun = (dir, job) => runStep(doc, job, FOLDER, { cwd: dir, inputs: { check_only: job === "check" ? "true" : "false" } });
  const refused = await folderRun(notRightkit, "check");
  assert.equal(refused.status, 1);
  assert.match(refused.output, /not an @rightkit\/<name> package/);
  const privateFolder = packageFolder({ privateFlag: true });
  const privateRefused = await folderRun(privateFolder, "publish");
  assert.equal(privateRefused.status, 1);
  assert.match(privateRefused.output, /is private/);
  assert.equal((await folderRun(folder, "check")).status, 0, "a public @rightkit package passes");
});

test("a) the package's own scripts: a check needs none of them; the gate decides what runs for each package, and a package with no scripts is checked", async () => {
  const doc = load();
  const bare = packageFolder({ scripts: {} });
  assert.equal((await runStep(doc, "check", SCRIPTS, { cwd: bare, inputs: { check_only: "true" } })).status, 0, "no script is required by the guard");
});

test("h) a run started again: the same integrity counts as done and publishes nothing; another integrity is refused; a new version is published", async () => {
  const doc = load();
  const folder = packageFolder();
  const tarball = Buffer.from("stand-in archive bytes");
  const mine = integrityOf(tarball);
  const runnerTemp = packedFolder(tarball);
  const log = path.join(tmp("rk-npm-log-"), "publish.log");
  const published = path.join(tmp("rk-npm-flag-"), "published");
  const version = (integrity) => ({ "1.2.3": { name: "@rightkit/fx-npm", version: "1.2.3", dist: { integrity, tarball: "http://127.0.0.1/fx.tgz" } } });
  const publish = async (live, extra = {}) => withRegistry(live, (registryUrl) => {
    const shim = npmShim({ registryUrl, publishedFlag: published, log });
    return runStep(doc, "publish", PUBLISH, { cwd: path.join(folder, "packages", "fx-npm"), extra: { bin: shim.bin, ...shim.env, RUNNER_TEMP: runnerTemp, NPM_TOKEN: "stand-in-npm-token", PACKAGE: "packages/fx-npm", COMMIT: SHA, ...extra } });
  });
  const again = await publish({ "@rightkit/fx-npm": version(mine) });
  assert.equal(again.status, 0, again.stderr);
  assert.match(again.stdout + again.output, /already live with the same integrity/);
  assert.equal(fs.existsSync(log), false, "nothing is published again");
  const other = await publish({ "@rightkit/fx-npm": version("sha512-" + Buffer.from("other").toString("base64")) });
  assert.equal(other.status, 1, "another integrity is refused");
  assert.match(other.output, /is live with integrity/);
  assert.equal(fs.existsSync(log), false);
});

test("h) a version not yet live is published with provenance and its build; a prerelease goes under its own label", async () => {
  const doc = load();
  const folder = packageFolder({ version: "1.2.4-rc.1" });
  const tarball = Buffer.from("stand-in archive bytes");
  const runnerTemp = packedFolder(tarball);
  const log = path.join(tmp("rk-npm-log-"), "publish.log");
  const published = path.join(tmp("rk-npm-flag-"), "published");
  // The registry lists the version once the shim has recorded the publish; before that the package does not exist.
  const listed = () => (fs.existsSync(published) ? { "@rightkit/fx-npm": { "1.2.4-rc.1": { name: "@rightkit/fx-npm", version: "1.2.4-rc.1", dist: { integrity: integrityOf(tarball) } } } } : {});
  const server = http.createServer((req, res) => registry(listed())(req, res));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  let result;
  try {
    const shim = npmShim({ registryUrl: `http://127.0.0.1:${server.address().port}/`, publishedFlag: published, log });
    result = await runStep(doc, "publish", PUBLISH, { cwd: path.join(folder, "packages", "fx-npm"), extra: { bin: shim.bin, ...shim.env, RUNNER_TEMP: runnerTemp, NPM_TOKEN: "stand-in-npm-token", PACKAGE: "packages/fx-npm", COMMIT: SHA } });
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
  assert.equal(result.status, 0, result.stderr);
  const recorded = fs.readFileSync(log, "utf8");
  assert.match(recorded, /publish --provenance --access public --ignore-scripts --tag rc /, "a prerelease goes under its own label, with provenance");
  assert.match(result.stdout, /@rightkit\/fx-npm@1\.2\.4-rc\.1 published with provenance/);
});

// ---- round five: latest, the registry's integrity after the upload, and the integrity of the check ----

const TARBALL = Buffer.from("stand-in archive bytes");

/** The registry as it is before the publish, and with the published version once the shim has recorded the publish. */
function registryAfterPublish(live, version, integrity, publishedFlag) {
  return (req, res) => {
    const before = live["@rightkit/fx-npm"] ?? {};
    const listed = fs.existsSync(publishedFlag)
      ? { "@rightkit/fx-npm": { ...before, [version]: { name: "@rightkit/fx-npm", version, dist: { integrity } } } }
      : live;
    registry(listed)(req, res);
  };
}

/** Runs the publish step for one version against a registry that lists `live`; `shown` is the integrity the registry shows after it. */
async function publishVersion({ version, live, shown = null }) {
  const doc = load();
  const folder = packageFolder({ version });
  const runnerTemp = packedFolder(TARBALL);
  const log = path.join(tmp("rk-npm-log-"), "publish.log");
  const published = path.join(tmp("rk-npm-flag-"), "published");
  const server = http.createServer(registryAfterPublish(live, version, shown ?? integrityOf(TARBALL), published));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const shim = npmShim({ registryUrl: `http://127.0.0.1:${server.address().port}/`, publishedFlag: published, log });
    const result = await runStep(doc, "publish", PUBLISH, {
      cwd: path.join(folder, "packages", "fx-npm"),
      extra: { bin: shim.bin, ...shim.env, RUNNER_TEMP: runnerTemp, NPM_TOKEN: "stand-in-npm-token", PACKAGE: "packages/fx-npm", COMMIT: SHA },
    });
    return { ...result, logged: fs.existsSync(log) ? fs.readFileSync(log, "utf8") : "" };
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}
const liveAt = (...versions) => ({ "@rightkit/fx-npm": Object.fromEntries(versions.map((v) => [v, { name: "@rightkit/fx-npm", version: v, dist: { integrity: "sha512-old" } }])) });

test("latest: a stable version takes latest only when it is higher than the live latest; a lower one is refused and publishes nothing", async () => {
  const lower = await publishVersion({ version: "1.2.4", live: liveAt("1.2.5") });
  assert.equal(lower.status, 1, lower.output);
  assert.match(lower.output, /is not higher than the live latest 1\.2\.5/);
  assert.equal(lower.logged, "", "nothing is published");
  const higher = await publishVersion({ version: "1.2.6", live: liveAt("1.2.5") });
  assert.equal(higher.status, 0, higher.output);
  assert.match(higher.logged, /--tag latest/);
  const overPrerelease = await publishVersion({ version: "1.2.4", live: liveAt("1.2.4-rc.1") });
  assert.equal(overPrerelease.status, 0, "a stable version is higher than its own prerelease");
  assert.match(overPrerelease.logged, /--tag latest/);
});

test("latest: a new package has no live latest and its first version takes latest; a prerelease goes under its own label", async () => {
  const first = await publishVersion({ version: "1.0.0", live: {} });
  assert.equal(first.status, 0, first.output);
  assert.match(first.output, /\(none: a new package\)/);
  assert.match(first.logged, /--tag latest/);
  const prerelease = await publishVersion({ version: "1.2.4-rc.1", live: liveAt("1.2.5") });
  assert.equal(prerelease.status, 0, prerelease.output);
  assert.match(prerelease.logged, /--tag rc/, "a prerelease never takes latest");
});

test("integrity: the registry's copy after the upload must be the archive packed here; another integrity is refused, and the same is named", async () => {
  const other = await publishVersion({ version: "1.2.6", live: liveAt("1.2.5"), shown: "sha512-other" });
  assert.equal(other.status, 1, other.output);
  assert.match(other.output, /the registry does not hold the archive packed here/);
  assert.match(other.logged, /publish/, "the upload had gone out before the comparison");
  const same = await publishVersion({ version: "1.2.6", live: liveAt("1.2.5") });
  assert.equal(same.status, 0, same.output);
  assert.match(same.output, /the registry shows integrity sha512-.+, the integrity of the archive packed here \(sha512-.+\)/, "the message says what was compared");
});

test("integrity: the check logs the packed archive's integrity and writes it to the summary", async () => {
  const doc = load();
  const runnerTemp = packedFolder(TARBALL);
  const summary = path.join(tmp("rk-npm-summary-"), "summary.md");
  fs.writeFileSync(summary, "");
  const result = await runStep(doc, "check", INTEGRITY_STEP, {
    cwd: tmp("rk-npm-cwd-"), inputs: { package: "packages/fx-npm" }, extra: { RUNNER_TEMP: runnerTemp, GITHUB_STEP_SUMMARY: summary },
  });
  assert.equal(result.status, 0, result.output);
  assert.match(result.output, new RegExp(`packages/fx-npm packs as ${integrityOf(TARBALL).replace(/[+/=]/g, "\\$&")}`));
  assert.match(fs.readFileSync(summary, "utf8"), new RegExp(`integrity: \`${integrityOf(TARBALL).replace(/[+/=]/g, "\\$&")}\``));
});
