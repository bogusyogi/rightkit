// orthic#36 item 141 (OWNER-DECISIONS G16, ruling 130): a run's critical path fits in 60 minutes. Every job of every
// rendered lane carries its own `timeout-minutes` as a plain number, and the limits along the longest chain of `needs`
// add up to 60 or less. A limit is the stop ruling 126(a) asks for: it comes from the reviewed workflow, not from a lane.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { validateManifest } from "./manifest.mjs";
import { renderLanes } from "./sync.mjs";
import { WORKFLOW_GUARD_MINUTES, WORKFLOW_RUN_BUDGET_MINUTES, workflowLimits } from "./workflows.mjs";

const RUN_BUDGET_MINUTES = 60;
const GUARD_MINUTES = 2;
const MATRIX = { kind: "dispatch-matrix", on: { workflow_dispatch: true }, inputs: { target: { description: "Target", required: true } }, plan: { shell: "bash", run: "echo 'matrix=[]' >> \"$GITHUB_OUTPUT\"" }, jobs: [{ id: "item", runsOn: "ubuntu-24.04", steps: [{ name: "Item", shell: "bash", run: "echo item" }] }, { id: "other", runsOn: "macos-15", steps: [{ name: "Other", shell: "bash", run: "echo other" }] }] };
const COLLECT = { download: { pattern: "out-*", path: "out" }, steps: [{ name: "Collect", shell: "bash", run: "ls out" }] };
const SWIFT_CHECK = { runner: "macos-15", xcodeVersion: "26.0", projectDirectory: "app", spec: "project.yml", project: "App.xcodeproj", scheme: "App", xcodegenVersion: "2.44.1" };
const NODE_BASE = { schemaVersion: 1, compile: "github-actions-only", matrix: { os: ["macos-15", "windows-2025"], node: ["24"] }, packageManager: "pnpm@12.29.0", templateVersion: "1.0.0" };
const HYBRID_BASE = {
  ...NODE_BASE,
  profile: "rust-hybrid",
  gate: { path: "tools/gate" },
  candidate: { os: ["macos-15"], buildScript: "b", checkScript: "c", artifactRoot: "t", admissionScript: "a", stageSummaryScript: "s" },
};
const NODE_LANES = ["ci", "qualification", "package-smoke", "release-candidate", "swift-check", "publish-npm", "publish-package-managers", "regenerate"];
const WORKFLOWS = {
  custom: { kind: "custom", on: { workflow_dispatch: true }, runsOn: "ubuntu-24.04", steps: [{ name: "Build", shell: "bash", run: "echo build" }], artifact: { name: "out-{sha}", path: "dist/**" } },
  "swift-host": { kind: "swift-host", on: { pull_request: true }, os: ["macos-15"], packages: ["packages/a"] },
  "custom-two": { kind: "custom", on: { workflow_dispatch: true }, runsOn: ["ubuntu-24.04", "macos-15"], timeoutMinutes: 20, steps: [{ name: "Build", shell: "bash", run: "echo build" }], artifact: { name: "out-{os}", path: "dist/**" } },
  matrix: MATRIX,
  "matrix-collect": { ...MATRIX, collect: COLLECT },
  "matrix-own": { ...MATRIX, timeoutMinutes: 30, plan: { ...MATRIX.plan, timeoutMinutes: 8 }, collect: { ...COLLECT, timeoutMinutes: 20 } },
};
const MANIFESTS = {
  node: { ...NODE_BASE, lanes: NODE_LANES, publish: { npm: { oidc: true, provenance: true }, homebrew: { tap: "owner/homebrew-tap", formulaName: "widget" }, winget: { packageIdentifier: "Owner.Widget" } }, regenerate: { script: "regen" }, swift: { check: SWIFT_CHECK } },
  nodeQueue: { ...NODE_BASE, lanes: ["ci", "qualification", "package-smoke", "release-candidate", "swift-check"], swift: { check: SWIFT_CHECK }, concurrency: { mainPushes: "queue", reason: "recorded exception" } },
  nodeWorkflows: { ...NODE_BASE, lanes: ["ci"], workflows: WORKFLOWS },
  hybrid: { ...HYBRID_BASE, lanes: ["ci", "release-candidate", "regenerate", "sign-existing"], regenerate: { script: "regen" }, signExisting: { macSignManifest: "build/sign-manifest.json", macPayloadMetadata: "payload.json" } },
  hybridIncremental: { ...HYBRID_BASE, lanes: ["ci"], ciIncremental: true, rustCache: { workspaces: ["engine", "."] } },
  hybridQueue: { ...HYBRID_BASE, lanes: ["ci"], concurrency: { mainPushes: "queue", reason: "recorded exception" } },
};

// The only lane this rule does not hold for yet, with the reason (orthic#36, the reviewer's ruling on item 141). It
// leaves this list in the change that gives it limits that fit; the last test fails when the entry stops describing it.
const NOT_YET = {
  // No run of this lane has been measured; a blind split across admission, candidate, signing, installed qualification
  // and publication would be a guess. Its jobs get limits from job times the app leads post. Until then G16 governs
  // each dispatch of it: an estimate first, and a run over 60 minutes needs Adrian's own words.
  "hybrid/release-candidate.yml": { jobsWithoutLimit: ["admission", "candidate"], overBudget: false },
};

function renderAll(manifest) {
  const result = validateManifest(manifest);
  assert.deepEqual(result.errors, [], JSON.stringify(result.errors));
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-job-limits-"));
  try {
    writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
    return renderLanes(manifest, dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** Every job of a rendered workflow: its name, the jobs it needs and the text of its `timeout-minutes` (null when absent). */
export function jobsOf(content) {
  const start = content.indexOf("\njobs:\n");
  assert.notEqual(start, -1, "a rendered workflow has a jobs block");
  const body = content.slice(start + "\njobs:\n".length);
  const heads = [...body.matchAll(/^ {2}([A-Za-z_][A-Za-z0-9_-]*):[ \t]*$/gm)];
  return heads.map((head, at) => {
    const text = body.slice(head.index, at + 1 < heads.length ? heads[at + 1].index : undefined);
    const inline = /^ {4}needs:[ \t]*(\S.*)$/m.exec(text)?.[1];
    const block = /^ {4}needs:[ \t]*\n((?: {6}- .+\n)+)/m.exec(text)?.[1];
    const needs = inline !== undefined
      ? inline.replace(/[[\]]/g, "").split(",").map((name) => name.trim()).filter(Boolean)
      : (block ?? "").split("\n").map((line) => line.replace(/^ {6}- /, "").trim()).filter(Boolean);
    const limits = [...text.matchAll(/^ {4}timeout-minutes:[ \t]*(.*)$/gm)].map((match) => match[1].trim());
    return { name: head[1], needs, limit: limits.length === 1 ? limits[0] : limits.length === 0 ? null : limits.join(" | ") };
  });
}

/** The largest sum of limits along one chain of `needs`; a job without a plain number counts as Infinity. */
export function longestPath(jobs) {
  const byName = new Map(jobs.map((job) => [job.name, job]));
  const seen = new Map();
  const minutes = (job) => (/^[1-9][0-9]*$/.test(job.limit ?? "") ? Number(job.limit) : Infinity);
  const walk = (job, trail) => {
    if (seen.has(job.name)) return seen.get(job.name);
    assert.ok(!trail.includes(job.name), `needs form a cycle through ${job.name}`);
    const before = job.needs.map((name) => {
      assert.ok(byName.has(name), `${job.name} needs ${name}, which is not a job of the workflow`);
      return walk(byName.get(name), [...trail, job.name]);
    });
    const total = minutes(job) + Math.max(0, ...before);
    seen.set(job.name, total);
    return total;
  };
  return Math.max(...jobs.map((job) => walk(job, [])));
}

const LANES = Object.entries(MANIFESTS).flatMap(([name, manifest]) => renderAll(manifest).map((file) => ({ id: `${name}/${file.filename}`, jobs: jobsOf(file.content) })));

test("every lane and every workflow of the block is rendered and read", () => {
  const ids = LANES.map((lane) => lane.id);
  for (const lane of NODE_LANES) assert.ok(ids.includes(`node/${lane}.yml`), `node/${lane}.yml`);
  for (const lane of MANIFESTS.hybrid.lanes) assert.ok(ids.includes(`hybrid/${lane}.yml`), `hybrid/${lane}.yml`);
  for (const name of Object.keys(WORKFLOWS)) assert.ok(ids.includes(`nodeWorkflows/${name}.yml`), `nodeWorkflows/${name}.yml`);
  for (const lane of LANES) {
    assert.ok(lane.jobs.length >= 2, `${lane.id}: ${lane.jobs.length} job(s) read`);
    assert.equal(lane.jobs[0].name, "private-repo-guard", `${lane.id}: the guard is the first job`);
  }
});

test("every job has its own timeout-minutes, a plain number no input can raise", () => {
  for (const lane of LANES) {
    const without = NOT_YET[lane.id]?.jobsWithoutLimit ?? [];
    for (const job of lane.jobs) {
      if (without.includes(job.name)) continue;
      assert.match(job.limit ?? "(none)", /^[1-9][0-9]*$/, `${lane.id} ${job.name}: timeout-minutes is "${job.limit}"`);
    }
  }
});

test("the guard stops after two minutes in every lane", () => {
  for (const lane of LANES) assert.equal(lane.jobs[0].limit, String(GUARD_MINUTES), `${lane.id}: private-repo-guard`);
});

test("the limits along the longest chain of needs add up to 60 minutes or less", () => {
  for (const lane of LANES) {
    if (NOT_YET[lane.id]) continue;
    const total = longestPath(lane.jobs);
    assert.ok(total <= RUN_BUDGET_MINUTES, `${lane.id}: the longest chain is ${total} minutes (${lane.jobs.map((job) => `${job.name} ${job.limit}`).join(", ")})`);
  }
});

test("the rust-hybrid ci job gets what the guard, the check job and the prune job leave of 60, and never more than 40", () => {
  for (const id of ["hybrid/ci.yml", "hybridIncremental/ci.yml", "hybridQueue/ci.yml"]) {
    const jobs = new Map(LANES.find((lane) => lane.id === id).jobs.map((job) => [job.name, job]));
    for (const name of ["private-repo-guard", "check", "ci", "gate-home-prune"]) assert.ok(jobs.has(name), `${id}: job ${name}`);
    assert.deepEqual(jobs.get("ci").needs, ["private-repo-guard", "check"], `${id}: ci needs`);
    assert.deepEqual(jobs.get("gate-home-prune").needs, ["ci"], `${id}: gate-home-prune needs`);
    const rest = RUN_BUDGET_MINUTES - Number(jobs.get("private-repo-guard").limit) - Number(jobs.get("check").limit) - Number(jobs.get("gate-home-prune").limit);
    assert.equal(Number(jobs.get("ci").limit), rest, `${id}: ci limit`);
    assert.ok(Number(jobs.get("ci").limit) <= 40, `${id}: ci limit is at most 40`);
  }
});

test("a workflows entry: the work jobs take timeoutMinutes, the plan and collect jobs their own, and the default is what is left of 60", () => {
  const limitsOf = (name) => Object.fromEntries(LANES.find((lane) => lane.id === `nodeWorkflows/${name}.yml`).jobs.map((job) => [job.name, Number(job.limit)]));
  assert.deepEqual(limitsOf("custom"), { "private-repo-guard": 2, build: 58 });
  assert.deepEqual(limitsOf("swift-host"), { "private-repo-guard": 2, "swift-host": 58 });
  assert.deepEqual(limitsOf("custom-two"), { "private-repo-guard": 2, build: 20 });
  assert.deepEqual(limitsOf("matrix"), { "private-repo-guard": 2, plan: 5, item: 53, other: 53 });
  assert.deepEqual(limitsOf("matrix-collect"), { "private-repo-guard": 2, plan: 5, item: 43, other: 43, collect: 10 });
  assert.deepEqual(limitsOf("matrix-own"), { "private-repo-guard": 2, plan: 8, item: 30, other: 30, collect: 20 });
  const collect = LANES.find((lane) => lane.id === "nodeWorkflows/matrix-collect.yml").jobs.find((job) => job.name === "collect");
  assert.deepEqual(collect.needs, ["private-repo-guard", "item", "other"]);
  assert.equal(WORKFLOW_GUARD_MINUTES, GUARD_MINUTES);
  assert.equal(WORKFLOW_RUN_BUDGET_MINUTES, RUN_BUDGET_MINUTES);
});

test("a workflows entry whose limits add up to more than 60 minutes is refused, and the refusal names G16", () => {
  const errorsOf = (config) => validateManifest({ ...NODE_BASE, lanes: ["ci"], workflows: { w: config } }).errors;
  const refused = (config, pattern) => {
    const errors = errorsOf(config);
    assert.equal(errors.length, 1, JSON.stringify(errors));
    assert.match(errors[0], pattern);
    assert.match(errors[0], /^workflows\.w: /);
  };
  const g16 = (most) => new RegExp(`a run's critical path fits in 60 minutes \\(OWNER-DECISIONS G16\\), so timeoutMinutes can be ${most} at most$`);
  assert.deepEqual(errorsOf({ ...WORKFLOWS.custom, timeoutMinutes: 58 }), []);
  refused({ ...WORKFLOWS.custom, timeoutMinutes: 59 }, g16(58));
  refused({ ...WORKFLOWS.custom, timeoutMinutes: 360 }, g16(58));
  refused({ ...WORKFLOWS["swift-host"], timeoutMinutes: 60 }, g16(58));
  assert.deepEqual(errorsOf({ ...MATRIX, timeoutMinutes: 53 }), []);
  refused({ ...MATRIX, timeoutMinutes: 54 }, g16(53));
  assert.deepEqual(errorsOf({ ...MATRIX, timeoutMinutes: 43, collect: COLLECT }), []);
  refused({ ...MATRIX, timeoutMinutes: 44, collect: COLLECT }, g16(43));
  assert.deepEqual(errorsOf({ ...MATRIX, timeoutMinutes: 55, plan: { ...MATRIX.plan, timeoutMinutes: 3 } }), []);
  refused({ ...MATRIX, timeoutMinutes: 53, plan: { ...MATRIX.plan, timeoutMinutes: 6 } }, g16(52));
  refused({ ...MATRIX, timeoutMinutes: 43, collect: { ...COLLECT, timeoutMinutes: 11 } }, g16(42));
  refused({ ...MATRIX, plan: { ...MATRIX.plan, timeoutMinutes: 40 }, collect: { ...COLLECT, timeoutMinutes: 18 } }, /leave nothing of 60 minutes for the work jobs; .*\(OWNER-DECISIONS G16\)$/);
  for (const bad of [0, -1, 1.5, "30", null]) {
    refused({ ...WORKFLOWS.custom, timeoutMinutes: bad }, /timeoutMinutes must be a whole number of minutes, 1 or more$/);
    refused({ ...MATRIX, plan: { ...MATRIX.plan, timeoutMinutes: bad } }, /plan\.timeoutMinutes must be a whole number of minutes, 1 or more$/);
    refused({ ...MATRIX, collect: { ...COLLECT, timeoutMinutes: bad } }, /collect\.timeoutMinutes must be a whole number of minutes, 1 or more$/);
  }
  assert.deepEqual(workflowLimits({ ...MATRIX, collect: COLLECT }), { guard: 2, plan: 5, work: 43, collect: 10, total: 60 });
  assert.equal(errorsOf({ ...WORKFLOWS.custom, plan: { timeoutMinutes: 5 } }).length, 1, "a custom workflow has no plan key");
});

test("the reader counts a job with no limit, an expression or two limits as unbounded", () => {
  const workflow = (ci) => `name: x\njobs:\n  guard:\n    runs-on: ubuntu-24.04\n    timeout-minutes: 2\n  ci:\n    needs: [guard]\n${ci}    steps:\n      - run: echo\n  after:\n    needs:\n      - ci\n      - guard\n    timeout-minutes: 5\n`;
  assert.equal(longestPath(jobsOf(workflow("    timeout-minutes: 38\n"))), 45);
  assert.equal(longestPath(jobsOf(workflow(""))), Infinity);
  assert.equal(longestPath(jobsOf(workflow("    timeout-minutes: ${{ inputs.minutes }}\n"))), Infinity);
  assert.equal(longestPath(jobsOf(workflow("    timeout-minutes: 0\n"))), Infinity);
  assert.equal(longestPath(jobsOf(workflow("    timeout-minutes: 10\n    timeout-minutes: 300\n"))), Infinity);
  assert.deepEqual(jobsOf(workflow("    timeout-minutes: 38\n")).map((job) => job.needs), [[], ["guard"], ["ci", "guard"]]);
  assert.throws(() => longestPath(jobsOf("name: x\njobs:\n  a:\n    needs: [b]\n    timeout-minutes: 1\n")), /not a job of the workflow/);
});

test("the lanes named as not yet covered are exactly the ones that still break the rule", () => {
  const ids = new Set(LANES.map((lane) => lane.id));
  for (const [id, expected] of Object.entries(NOT_YET)) {
    assert.ok(ids.has(id), `${id} is named as not yet covered and is not rendered`);
    const lane = LANES.find((candidate) => candidate.id === id);
    const without = lane.jobs.filter((job) => !/^[1-9][0-9]*$/.test(job.limit ?? "")).map((job) => job.name);
    assert.deepEqual(without, expected.jobsWithoutLimit, `${id}: jobs without a limit; update NOT_YET`);
    const bounded = lane.jobs.map((job) => (without.includes(job.name) ? { ...job, limit: "1" } : job));
    assert.equal(longestPath(bounded) > RUN_BUDGET_MINUTES, expected.overBudget, `${id}: over the budget; update NOT_YET`);
  }
});
