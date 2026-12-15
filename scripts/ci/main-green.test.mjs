import assert from "node:assert/strict";
import test from "node:test";
import { checkCommitGreen, commitGreenProblem, selectedCommit } from "./main-green.mjs";

const TIP = "b5010167ca359b9a50c781f4ebe4e232746d058e";
const OLD = "9977f1cc8a83e2d048fae69f7f979ae72f4344ee";
const run = (over) => ({ id: 1, event: "workflow_dispatch", head_branch: "main", head_sha: TIP, status: "completed", conclusion: "success", created_at: "2026-12-10T14:34:00Z", ...over });

// A publish is judged only on the commit it publishes (GC-T23, GC-A03): main's tip never enters.
test("a green gate-dispatched ci run on the commit passes whatever main's tip is", () => {
  assert.equal(commitGreenProblem({ commit: TIP, runs: [run({ id: 0, head_sha: OLD, conclusion: "failure", created_at: "2026-12-10T13:00:00Z" }), run()] }), null);
});

test("red, in progress, none, a non-dispatch event and a bad SHA each refuse", () => {
  assert.match(commitGreenProblem({ commit: TIP, runs: [run({ conclusion: "failure" })] }), /is failure/);
  assert.match(commitGreenProblem({ commit: TIP, runs: [run({ status: "in_progress", conclusion: null })] }), /is in_progress/);
  assert.match(commitGreenProblem({ commit: TIP, runs: [] }), /no gate-dispatched ci run/);
  for (const event of ["pull_request", "schedule", "push"]) assert.match(commitGreenProblem({ commit: TIP, runs: [run({ event })] }), /no gate-dispatched ci run/, `a ${event} run never qualifies`);
  assert.match(commitGreenProblem({ commit: undefined, runs: [run()] }), /not a full 40-character SHA/);
});

test("an API error refuses", async () => {
  const saved = globalThis.fetch;
  globalThis.fetch = async () => ({ ok: false, status: 403, json: async () => ({}) });
  try {
    assert.match(await checkCommitGreen({ commit: TIP, repo: "bogusyogi/rightkit", token: "x" }), /could not be read \(repos\/bogusyogi\/rightkit\/actions\/workflows\/ci\.yml\/runs\?head_sha=.*: HTTP 403\)/);
  } finally {
    globalThis.fetch = saved;
  }
});

test("a publish never reads main: the API is asked for the commit's runs only", async () => {
  const saved = globalThis.fetch; const seen = [];
  globalThis.fetch = async (url) => { seen.push(String(url)); return { ok: true, json: async () => ({ workflow_runs: [run()] }) }; };
  try {
    assert.equal(await checkCommitGreen({ commit: TIP, repo: "bogusyogi/rightkit", token: "x" }), null);
    assert.equal(seen.length, 1);
    assert.ok(seen[0].includes(`/actions/workflows/ci.yml/runs?head_sha=${TIP}`));
    assert.ok(!seen.some((u) => u.includes("/commits/main") || u.includes("branch=main")));
  } finally {
    globalThis.fetch = saved;
  }
});

test("the module has no main-tip rule left", async () => {
  const mod = await import("./main-green.mjs");
  assert.deepEqual(Object.keys(mod).sort(), ["checkCommitGreen", "commitGreenProblem", "selectedCommit"]);
});

// publish-npm-owner: the exact selected commit, not main's tip.
test("a green ci run on the exact selected commit passes", () => {
  assert.equal(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD }), run()] }), null);
  assert.match(commitGreenProblem({ commit: OLD, runs: [run({ head_sha: OLD, event: "push" })] }), /no gate-dispatched ci run/, "a green push run on the commit never qualifies it");
});

test("green only on the tip while the selected commit is an older ancestor refuses", () => {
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

test("--commit, --commit=, and env COMMIT select the commit; none is null (the CLI then refuses; there is no tip fallback)", () => {
  assert.equal(selectedCommit(["node", "main-green.mjs", "--commit", OLD], {}), OLD);
  assert.equal(selectedCommit(["node", "main-green.mjs", `--commit=${OLD}`], {}), OLD);
  assert.equal(selectedCommit(["node", "main-green.mjs"], { COMMIT: OLD }), OLD);
  assert.equal(selectedCommit(["node", "main-green.mjs", "--notice"], {}), null);
  assert.equal(selectedCommit(["node", "main-green.mjs", "--commit"], {}), "");
});

// Every route that reaches a registry hands main-green the commit it publishes, and none falls back to main's tip.
test("each publishing workflow runs main-green with its own commit", async () => {
  const fs = await import("node:fs");
  const wf = (name) => fs.readFileSync(new URL(`../../.github/workflows/${name}`, import.meta.url), "utf8");
  const expected = {
    "publish-direct.yml": /COMMIT: \$\{\{ github\.event\.workflow_run\.head_sha \|\| inputs\.head_sha \}\}[\s\S]*main-green\.mjs --commit "\$COMMIT"/,
    "qualify-direct.yml": /COMMIT: \$\{\{ github\.sha \}\}[\s\S]*main-green\.mjs --commit "\$COMMIT"/,
    "publish-owner.yml": /sourceSha[\s\S]*main-green\.mjs --commit "\$COMMIT"/,
    "publish-reviewed.yml": /sourceSha[\s\S]*main-green\.mjs --commit "\$COMMIT"/,
    "publish-npm-owner.yml": /COMMIT: \$\{\{ inputs\.commit \}\}[\s\S]*main-green\.mjs --commit "\$COMMIT"/,
    "publish-relay.yml": /main-green\.mjs --notice --commit "\$sha"/,
  };
  for (const [name, re] of Object.entries(expected)) {
    const text = wf(name);
    assert.match(text, re, name);
    assert.doesNotMatch(text, /node scripts\/ci\/main-green\.mjs(?! --)/, `${name} runs main-green with no commit`);
    assert.doesNotMatch(text, /No publish while main is red or mid-run/, name);
  }
});
