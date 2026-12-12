// orthic#36 item 138 (GC-T25, G16, G17): .github/workflows/ci.yml can be started by the RustRight gate, which sends
// request_id, expected_sha and expected_tree and nothing else. A gate start verifies the commit's own diff, never every
// unit; the fixture admission (units + compile_proof + claim) is unchanged; its jobs end inside 60 minutes.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { gateStartEstimate, gateStartProblem, gateStartWaveProblem, matrixMaxParallel, resolveDispatchRequest, selectionArgs } from "./shards.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const CI_TEXT = fs.readFileSync(path.join(ROOT, ".github/workflows/ci.yml"), "utf8");
const CI = parseYaml(CI_TEXT);
const sha = "a".repeat(40);
const tree = "b".repeat(40);
const parent = "c".repeat(40);
const read = () => { throw new Error("a gate start reads no file"); };

test("a dispatch with expected_tree and no unit selector is a gate start; with a selector it is the fixture path, unchanged", () => {
  assert.deepEqual(resolveDispatchRequest({ expectedTree: tree, read }), { kind: "gate", tree });
  assert.deepEqual(resolveDispatchRequest({ units: "", unitsFile: "", exceptionId: "", expectedTree: ` ${tree} `, read }), { kind: "gate", tree });
  const fixture = { kind: "select", tokens: "rust:rightkit-decimal", source: "units" };
  assert.deepEqual(resolveDispatchRequest({ units: "rust:rightkit-decimal", read }), fixture);
  assert.deepEqual(resolveDispatchRequest({ units: "rust:rightkit-decimal", expectedTree: tree, read }), fixture, "a selector decides, whatever expected_tree holds");
});

test("a dispatch with neither a selector nor a tree is refused as before, and a malformed tree is no gate start", () => {
  assert.throws(() => resolveDispatchRequest({ read }), /exactly one of units, units_file or all_units_exception \(got none\); CI never defaults to every unit/);
  assert.throws(() => resolveDispatchRequest({ units: "rust:a", unitsFile: "ci/units/x.json", expectedTree: tree, read }), /exactly one of/);
  for (const bad of ["b".repeat(39), "B".repeat(40), "main", `${tree}\n--all`]) assert.throws(() => resolveDispatchRequest({ expectedTree: bad, read }), /expected_tree must be/, bad);
});

test("a gate start selects the diff from the commit's parent and can never select every unit", () => {
  const request = { kind: "gate", tree };
  const chosen = selectionArgs({ event: "workflow_dispatch", request, parent });
  assert.deepEqual(chosen.args, ["--base", parent]);
  assert.match(chosen.how, /gate start/);
  assert.ok(!chosen.args.includes("--all"));
  // A last-green base is not read for it (the first gate start, item 138 (1)).
  assert.deepEqual(selectionArgs({ event: "workflow_dispatch", request, parent, base: sha }).args, ["--base", parent]);
  for (const none of [null, "", "HEAD^", sha.slice(1)]) assert.throws(() => selectionArgs({ event: "workflow_dispatch", request, parent: none }), /refusing to run every unit/);
});

test("a gate start goes on only when the checkout, the run's commit and both inputs agree", () => {
  const ok = { head: sha, headTree: tree, githubSha: sha, expectedSha: sha, expectedTree: tree };
  assert.equal(gateStartProblem(ok), null);
  assert.match(gateStartProblem({ ...ok, headTree: parent }), /tree is c{40}, not expected_tree b{40}/);
  assert.match(gateStartProblem({ ...ok, head: parent }), /checkout is c{40}, not expected_sha/);
  assert.match(gateStartProblem({ ...ok, githubSha: parent }), /started on c{40}, not on expected_sha/);
  assert.match(gateStartProblem({ ...ok, expectedSha: "" }), /needs expected_sha and expected_tree/);
  assert.match(gateStartProblem({ ...ok, expectedTree: undefined }), /needs expected_sha and expected_tree/);
  assert.match(gateStartProblem({ ...ok, head: "" }), /cannot be read/);
});

test("a gate start's matrix ends inside one wave: more planned jobs than max-parallel is refused, naming the job and both numbers", () => {
  assert.equal(gateStartWaveProblem({ job: "closure-macos", planned: 2, maxParallel: 2 }), null);
  assert.equal(gateStartWaveProblem({ job: "shards-macos", planned: 0, maxParallel: 5 }), null);
  assert.match(gateStartWaveProblem({ job: "closure-macos", planned: 4, maxParallel: 2 }), /closure-macos is planned with 4 jobs but max-parallel is 2.*G16/);
  // A second pair of values: a hard-coded number would pass one pair and fail the other.
  assert.equal(gateStartWaveProblem({ job: "shards-windows", planned: 12, maxParallel: 12 }), null);
  assert.match(gateStartWaveProblem({ job: "shards-windows", planned: 13, maxParallel: 12 }), /shards-windows is planned with 13 jobs but max-parallel is 12/);
  // A matrix with no integer max-parallel cannot hold a gate start to one wave.
  for (const bad of [undefined, "5", 0, 2.5]) assert.match(gateStartWaveProblem({ job: "closure-windows", planned: 1, maxParallel: bad }), /closure-windows has no integer max-parallel/);
});

test("ci.yml: all four matrices carry an integer max-parallel, and ci-plan reads those values through matrixMaxParallel", () => {
  const values = { windows: { shards: 12, closure: 4 }, macos: { shards: 5, closure: 2 } };
  for (const key of ["windows", "macos"]) {
    const read = matrixMaxParallel(CI, key);
    for (const kind of ["shards", "closure"]) {
      const written = CI.jobs[`${kind}-${key}`].strategy["max-parallel"];
      assert.match(String(written), /^[1-9]\d*$/, `${kind}-${key}`);
      assert.equal(read[kind], Number(written));
    }
    assert.deepEqual(read, values[key]);
  }
  assert.deepEqual(matrixMaxParallel({ jobs: {} }, "macos"), { shards: undefined, closure: undefined });
  // ci-plan holds both matrices of every runner to it, for a gate start only, and takes the values from ci.yml.
  const source = fs.readFileSync(path.join(ROOT, "scripts/ci/ci-plan.mjs"), "utf8");
  assert.match(source, /if \(gateStart\) \{[^}]*matrixMaxParallel\(workflow, runner\.key\)[\s\S]*?gateStartWaveProblem\(\{ job: `\$\{kind\}-\$\{runner\.key\}`, planned, maxParallel: limits\[kind\] \}\)/);
  assert.match(source, /\["shards", plan\.shards\.length\], \["closure", plan\.closure\.length\]/);
  assert.match(source, /parseYaml\(fs\.readFileSync\(path\.join\(ROOT, "\.github\/workflows\/ci\.yml"\)/);
});

test("ci-plan's G16 estimate line is computed from ci.yml's gate-start limits, not written down", () => {
  const estimate = gateStartEstimate(CI);
  assert.equal(estimate.text, "G16 estimate (job limits; queue time not counted): guard 1 + plan 4 + hygiene 30 + native 20 + summary 5 = 60 minutes");
  // Changing a limit in the workflow changes the line.
  const longer = structuredClone(CI);
  longer.jobs["closure-macos"]["timeout-minutes"] = "${{ needs.plan.outputs.gate_start == 'true' && 25 || 60 }}";
  assert.match(gateStartEstimate(longer).text, /native 25 \+ summary 5 = 65 minutes$/);
  const source = fs.readFileSync(path.join(ROOT, "scripts/ci/ci-plan.mjs"), "utf8");
  assert.match(source, /if \(gateStart\) summary\.push\("", gateStartEstimate\(workflow\)\.text\)/);
});

const plan = (env, ...args) => spawnSync(process.execPath, [path.join(ROOT, "scripts/ci/ci-plan.mjs"), ...args], {
  cwd: ROOT, encoding: "utf8",
  env: { PATH: process.env.PATH, HOME: process.env.HOME, GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REPOSITORY: "bogusyogi/rightkit", ...env },
});
const git = (...args) => spawnSync("git", args, { cwd: ROOT, encoding: "utf8" }).stdout.trim();

test("ci-plan: a gate start on another tree, commit or repository stops before anything is planned; its admission needs no proof", () => {
  const head = git("rev-parse", "HEAD");
  const headTree = git("rev-parse", "HEAD^{tree}");
  const good = { GITHUB_SHA: head, RK_EXPECTED_SHA: head, RK_EXPECTED_TREE: headTree };
  const admitted = plan(good, "--verify-admission");
  assert.equal(admitted.status, 0, admitted.stderr);
  for (const [why, env, message] of [
    ["another tree", { ...good, RK_EXPECTED_TREE: tree }, /gate start refused: the commit's tree is/],
    ["another commit", { ...good, RK_EXPECTED_SHA: sha }, /gate start refused: the run was started on/],
    ["a run on another commit", { ...good, GITHUB_SHA: sha }, /gate start refused: the run was started on/],
    ["another repository", { ...good, GITHUB_REPOSITORY: "someone/fork" }, /a gate start is for bogusyogi\/rightkit only/],
  ]) {
    for (const args of [[], ["--verify-admission"]]) {
      const refused = plan(env, ...args);
      assert.equal(refused.status, 1, `${why} ${args.join(" ")}`);
      assert.match(refused.stderr, message, why);
      assert.equal(refused.stdout, "", `${why}: nothing is planned`);
    }
  }
  // The fixture path still asks for its proof: a selector with no compile proof is not admitted as a gate start.
  const fixture = plan({ ...good, RK_UNITS: "rust:rightkit-decimal" }, "--verify-admission");
  assert.equal(fixture.status, 1);
  assert.doesNotMatch(fixture.stderr, /gate start/);
});

// --- the workflow itself -------------------------------------------------------------------------------------------

test("ci.yml is startable by the gate: the trigger and the three inputs, in the form the gate's own check reads", () => {
  // rustright qualification-gate/src/dispatch.go, ciStartable.
  assert.match(CI_TEXT, /^\s*workflow_dispatch\s*:/m);
  for (const input of ["expected_sha", "expected_tree", "request_id"]) assert.match(CI_TEXT, new RegExp(`^\\s+${input}\\s*:`, "m"), input);
  // The gate sends those three and nothing else, so no other input may be required.
  const inputs = CI.on.workflow_dispatch.inputs;
  const required = Object.entries(inputs).filter(([, spec]) => String(spec.required) === "true").map(([name]) => name).sort();
  assert.deepEqual(required.filter((name) => !["expected_sha", "expected_tree", "request_id"].includes(name)), []);
  assert.deepEqual(required, ["expected_sha", "request_id"], "expected_tree stays optional: the fixture dispatcher does not send it");
  assert.equal(inputs.expected_tree.type, "string");
  assert.equal(CI["run-name"], "rightkit-shared-ci ${{ inputs.request_id || github.event_name }}", "the door finds the run by the request id in its name");
});

test("G17: a pull request never starts ci.yml; only the gate's dispatch and a push to main do, and a started run is never cancelled", () => {
  assert.deepEqual(Object.keys(CI.on).sort(), ["push", "workflow_dispatch"]);
  assert.deepEqual(CI.on.push, { branches: ["main"] });
  for (const key of ["pull_request", "pull_request_target", "schedule"]) assert.ok(!(key in CI.on), `no ${key} trigger key`);
  assert.ok(!/^\s{0,4}(pull_request|pull_request_target|schedule)\s*:/m.test(CI_TEXT.slice(0, CI_TEXT.indexOf("\njobs:"))), "no trigger-shaped key before the jobs");
  assert.equal(String(CI.concurrency["cancel-in-progress"]), "false");
  const conditions = [];
  const collect = (node) => { if (node && typeof node === "object") for (const [k, v] of Object.entries(node)) { if (k === "if") conditions.push(String(v)); collect(v); } };
  collect(CI.jobs);
  assert.ok(conditions.length > 0 && conditions.every((c) => !/pull_request/.test(c)), "no step or job condition mentions pull_request");
});

test("ci.yml: the guard checks expected_tree, and plan stops on another commit or tree before preflight", () => {
  const guard = CI.jobs["private-repo-guard"].steps[0];
  assert.equal(guard.env.RK_EXPECTED_TREE, "${{ inputs.expected_tree }}");
  assert.ok(guard.run.includes('[[ -z "$RK_EXPECTED_TREE" || "$RK_EXPECTED_TREE" =~ ^[0-9a-f]{40}$ ]]'));
  assert.ok(!/\$\{\{/.test(guard.run), "inputs reach the script through env only");
  const steps = CI.jobs.plan.steps;
  const at = steps.findIndex((step) => /commit and tree the gate passed/.test(step.name ?? ""));
  assert.equal(at, 1, "right after the checkout");
  assert.equal(steps[at].if, "${{ github.event_name == 'workflow_dispatch' && inputs.expected_tree != '' }}");
  assert.ok(steps[at].run.includes('test "$(git rev-parse HEAD)" = "$RK_EXPECTED_SHA"'));
  assert.ok(steps[at].run.includes(`test "$(git rev-parse 'HEAD^{tree}')" = "$RK_EXPECTED_TREE"`));
  assert.ok(!/\$\{\{/.test(steps[at].run));
  assert.ok(at < steps.findIndex((step) => /preflight\.mjs/.test(step.run ?? "")));
  const planStep = steps.find((step) => step.id === "plan");
  assert.equal(planStep.env.RK_EXPECTED_TREE, "${{ inputs.expected_tree }}");
  assert.equal(planStep.env.RK_EXPECTED_SHA, "${{ inputs.expected_sha }}");
  assert.equal(CI.jobs.plan.outputs.gate_start, "${{ steps.plan.outputs.gate_start }}");
});

test("ci.yml: a gate start still runs Class A, Cargo.lock and rustfmt, and the secret scan (item 138 (5))", () => {
  const steps = CI.jobs.hygiene.steps;
  const admission = steps.find((step) => step.id === "ci_admission");
  assert.equal(admission.if, "${{ github.event_name == 'workflow_dispatch' }}");
  assert.equal(admission.run, "node scripts/ci/ci-plan.mjs --verify-admission");
  assert.equal(admission.env.RK_EXPECTED_TREE, "${{ inputs.expected_tree }}");
  assert.equal(admission.env.RK_EXPECTED_SHA, "${{ inputs.expected_sha }}");
  const gated = steps.filter((step) => /--steps lock,fmt|secret-scan\.mjs/.test(step.run ?? ""));
  assert.equal(gated.length, 2);
  for (const step of gated) {
    assert.ok(step.if.includes("(github.event_name != 'workflow_dispatch' || steps.ci_admission.outcome == 'success')"), step.name);
    assert.ok(!/gate_start|expected_tree/.test(step.if), `${step.name}: no way around it for a gate start`);
    assert.ok(steps.indexOf(step) > steps.indexOf(admission));
  }
  const classA = steps.find((step) => /rightkit-gate\.mjs --to check/.test(step.run ?? ""));
  assert.equal(classA.if, undefined, "Class A runs for every event");
  for (const job of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) assert.ok(CI.jobs[job].needs.includes("hygiene"), `${job} waits for hygiene`);
});

/** A job's limit on a gate start: a number, or the first arm of `gate_start == 'true' && N || M`. */
function gateStartLimit(job) {
  const value = CI.jobs[job]["timeout-minutes"];
  if (/^\d+$/.test(String(value))) return Number(value);
  const m = /^\$\{\{ needs\.plan\.outputs\.gate_start == 'true' && (\d+) \|\| (\d+) \}\}$/.exec(String(value));
  assert.ok(m, `${job}: timeout-minutes ${JSON.stringify(value)} is neither a number nor the gate-start form`);
  assert.ok(CI.jobs[job].needs.includes("plan"), `${job} reads plan's output, so it needs plan`);
  return Number(m[1]);
}

test("G16: a gate start's critical path ends inside 60 minutes of job limits (item 138 (2))", () => {
  const limit = Object.fromEntries(["private-repo-guard", "plan", "hygiene", "shards-windows", "shards-macos", "closure-windows", "closure-macos", "ownership", "publish-route", "summary"].map((job) => [job, gateStartLimit(job)]));
  const native = Math.max(limit["shards-windows"], limit["shards-macos"], limit["closure-windows"], limit["closure-macos"]);
  // guard -> plan -> hygiene -> shards and closure (in parallel) -> summary; ownership and publish-route run beside them from plan.
  assert.equal(CI.jobs["private-repo-guard"].needs, undefined, "the guard is the first job");
  assert.deepEqual(CI.jobs.plan.needs, ["private-repo-guard"]);
  for (const job of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) assert.deepEqual([...CI.jobs[job].needs].sort(), ["hygiene", "plan"]);
  for (const job of ["hygiene", "ownership", "publish-route"]) assert.deepEqual(CI.jobs[job].needs, ["plan"]);
  const beside = Math.max(limit.hygiene + native, limit.ownership, limit["publish-route"]);
  const total = limit["private-repo-guard"] + limit.plan + beside + limit.summary;
  assert.deepEqual({ guard: limit["private-repo-guard"], plan: limit.plan, hygiene: limit.hygiene, native, summary: limit.summary, total }, { guard: 1, plan: 4, hygiene: 30, native: 20, summary: 5, total: 60 });
  assert.ok(total <= 60, `the limits along a gate start's critical path add up to ${total} minutes`);
  // The marker jobs do not run on a gate start: it proves no baseline.
  for (const job of ["mark-green-windows", "mark-green-macos"]) assert.ok(CI.jobs[job].if.includes("needs.plan.outputs.proves_baseline == 'true'"));
});

test("G16: every job of ci.yml carries a limit of its own; none is left to GitHub's 360 minutes", () => {
  const without = Object.entries(CI.jobs).filter(([, job]) => job["timeout-minutes"] === undefined).map(([name]) => name);
  assert.deepEqual(without, []);
  for (const [name, job] of Object.entries(CI.jobs)) {
    const value = String(job["timeout-minutes"]);
    const numbers = /^\d+$/.test(value) ? [Number(value)] : (/^\$\{\{ needs\.plan\.outputs\.gate_start == 'true' && (\d+) \|\| (\d+) \}\}$/.exec(value) ?? []).slice(1).map(Number);
    assert.ok(numbers.length > 0 && numbers.every((n) => n >= 1 && n <= 60), `${name}: ${value}`);
  }
});

test("the summary job checks out every file its verdict imports (run 48827660232 ended in ERR_MODULE_NOT_FOUND)", () => {
  const checkout = CI.jobs.summary.steps.find((step) => /^actions\/checkout@/.test(step.uses ?? ""));
  const held = String(checkout.with["sparse-checkout"]).split("\n").map((line) => line.trim()).filter(Boolean);
  assert.equal(String(checkout.with["sparse-checkout-cone-mode"]), "true");
  const verdict = CI.jobs.summary.steps.find((step) => step.id === "verdict");
  const entry = /^node (\S+\.mjs)$/.exec(verdict.run)[1];
  const seen = new Set();
  const walk = (file) => {
    if (seen.has(file)) return;
    seen.add(file);
    for (const m of fs.readFileSync(file, "utf8").matchAll(/^\s*(?:import|export)\s[^;]*?from\s+["']([^"']+)["']|^\s*import\s+["']([^"']+)["']/gm)) {
      const spec = m[1] ?? m[2];
      if (spec.startsWith("node:")) continue;
      assert.ok(spec.startsWith("."), `${path.relative(ROOT, file)} imports the package ${spec}, and the summary job installs none`);
      walk(path.resolve(path.dirname(file), spec));
    }
  };
  walk(path.join(ROOT, entry));
  const outside = [...seen].map((file) => path.relative(ROOT, file).split(path.sep).join("/")).filter((file) => !held.some((dir) => file.startsWith(`${dir}/`)));
  assert.deepEqual(outside, []);
  assert.ok(seen.size > 3, "the walk followed shards.mjs into packages/release");
});

test("GC-T25: only ci.yml and chrome-pins.yml start on a push (to main); no workflow starts on a pull request; every gate build in a workflow carries main.commit", () => {
  const dir = path.join(ROOT, ".github/workflows");
  for (const name of fs.readdirSync(dir).filter((f) => f.endsWith(".yml"))) {
    const text = fs.readFileSync(path.join(dir, name), "utf8");
    const on = parseYaml(text).on ?? {};
    for (const key of ["pull_request", "pull_request_target"]) assert.ok(!(key in on), `${name}: no ${key} trigger`);
    if ("push" in on) {
      assert.ok(["ci.yml", "chrome-pins.yml"].includes(name), `${name}: a push trigger outside ci.yml and chrome-pins.yml`);
      assert.deepEqual(on.push.branches, ["main"], `${name}: a push starts it only on main`);
    }
    for (const line of text.split("\n")) {
      if (/\bgo build\b/.test(line) && /gate/.test(line)) assert.match(line, /-ldflags "-X main\.commit=[0-9a-f]{40}"/, `${name}: a gate build tells the gate its own commit: ${line.trim()}`);
    }
  }
});
