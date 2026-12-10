import assert from "node:assert/strict";
import test from "node:test";
import { checkMainGreen, mainGreenProblem } from "./main-green.mjs";

const TIP = "b5010167ca359b9a50c781f4ebe4e232746d058e";
const OLD = "9977f1cc8a83e2d048fae69f7f979ae72f4344ee";
const run = (over) => ({ id: 1, event: "push", head_branch: "main", head_sha: TIP, status: "completed", conclusion: "success", created_at: "2026-12-10T14:34:00Z", ...over });

test("a green ci push run on main's tip passes", () => {
  assert.equal(mainGreenProblem({ mainSha: TIP, runs: [run({ id: 0, head_sha: OLD, created_at: "2026-12-10T13:00:00Z" }), run()] }), null);
});

test("red, in progress, not on the tip, none, and an unreadable tip each refuse", () => {
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ conclusion: "failure" })] }), /is failure/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ status: "in_progress", conclusion: null })] }), /is in_progress/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ head_sha: OLD })] }), /not main's tip/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [] }), /no ci push run/);
  assert.match(mainGreenProblem({ mainSha: TIP, runs: [run({ event: "pull_request" })] }), /no ci push run/);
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
