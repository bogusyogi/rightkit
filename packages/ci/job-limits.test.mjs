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

const RUN_BUDGET_MINUTES = 60;
const GUARD_MINUTES = 2;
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
  matrix: { kind: "dispatch-matrix", on: { workflow_dispatch: true }, inputs: { target: { description: "Target", required: true } }, plan: { shell: "bash", run: "echo 'matrix=[]' >> \"$GITHUB_OUTPUT\"" }, jobs: [{ id: "item", runsOn: "ubuntu-24.04", steps: [{ name: "Item", shell: "bash", run: "echo item" }] }] },
};
const MANIFESTS = {
  node: { ...NODE_BASE, lanes: NODE_LANES, publish: { npm: { oidc: true, provenance: true }, homebrew: { tap: "owner/homebrew-tap", formulaName: "widget" }, winget: { packageIdentifier: "Owner.Widget" } }, regenerate: { script: "regen" }, swift: { check: SWIFT_CHECK } },
  nodeQueue: { ...NODE_BASE, lanes: ["ci", "qualification", "package-smoke", "release-candidate", "swift-check"], swift: { check: SWIFT_CHECK }, concurrency: { mainPushes: "queue", reason: "recorded exception" } },
  nodeWorkflows: { ...NODE_BASE, lanes: ["ci"], workflows: WORKFLOWS },
  hybrid: { ...HYBRID_BASE, lanes: ["ci", "release-candidate", "regenerate", "sign-existing"], regenerate: { script: "regen" }, signExisting: { macSignManifest: "build/sign-manifest.json", macPayloadMetadata: "payload.json" } },
  hybridIncremental: { ...HYBRID_BASE, lanes: ["ci"], ciIncremental: true, rustCache: { workspaces: ["engine", "."] } },
  hybridQueue: { ...HYBRID_BASE, lanes: ["ci"], concurrency: { mainPushes: "queue", reason: "recorded exception" } },
};

// The only lanes this rule does not hold for yet, each with the reason. A lane leaves this list in the change that
// gives it limits that fit; the last test fails when an entry no longer describes a lane.
const NOT_YET = {
  // No run of this lane has been measured by this package's owner; a blind split across admission, candidate, signing,
  // installed qualification and publication would be a guess. Its jobs get limits from numbers the app leads post.
  "hybrid/release-candidate.yml": { jobsWithoutLimit: ["admission", "candidate"], overBudget: false },
  // `timeoutMinutes` is the app's own setting (default 60) and every job of the workflow takes it, so the guard plus
  // one job is 62 and a dispatch-matrix workflow is 122.
  "nodeWorkflows/custom.yml": { jobsWithoutLimit: [], overBudget: true },
  "nodeWorkflows/swift-host.yml": { jobsWithoutLimit: [], overBudget: true },
  "nodeWorkflows/matrix.yml": { jobsWithoutLimit: [], overBudget: true },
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
