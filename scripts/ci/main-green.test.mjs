import assert from "node:assert/strict";
import test from "node:test";
import { checkCommitGreen, checkMainGreen, commitGreenProblem, mainGreenProblem, selectedCommit } from "./main-green.mjs";

const TIP = "b5010167ca359b9a50c781f4ebe4e232746d058e";
const OLD = "9977f1cc8a83e2d048fae69f7f979ae72f4344ee";
const run = (over) => ({ id: 1, event: "workflow_dispatch", head_branch: "main", head_sha: TIP, status: "completed", conclusion: "success", created_at: "2026-12-10T14:34:00Z", ...over });

test("a green gate-dispatched ci run on main's tip passes", () => {
  assert.equal(mainGreenProblem({ mainSha: TIP, runs: [run({ id: 0, head_sha: OLD, created_at: "2026-12-10T13:00:00Z" }), run()] }), null);
});

test("red, in progress, not on the tip, none, and an unreadable tip each refuse", () => {
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ conclusion: "failure" })] }), /is failure/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ status: "in_progress", conclusion: null })] }), /is in_progress/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ head_sha: OLD })] }), /not main's tip/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [] }), /no gate-dispatched ci run/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "pull_request" })] }), /no gate-dispatched ci run/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "schedule" })] }), /no gate-dispatched ci run/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "push" })] }), /no gate-dispatched ci run/, "a green push run compiled nothing and never qualifies");
  assert.match(mainGreenProblem({ mainSha: undefined, runs: [run()] }), /could not be read/);
});

test("an API error refuses", async () => {
  const saved = globalThis.fetch;
  globalThis.fetch = async () => ({ ok: false, status: 403, json: async () => ({}) });
  try {
    assert.match(await checkMainGreen({ repo: "bogusyogi/rightkit", token: "x" }), /could not be read \(repos\/bogusyogi\/rightkit\/commits\/main: HTTP 403\)/);
  } finally {
    globalThis.fetch = saved;
  }
});

test("a green gate-dispatched ci run on main's tip passes, with no push run at all", () => {
  assert.equal(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "workflow_dispatch" })] }), null);
});

test("the newest gate dispatch decides; push runs are ignored", () => {
  const older = "2026-12-10T13:00:00Z";
  assert.equal(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "push", head_sha: OLD }), run({ created_at: older })] }), null);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "push" }), run({ conclusion: "failure", created_at: older })] }), /is failure/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "workflow_dispatch", head_sha: OLD })] }), /\(workflow_dispatch\) is on 9977f1cc8, not main's tip/);
});

test("the API query no longer filters to push runs", async () => {
  const saved = globalThis.fetch; const seen = [];
  globalThis.fetch = async (url) => { seen.push(String(url)); return { ok: true, json: async () => (String(url).endsWith("/commits/main") ? { sha: TIP } : { workflow_runs: [run({ event: "workflow_dispatch" })] }) }; };
  try {
    assert.equal(await checkMainGreen({ repo: "bogusyogi/rightkit", token: "x" }), null);
    assert.ok(seen.some((u) => u.includes("/actions/workflows/ci.yml/runs?branch=main&per_page=20")));
    assert.ok(!seen.some((u) => u.includes("event=push")));
  } finally {
    globalThis.fetch = saved;
  }
});

// publish-npm-owner: the exact selected commit, not main's tip.
test("a green ci run on the exact selected commit passes", () => {
  assert.equal(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD }), run()] }), null);
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, event: "push" })] }), /no gate-dispatched ci run/, "a green push run on the commit never qualifies it");
});

test("green only on the tip while the selected commit is an older ancestor refuses", () => {
  assert.equal(mainGreenProblem({ mainSha: TIP, runs: [run()] }), null);
  assert.match(commitGreenProblem({ commit: OLD, runs: [run()] }), /9977f1cc8a83e2d048fae69f7f979ae72f4344ee has no gate-dispatched ci run/);
});

test("in progress, failed and cancelled runs on the commit each refuse, naming the commit", () => {
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, status: "in_progress", conclusion: null })] }), new RegExp(`${OLD} is in_progress`));
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, conclusion: "failure" })] }), new RegExp(`${OLD} is failure`));
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, conclusion: "cancelled" })] }), new RegExp(`${OLD} is cancelled`));
});

test("the newest run on the commit decides; runs on other commits, branches and events are ignored", () => {
  const older = "2026-12-10T13:00:00Z";
  assert.equal(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, conclusion: "failure", created_at: older }), run({ head_sha: OLD })] }), null);
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, created_at: older }), run({ head_sha: OLD, conclusion: "failure" })] }), /is failure/);
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, event: "pull_request" }), run({ head_sha: OLD, event: "schedule" }), run({ head_sha: OLD, head_branch: "feature" }), run({ head_sha: TIP })] }), /no gate-dispatched ci run/);
});

test("no run, and a commit that is not a full SHA, refuse", () => {
  assert.match(commitGreenProblem({ commit: OLD, runs: [] }), /has no gate-dispatched ci run/);
  for (const bad of ["", undefined, "HEAD", OLD.slice(0, 9), OLD.toUpperCase()]) assert.match(commitGreenProblem({ commit: bad, runs: [run({ head_sha: OLD })] }), /not a full 40-character SHA/);
});

test("checkCommitGreen queries by head_sha with per_page=100, refuses on an API error and never calls the API for a bad SHA", async () => {
  const saved = globalThis.fetch; const seen = [];
  try {
    globalThis.fetch = async (url) => { seen.push(String(url)); return { ok: true, json: async () => ({ workflow_runs: [run({ head_sha: OLD })] }) }; };
    assert.equal(await checkCommitGreen({ commit: OLD, repo: "bogusyogi/rightkit", token: "x" }), null);
    assert.deepEqual(seen, [`https://api.github.com/repos/bogusyogi/rightkit/actions/workflows/ci.yml/runs?head_sha=${OLD}&per_page=100`]);
    globalThis.fetch = async () => ({ ok: false, status: 500, json: async () => ({}) });
    assert.match(await checkCommitGreen({ commit: OLD, repo: "bogusyogi/rightkit", token: "x" }), new RegExp(`commit ${OLD}'s ci runs could not be read .*HTTP 500`));
    seen.length = 0;
    globalThis.fetch = async (url) => { seen.push(String(url)); return { ok: true, json: async () => ({ workflow_runs: [] }) }; };
    assert.match(await checkCommitGreen({ commit: "main", repo: "bogusyogi/rightkit", token: "x" }), /not a full 40-character SHA/);
    assert.deepEqual(seen, []);
  } finally {
    globalThis.fetch = saved;
  }
});

test("--commit, --commit=, and env COMMIT select the commit; none keeps the tip rule alone", () => {
  assert.equal(selectedCommit(["node", "main-green.mjs", "--commit", OLD], {}), OLD);
  assert.equal(selectedCommit(["node", "main-green.mjs", `--commit=${OLD}`], {}), OLD);
  assert.equal(selectedCommit(["node", "main-green.mjs"], { COMMIT: OLD }), OLD);
  assert.equal(selectedCommit(["node", "main-green.mjs", "--notice"], {}), null);
  assert.equal(selectedCommit(["node", "main-green.mjs", "--commit"], {}), "");
});
