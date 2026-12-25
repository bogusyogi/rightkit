// The dependent closure runs in its own workflow, for a merge, so a check run holds no hosted runner for it. What must
// not be lost on the way: the same checks, G16's 60 minutes, and a merge that cannot pass without that run.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { checkClosureRun, mergeBatch, selectClosureRun } from "./merge-batch.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8");
const CI = parseYaml(read("../../.github/workflows/ci.yml"));
const CLOSURE = parseYaml(read("../../.github/workflows/ci-closure.yml"));
const SELECTORS = ["RK_UNITS", "RK_UNITS_FILE", "RK_ALL_UNITS_EXCEPTION"];

test("ci.yml starts no closure job and ci-closure.yml starts nothing but the closure", () => {
  assert.ok(!Object.keys(CI.jobs).some((name) => name.startsWith("closure")));
  assert.ok(!Object.values(CI.jobs).some((job) => (job.steps ?? []).some((step) => /--steps\s+\S*closure/.test(step.run ?? ""))));
  assert.deepEqual(Object.keys(CLOSURE.jobs), ["private-repo-guard", "plan", "closure-windows", "closure-macos", "hygiene", "summary"]);
  assert.deepEqual(Object.keys(CLOSURE.on), ["workflow_dispatch"]);
  for (const input of ["request_id", "expected_sha", "expected_tree"]) assert.equal(CLOSURE.on.workflow_dispatch.inputs[input].required, "true", input);
});

test("guard and hygiene are ci.yml's own; hygiene only drops the selectors this workflow has no inputs for", () => {
  assert.deepEqual(CLOSURE.jobs["private-repo-guard"], CI.jobs["private-repo-guard"]);
  const expected = structuredClone(CI.jobs.hygiene);
  const admission = expected.steps.find((step) => step.id === "ci_admission");
  for (const name of SELECTORS) delete admission.env[name];
  assert.deepEqual(CLOSURE.jobs.hygiene, expected);
});

test("the closure chain ends inside 60 minutes of job limits (G16)", () => {
  const limit = (name) => Number(/(\d+)/.exec(String(CLOSURE.jobs[name]["timeout-minutes"]).replace(/^.*?&& /, ""))[1]);
  const native = Math.max(limit("closure-windows"), limit("closure-macos"));
  assert.ok(limit("private-repo-guard") + limit("plan") + limit("hygiene") + native + limit("summary") <= 60);
});

test("each workflow plans and judges its own family; the plan sees the whole branch", () => {
  const run = (doc, job, pattern) => doc.jobs[job].steps.find((step) => pattern.test(step.run ?? ""));
  for (const [doc, family] of [[CI, "shards"], [CLOSURE, "closure"]]) {
    assert.match(run(doc, "plan", /ci-plan\.mjs/).run, new RegExp(`--family ${family} `));
    assert.equal(run(doc, "summary", /ci-summary\.mjs/).env.RK_FAMILY, family);
    assert.equal(String(doc.jobs.plan.steps[0].with["fetch-depth"]), "0", "the merge base with origin/main is read here");
  }
  assert.deepEqual(CLOSURE.jobs.summary.needs, ["private-repo-guard", "plan", "hygiene", "closure-windows", "closure-macos"]);
  const plan = read("./ci-plan.mjs");
  assert.match(plan, /if \(family === "closure" && forked\.status !== 0\) throw/);
  assert.match(plan, /const parent = gateStartBase\(\{[^}]*forked: forked\.stdout\.trim\(\),/);
  // A run that leaves dependents to ci-closure.yml proves no baseline.
  assert.match(plan, /output\.proves_baseline = String\(request\?\.kind === "all" && selections\.every\(\(s\) => s\.rust\.check\.length === 0\)\);/);
});

const head = "a".repeat(40);
const closureRun = (over) => ({ id: 1, event: "workflow_dispatch", head_sha: head, status: "completed", conclusion: "success", created_at: "2026-12-25T10:00:00Z", path: ".github/workflows/ci-closure.yml", ...over });
const jobs = ["plan", "hygiene", "summary"].map((name) => ({ name, conclusion: "success" }));

test("a merge needs the newest closure dispatch on the exact head to be green", () => {
  const refused = (input) => assert.throws(() => checkClosureRun(input, { head }), (error) => error.message.startsWith("(f) "));
  assert.equal(checkClosureRun({ run: closureRun(), jobs }, { head }).id, 1);
  refused({ run: null, jobs: [] });
  refused({ run: closureRun({ conclusion: "failure" }), jobs });
  refused({ run: closureRun({ status: "in_progress", conclusion: null }), jobs });
  refused({ run: closureRun(), jobs: [...jobs, { name: "macos closure-1", conclusion: "cancelled" }] });
  refused({ run: closureRun(), jobs: jobs.slice(0, 2) });
  const later = closureRun({ id: 2, conclusion: "failure", created_at: "2026-12-25T11:00:00Z" });
  assert.equal(selectClosureRun([closureRun(), later], head).id, 2, "an older green run never stands in");
  for (const other of [{ head_sha: "b".repeat(40) }, { path: ".github/workflows/ci.yml" }, { event: "push" }]) {
    assert.equal(selectClosureRun([closureRun(other)], head), null, JSON.stringify(other));
  }
  // The check stands before the merge call, on a dry run too.
  const source = mergeBatch.toString();
  assert.ok(source.indexOf("checkClosureRun(") > 0 && source.indexOf("checkClosureRun(") < source.indexOf("if (!apply)"));
});
