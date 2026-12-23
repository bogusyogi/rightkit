import assert from "node:assert/strict";
import test from "node:test";
import { checkApproval, checkHold, checkLocalClassA, checkMain, checkMainGateRun, mergeBatch, pushOnlyEvents, selectMainGateRun } from "./merge-batch.mjs";

const HEAD = "c312fe437b6857450b04f2eee3c3e1a5ea196098";
const MAIN = "9977f1cc8a83e2d048fae69f7f979ae72f4344ee";
const refused = (fn, check) => assert.throws(fn, (e) => e.message.startsWith(`(${check}) `));

test("(a) an approval must name this pull request at the exact head; a cited base, a later rejection or another head refuses", () => {
  const H = HEAD.slice(0, 9);
  assert.equal(checkApproval([{ id: 1, body: `Reviewer (Grok): approved — proposal 42, the merger's feed commit as rightkit#2203 at \`${H}\`, by route 28.` }], HEAD, 2203).kind, "approved");
  assert.equal(checkApproval([{ id: 1, body: `Reviewer (Grok): approved — rightkit#2203, the patch at \`${H}\` (six commits).` }], HEAD, 2203).kind, "approved");
  refused(() => checkApproval([{ id: 1, body: "Reviewer (Grok): approved — rightkit#2203 at `ae9cb7e09`." }], HEAD, 2203), "a");
  refused(() => checkApproval([{ id: 1, body: `Reviewer (Grok): approved — rightkit#2196 at \`ae9cb7e09\`, six commits on \`${H}\`.` }], HEAD, 2203), "a");
  refused(() => checkApproval([{ id: 1, body: `Reviewer (Grok): approved — rightkit#2196 at \`${H}\`.` }], HEAD, 2203), "a");
  refused(() => checkApproval([{ id: 1, body: `RightKit audit: Reviewer (Grok): approved rightkit#2203 at \`${H}\`` }], HEAD, 2203), "a");
  refused(() => checkApproval([
    { id: 1, body: `Reviewer (Grok): approved — rightkit#2203 at \`${H}\`.` },
    { id: 2, body: `Reviewer (Grok): rejected — rightkit#2203 at \`${H}\`, the diff changed.` },
  ], HEAD, 2203), "a");
  refused(() => checkApproval([], HEAD, 2203), "a");
  refused(() => checkApproval([
    { id: 1, body: `Reviewer (Grok): approved — rightkit#2203 at \`${H}\`.` },
    { id: 2, body: "Reviewer (Grok): rejected — the feed pull request #2203, its INDEX.md line is wrong." },
  ], HEAD, 2203), "a");
  refused(() => checkApproval([
    { id: 1, body: `Reviewer (Grok): approved — rightkit#2203 at \`${H}\`.` },
    { id: 2, body: `Reviewer (Grok): rejected — the commit ${HEAD.slice(0, 12)}, for the reason below.` },
  ], HEAD, 2203), "a");
});

test("(b) the local Class A must pass whole: no scan is exempt now that no hosted job runs Class A", () => {
  assert.deepEqual(checkLocalClassA({ status: 0, output: "rightkit-gate: --to preflight: pass (RustRight gate, preflight)" }).failed, []);
  for (const id of ["actionlint", "ghsa-audit", "cargo-deny", "shellcheck", "rustfmt"]) {
    refused(() => checkLocalClassA({ status: 1, output: `rightkit-gate: --to preflight: the code failed: ${id} (log /logs/${id}.log)` }), "b");
  }
  refused(() => checkLocalClassA({ status: 2, output: "rightkit-gate: the RustRight gate service is not running" }), "b");
  refused(() => checkLocalClassA({ status: 0, output: "" }), "b");
});

const ci = (over) => ({ id: 10, name: "rightkit-shared-ci batch", event: "workflow_dispatch", head_branch: "main", head_sha: MAIN, status: "completed", conclusion: "success", created_at: "2026-12-10T13:00:00Z", path: ".github/workflows/ci.yml", ...over });

test("(c) the latest main dispatch must be on main's tip, completed and green", () => {
  assert.equal(checkMain([ci()], MAIN).id, 10);
  refused(() => checkMain([ci({ conclusion: "failure" })], MAIN), "c");
  refused(() => checkMain([ci(), ci({ id: 11, status: "in_progress", conclusion: null, created_at: "2026-12-10T13:30:00Z" })], MAIN), "c");
  refused(() => checkMain([ci(), ci({ id: 12, event: "push", status: "in_progress", conclusion: null, created_at: "2026-12-10T13:40:00Z" })], MAIN), "c");
  refused(() => checkMain([ci({ head_sha: HEAD })], MAIN), "c");
  refused(() => checkMain([], MAIN), "c");
});

test("(c) a legacy push cannot qualify main or mask a failed dispatch", () => {
  const push = ci({ event: "push", id: 14, created_at: "2026-12-10T14:00:00Z" });
  refused(() => checkMain([push], MAIN), "c");
  refused(() => checkMain([push, ci({ conclusion: "failure" })], MAIN), "c");
  refused(() => checkMain([ci(), ci({ id: 15, created_at: "2026-12-10T14:01:00Z", conclusion: "failure" })], MAIN), "c");
  refused(() => checkMain([ci({ head_branch: "feature" })], MAIN), "c");
  assert.equal(checkMain([push, ci()], MAIN).id, 10);
  assert.match(mergeBatch.toString(), /ci\.yml\/runs\?branch=main&event=workflow_dispatch&/);
});

test("(e) a qualifying or publishing run in progress refuses", () => {
  refused(() => checkMain([ci(), { id: 20, name: "publish-crate-owner", event: "workflow_dispatch", head_branch: "main", status: "in_progress", path: ".github/workflows/publish-crate-owner.yml" }], MAIN), "e");
  refused(() => checkMain([ci(), { id: 21, name: "publish-direct", event: "workflow_run", head_branch: "main", status: "queued", path: ".github/workflows/publish-direct.yml" }], MAIN), "e");
  assert.equal(checkMain([ci(), { id: 22, name: "publish", event: "workflow_dispatch", head_branch: "main", status: "completed", conclusion: "success", path: ".github/workflows/publish.yml" }], MAIN).id, 10);
});

const gateRun = (over) => ({ id: 30, event: "workflow_dispatch", head_sha: MAIN, head_branch: "main", status: "completed", conclusion: "success", created_at: "2026-12-10T13:50:00Z", path: ".github/workflows/ci.yml", ...over });
const jobs = [{ name: "hygiene", conclusion: "success" }, { name: "windows ${{ matrix.id }}", conclusion: "success" }, { name: "mark-green-macos", conclusion: "skipped" }];
const ctx = { newMain: MAIN };
const input = (over = {}) => ({ run: gateRun(), jobs, ...over });

test("after the merge: the gate-dispatched ci run on main's new tip must be green with no failed job and the gate's pass; no run on the pull-request head is asked for", () => {
  const ok = checkMainGateRun(input(), ctx);
  assert.equal(ok.run.id, 30);
  assert.equal(ok.quotes.length, 1);
  refused(() => checkMainGateRun(input({ run: undefined }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ conclusion: "failure" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ status: "in_progress", conclusion: null }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ jobs: [...jobs, { name: "windows shard-1", conclusion: "failure" }] }), ctx), "after");
});

test("after the merge: a push run never qualifies, nor does a dispatch run on another commit", () => {
  refused(() => checkMainGateRun(input({ run: gateRun({ event: "push" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ event: "pull_request" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ head_sha: HEAD }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ head_branch: "feature" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ head_sha: undefined }) }), ctx), "after");
});

test("after the merge: selecting the run reads only ci.yml runs on the new tip; a push-only tip is null (keep waiting), a dispatch is accepted, none yet is null", () => {
  const push = ci({ event: "push" });
  assert.equal(selectMainGateRun([push, gateRun()], MAIN).id, 30);
  assert.equal(selectMainGateRun([gateRun({ id: 31, created_at: "2026-12-10T14:00:00Z" }), gateRun()], MAIN).id, 31);
  assert.equal(selectMainGateRun([gateRun({ head_sha: HEAD })], MAIN), null);
  assert.equal(selectMainGateRun([gateRun({ head_branch: "feature" })], MAIN), null);
  assert.equal(selectMainGateRun([], MAIN), null);
  assert.equal(selectMainGateRun([push], MAIN), null);
  assert.equal(selectMainGateRun([push, ci({ id: 12, event: "pull_request" })], MAIN), null);
  assert.deepEqual(pushOnlyEvents([push, ci({ id: 12, event: "pull_request", head_sha: MAIN }), gateRun()], MAIN), ["push", "pull_request"]);
  assert.deepEqual(pushOnlyEvents([gateRun()], MAIN), []);
});

const post = (id, at, body) => ({ id, created_at: at, body });
const NOW = Date.parse("2026-12-10T14:30:00Z");

test("(e) a hold on the board: open refuses; an end, an expiry or another repository's hold does not hold main", () => {
  assert.equal(checkHold([], NOW), null);
  refused(() => checkHold([post(1, "2026-12-10T14:00:00Z", "**RightKit asks.**\n- Hold: start rightkit for @rightkit/ci 0.4.1")], NOW), "e");
  assert.equal(checkHold([post(1, "2026-12-10T14:00:00Z", "Hold: start rightkit 31"), post(2, "2026-12-10T14:20:00Z", "Hold: end rightkit")], NOW), null);
  assert.deepEqual(checkHold([post(1, "2026-12-10T13:20:00Z", "Hold: start rightkit 31")], NOW), { expired: 1 });
  refused(() => checkHold([post(1, "2026-12-10T13:20:00Z", "Hold: start rightkit 31"), post(2, "2026-12-10T14:10:00Z", "Hold: start rightkit 31, the chain runs longer")], NOW), "e");
  refused(() => checkHold([post(2, "2026-12-10T13:50:00Z", "Hold: end rightkit"), post(1, "2026-12-10T14:00:00Z", "Hold: start rightkit 31")], NOW), "e");
  assert.equal(checkHold([post(1, "2026-12-10T14:00:00Z", "Hold: start bogusyogi/coderight for its engine")], NOW), null);
  refused(() => checkHold([post(1, "not a time", "Hold: start rightkit 31")], NOW), "e");
});
