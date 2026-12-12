// A hosted publish is admitted by the gate's exact-commit ci run, not by signed broker receipts (GC-A27, RK-03).
import assert from "node:assert/strict";
import test from "node:test";
import { GATE_START_STEP, REPOSITORY, fetchCiEvidence, verifyAdmissionReceipt, verifyCiEvidence } from "./publish-admission.mjs";
import * as admission from "./publish-admission.mjs";

const SHA = "a".repeat(40);
const TREE = "b".repeat(40);
const run = (over = {}) => ({ id: 101, path: ".github/workflows/ci.yml", event: "workflow_dispatch", head_sha: SHA, head_branch: "main", status: "completed", conclusion: "success", created_at: "2026-12-12T10:00:00Z", display_title: "rightkit-shared-ci rr-job-1", name: "rightkit-shared-ci rr-job-1", ...over });
const planJob = (conclusion = "success") => ({ name: "plan", conclusion: "success", steps: [{ name: "Set up job", conclusion: "success" }, { name: GATE_START_STEP, conclusion }] });
const jobs = (over = []) => [planJob(), { name: "hygiene", conclusion: "success", steps: [] }, { name: "shards-windows", conclusion: "skipped", steps: [] }, ...over];
const evidence = (runs, jobsFor = () => jobs()) => verifyCiEvidence({ sha: SHA, tree: TREE, runs, jobsOf: async (r) => jobsFor(r) });
const refused = (promise, pattern) => assert.rejects(promise, (error) => { assert.match(error.message, /^publication admission refused: /); assert.match(error.message, pattern); return true; });

test("a completed, successful gate dispatch of ci.yml at exactly the commit, every job success or skipped, is the evidence", async () => {
  assert.deepEqual(await evidence([run()]), { runId: 101, name: "rightkit-shared-ci rr-job-1", requestId: "rr-job-1", headSha: SHA, event: "workflow_dispatch", tree: TREE });
});

test("no run, a push run, another commit, another branch or another workflow is no evidence", async () => {
  await refused(evidence([]), /no gate-dispatched ci run on main at aaaaaaaaaaaa/);
  await refused(evidence([run({ event: "push" })]), /no gate-dispatched ci run/);
  await refused(evidence([run({ head_sha: "c".repeat(40) })]), /no gate-dispatched ci run/);
  await refused(evidence([run({ head_branch: "feature" })]), /no gate-dispatched ci run/);
  await refused(evidence([run({ path: ".github/workflows/publish.yml" })]), /no gate-dispatched ci run/);
});

test("a run that is not completed, not successful, or has a failed or missing job is no evidence", async () => {
  await refused(evidence([run({ status: "in_progress", conclusion: null })]), /is in_progress/);
  await refused(evidence([run({ conclusion: "failure" })]), /is completed failure/);
  await refused(evidence([run()], () => jobs([{ name: "shards-macos", conclusion: "failure", steps: [] }])), /did not succeed \(shards-macos: failure\)/);
  await refused(evidence([run()], () => jobs([{ name: "summary", conclusion: "cancelled", steps: [] }])), /summary: cancelled/);
  await refused(evidence([run()], () => []), /lists no jobs/);
});

test("a run the gate did not start (no gate-start step passed, or no request id in its name) is no evidence", async () => {
  await refused(evidence([run()], () => [planJob("skipped")]), /was not a gate start/);
  await refused(evidence([run()], () => [{ name: "plan", conclusion: "success", steps: [] }]), /was not a gate start/);
  await refused(evidence([run({ display_title: "rightkit-shared-ci workflow_dispatch extra words", name: "ci" })]), /not named `rightkit-shared-ci <request_id>`/);
});

test("an older failed run does not hide a newer green one, and a newer failed run does not hide an older green one", async () => {
  const older = run({ id: 1, created_at: "2026-12-12T08:00:00Z", conclusion: "failure" });
  const newer = run({ id: 2, created_at: "2026-12-12T11:00:00Z" });
  assert.equal((await evidence([older, newer])).runId, 2);
  const failedLater = run({ id: 3, created_at: "2026-12-12T12:00:00Z", conclusion: "failure" });
  assert.equal((await evidence([failedLater, run({ id: 4 })])).runId, 4);
});

test("fetchCiEvidence reads the runs and every page of jobs from the API and refuses an unreadable one", async () => {
  const seen = [];
  const answer = (body, ok = true, status = 200) => ({ ok, status, json: async () => body });
  const api = (routes) => async (url, init) => {
    seen.push({ url, init });
    const route = String(url).replace("https://api.github.com/", "");
    const hit = Object.entries(routes).find(([key]) => route.startsWith(key));
    if (!hit) return answer({}, false, 404);
    return typeof hit[1] === "function" ? hit[1](route) : answer(hit[1]);
  };
  const runsRoute = `repos/${REPOSITORY}/actions/workflows/ci.yml/runs?head_sha=${SHA}&event=workflow_dispatch`;
  const all = jobs();
  const fetchImpl = api({ [runsRoute]: { workflow_runs: [run()] }, [`repos/${REPOSITORY}/actions/runs/101/jobs`]: (route) => answer(route.includes("page=2") ? { total_count: all.length, jobs: all.slice(2) } : { total_count: all.length, jobs: all.slice(0, 2) }) });
  const got = await fetchCiEvidence({ sha: SHA, tree: TREE, env: { GITHUB_TOKEN: "t0ken" }, fetchImpl });
  assert.equal(got.runId, 101);
  assert.ok(seen.every((s) => s.init.headers.authorization === "Bearer t0ken" && s.init.redirect === "error"));
  await refused(fetchCiEvidence({ sha: SHA, tree: TREE, env: {}, fetchImpl: api({}) }), /HTTP 404\); an unreadable API is no proof/);
  await refused(fetchCiEvidence({ sha: SHA, tree: TREE, env: {}, fetchImpl: async () => { throw new Error("offline"); } }), /offline/);
});

test("the receipt of a broker admission must carry the ci evidence for its own commit, and no signed-receipt provenance is asked for", () => {
  const units = [{ name: "@rightkit/theme", version: "1.2.3" }];
  const allow = { hostExclusion: [], noTest: [], ignored: [], missingAssets: [] };
  const base = { schema: "rk-publish-admission.v2", mode: "broker", requestId: "rr-job-1", repository: REPOSITORY, sourceSha: SHA, runId: "9", runAttempt: "1", registry: "npm", units: ["@rightkit/theme"], versions: { "@rightkit/theme": "1.2.3" }, allow,
    gate: { command: `rightkit-gate --to check --commit ${SHA}`, exit: 0, classAScans: 12 } };
  const q = (ciEvidence) => ({ schema: "rightkit.unit-qualification/1", commit: SHA, artifactSha256: "c".repeat(64), unit: { kind: "npm", name: "@rightkit/theme", version: "1.2.3" }, ...(ciEvidence ? { ciEvidence } : {}) });
  const ci = { runId: 101, name: "rightkit-shared-ci rr-job-1", requestId: "rr-job-1", headSha: SHA, event: "workflow_dispatch", tree: TREE };
  const check = (qualification) => verifyAdmissionReceipt({ ...base, qualification }, { repository: REPOSITORY, sourceSha: SHA, runId: "9", runAttempt: "1", registry: "npm", units, allow });
  assert.ok(check(q(ci)));
  assert.throws(() => check(q(null)), /no exact-commit ci evidence/);
  assert.throws(() => check(q({ ...ci, headSha: "c".repeat(40) })), /no exact-commit ci evidence/);
  assert.throws(() => check(q({ ...ci, event: "push" })), /no exact-commit ci evidence/);
  assert.throws(() => check(q({ ...ci, name: "ci" })), /no exact-commit ci evidence/);
});

test("the signed-receipt verification is gone from the admission", () => {
  for (const name of ["verifyQualificationReceipts", "enrolledPins"]) assert.equal(admission[name], undefined, `${name} is retired`);
});
