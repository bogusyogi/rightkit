import assert from "node:assert/strict";
import test from "node:test";
import { checkApproval, checkHold, checkLocalClassA, checkMain, checkMainGateRun, pushOnlyEvents, selectMainGateRun } from "./merge-batch.mjs";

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

const failedOutput = (ids) => `rightkit-gate: --to check: the code failed: ${ids.map((id) => `${id} (log /logs/${id}.log)`).join(", ")}`;
const LOGS = {
  "/logs/actionlint.log": "FAIL actionlint: required tool actionlint is missing or not runnable (the enrolled actionlint /x cannot be resolved (ENOENT)); a required scan is never skipped",
  "/logs/ghsa-audit.log": "FAIL ghsa-audit: the GitHub advisory database (OSV) could not be asked: fetch failed; class A refuses",
  "/logs/cargo-deny.log": "FAIL cargo-deny: advisory RUSTSEC-2026-0001 found in ecdsa 0.17.0",
  "/logs/rustfmt.log": "FAIL rustfmt: crates/x/src/lib.rs is not formatted",
};
const read = (p) => { if (!(p in LOGS)) throw new Error("ENOENT"); return LOGS[p]; };

test("(b) only the five environment failures pass, each read from its own log", () => {
  assert.deepEqual(checkLocalClassA({ status: 0, output: "rightkit-gate: --to check: pass (RustRight gate, check)" }, read).failed, []);
  assert.deepEqual(checkLocalClassA({ status: 1, output: failedOutput(["actionlint", "ghsa-audit"]) }, read).failed, ["actionlint", "ghsa-audit"]);
  refused(() => checkLocalClassA({ status: 1, output: failedOutput(["rustfmt"]) }, read), "b");
  refused(() => checkLocalClassA({ status: 1, output: failedOutput(["cargo-deny"]) }, read), "b");
  refused(() => checkLocalClassA({ status: 1, output: failedOutput(["shellcheck"]) }, read), "b");
  refused(() => checkLocalClassA({ status: 2, output: "rightkit-gate: the RustRight gate service is not running" }, read), "b");
  refused(() => checkLocalClassA({ status: 0, output: "" }, read), "b");
});

const ci = (over) => ({ id: 10, name: "rightkit-shared-ci push", event: "push", head_branch: "main", head_sha: MAIN, status: "completed", conclusion: "success", created_at: "2026-12-10T13:00:00Z", path: ".github/workflows/ci.yml", ...over });

test("(c) main's latest ci push run must be on main's tip, completed and green", () => {
  assert.equal(checkMain([ci()], MAIN).id, 10);
  refused(() => checkMain([ci({ conclusion: "failure" })], MAIN), "c");
  refused(() => checkMain([ci(), ci({ id: 11, status: "in_progress", conclusion: null, created_at: "2026-12-10T13:30:00Z" })], MAIN), "c");
  refused(() => checkMain([ci(), ci({ id: 12, event: "workflow_dispatch", status: "in_progress", conclusion: null, created_at: "2026-12-10T13:40:00Z" })], MAIN), "c");
  refused(() => checkMain([ci({ head_sha: HEAD })], MAIN), "c");
  refused(() => checkMain([], MAIN), "c");
});

test("(e) a qualifying or publishing run in progress refuses", () => {
  refused(() => checkMain([ci(), { id: 20, name: "qualify-direct", event: "workflow_dispatch", head_branch: "main", status: "in_progress", path: ".github/workflows/qualify-direct.yml" }], MAIN), "e");
  refused(() => checkMain([ci(), { id: 21, name: "publish-direct", event: "workflow_run", head_branch: "main", status: "queued", path: ".github/workflows/publish-direct.yml" }], MAIN), "e");
  assert.equal(checkMain([ci(), { id: 22, name: "publish", event: "workflow_dispatch", head_branch: "main", status: "completed", conclusion: "success", path: ".github/workflows/publish.yml" }], MAIN).id, 10);
});

const gateRun = (over) => ({ id: 30, event: "workflow_dispatch", head_sha: MAIN, head_branch: "main", status: "completed", conclusion: "success", created_at: "2026-12-10T13:50:00Z", path: ".github/workflows/ci.yml", ...over });
const jobs = [{ name: "hygiene", conclusion: "success" }, { name: "windows ${{ matrix.id }}", conclusion: "success" }, { name: "mark-green-macos", conclusion: "skipped" }];
const TOOLS = ["2026-12-10T13:37:51Z cargo-deny 0.20.2", "2026-12-10T13:37:52Z cargo-audit-audit 0.22.2", "2026-12-10T13:37:52Z   ACTIONLINT_VERSION: 1.7.12", "2026-12-10T13:37:52Z /home/runner/work/_temp/actionlint.tar.gz: OK", "2026-12-10T13:37:52Z version: 0.11.0"];
const PASS = [...TOOLS, "2026-12-10T13:54:54Z rightkit-gate: --to check: pass (RustRight gate, check)"].join("\n");
const ctx = { newMain: MAIN };
const input = (over = {}) => ({ run: gateRun(), jobs, hygieneLog: PASS, ...over });

test("after the merge: the gate-dispatched ci run on main's new tip must be green with no failed job and the gate's pass; no run on the pull-request head is asked for", () => {
  const ok = checkMainGateRun(input(), ctx);
  assert.equal(ok.run.id, 30);
  assert.equal(ok.quotes.length, 6);
  refused(() => checkMainGateRun(input({ hygieneLog: PASS.replace("cargo-deny 0.20.2", "cargo-deny 0.19.0") }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: undefined }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ conclusion: "failure" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ status: "in_progress", conclusion: null }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ jobs: [...jobs, { name: "windows shard-1", conclusion: "failure" }] }), ctx), "after");
  refused(() => checkMainGateRun(input({ hygieneLog: "rightkit-gate: --to check: the code failed: actionlint" }), ctx), "after");
});

test("after the merge: a push run never qualifies, nor does a dispatch run on another commit", () => {
  refused(() => checkMainGateRun(input({ run: gateRun({ event: "push" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ event: "pull_request" }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ head_sha: HEAD }) }), ctx), "after");
  refused(() => checkMainGateRun(input({ run: gateRun({ head_sha: undefined }) }), ctx), "after");
});

test("after the merge: selecting the run reads only ci.yml runs on the new tip; a push-only tip is null (keep waiting), a dispatch is accepted, none yet is null", () => {
  const push = ci({ head_sha: MAIN });
  assert.equal(selectMainGateRun([push, gateRun()], MAIN).id, 30);
  assert.equal(selectMainGateRun([gateRun({ id: 31, created_at: "2026-12-10T14:00:00Z" }), gateRun()], MAIN).id, 31);
  assert.equal(selectMainGateRun([gateRun({ head_sha: HEAD })], MAIN), null);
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
