// L16, main only (NN-26): the pure rule in step1c.mjs.
import assert from "node:assert/strict";
import test from "node:test";
import { mainOnlyProblem } from "./step1c.mjs";

test("L16: main passes and a feature branch is refused", () => {
  assert.equal(mainOnlyProblem({ branch: "main" }), null);
  assert.match(mainOnlyProblem({ branch: "feature/x" }), /L16/);
});

test("L16: a claude/* cloud branch is carved out (GC-A17) but a lookalike is not", () => {
  assert.equal(mainOnlyProblem({ branch: "claude/fix-gate" }), null);
  assert.match(mainOnlyProblem({ branch: "claudeish/x" }), /L16/);
  assert.match(mainOnlyProblem({ branch: "claude/" }), /L16/);
});

test("L16: a detached HEAD passes only for --commit from a main checkout", () => {
  const sha = "a".repeat(40);
  assert.equal(mainOnlyProblem({ branch: null, commitArg: sha, checkoutBranch: "main" }), null);
  assert.match(mainOnlyProblem({ branch: null, checkoutBranch: "main" }), /detached/);
  assert.match(mainOnlyProblem({ branch: null, commitArg: sha, checkoutBranch: "feature/x" }), /L16/);
});

test("L16: GitHub Actions detached HEAD on refs/heads/main passes", () => {
  assert.equal(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/main" } }), null);
});

test("L16: hosted pull-request and claude/* refs are judged as the hosted checkout, a stray ref is not", () => {
  assert.equal(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/pull/123/merge" } }), null);
  assert.equal(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/claude/fix" } }), null);
  assert.match(mainOnlyProblem({ branch: null, env: { GITHUB_ACTIONS: "true", GITHUB_REF: "refs/heads/feature" } }), /L16/);
  assert.match(mainOnlyProblem({ branch: null, env: { GITHUB_REF: "refs/pull/123/merge" } }), /L16/, "a pull ref off GitHub Actions is not carved out");
});
