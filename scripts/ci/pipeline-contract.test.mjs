// docs/PIPELINE-ARCHITECTURE.md section 5 is the invariant table: every row names the tests that enforce it, or its gap.
// This file holds the table to that (a named test that does not exist fails here) and enforces the entry-point half of
// P1 and P4 itself: each place a push, a compile or a qualification starts runs the check first.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
// A Windows checkout may hold CRLF (core.autocrlf): the table parser splits on "\n" and strips the closing "|".
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8").replace(/\r\n/g, "\n");
const workflow = (name) => parseYaml(read(`.github/workflows/${name}`));
const STATUSES = new Set(["enforced", "partial", "gap"]);

/** Section 5 rows: { id, invariant, refs: [{ file, fragment }], status, gap }. */
function invariants() {
  const doc = read("docs/PIPELINE-ARCHITECTURE.md");
  const section = doc.split(/^## 5\. Invariants$/m)[1]?.split(/^## /m)[0];
  assert.ok(section, "docs/PIPELINE-ARCHITECTURE.md has no '## 5. Invariants' section");
  return section.split("\n").filter((line) => /^\| P\d+ \|/.test(line)).map((line) => {
    const cells = line.slice(1, -1).split(" | ").map((c) => c.trim());
    assert.equal(cells.length, 5, `invariant row must have 5 cells: ${line.slice(0, 80)}`);
    const [id, invariant, enforced, status, gap] = cells;
    const refs = [...enforced.matchAll(/`([^`]+)` "([^"]+)"/g)].map((m) => ({ file: m[1], fragment: m[2] }));
    return { id, invariant, refs, status, gap };
  });
}

test("every invariant names the tests that enforce it, or its gap", () => {
  const rows = invariants();
  assert.ok(rows.length >= 10, `expected the P1-P10 rows, found ${rows.length}`);
  assert.deepEqual(rows.map((r) => r.id), rows.map((_, i) => `P${i + 1}`), "invariant ids run P1, P2, ... without gaps or repeats");
  for (const row of rows) {
    assert.ok(STATUSES.has(row.status), `${row.id}: status must be enforced, partial or gap, not ${JSON.stringify(row.status)}`);
    if (row.status !== "gap") assert.ok(row.refs.length > 0, `${row.id}: ${row.status} needs at least one \`file\` "test name" reference`);
    if (row.status === "enforced") assert.equal(row.gap, "—", `${row.id}: an enforced invariant has no gap`);
    else assert.ok(row.gap && row.gap !== "—", `${row.id}: a ${row.status} invariant must say what is missing`);
    for (const { file, fragment } of row.refs) {
      assert.ok(fs.existsSync(path.join(ROOT, file)), `${row.id}: ${file} does not exist`);
      assert.ok(read(file).includes(fragment), `${row.id}: ${file} has no test "${fragment}"`);
    }
  }
});

const PREFLIGHT = /^(?:RK_PUSH_BEFORE="\$\(git rev-parse HEAD\^\)" )?node scripts\/preflight\.mjs$/;
const isPreflight = (s) => PREFLIGHT.test(s.run?.trim() ?? "");
// What may run before preflight in plan: checkout, node and pnpm setup, the script-free install of the release closure that preflight's
// own checks import (7899ed382), and a gate start's check that the checkout is the named commit and tree (f6b8c8bf1).
const CLOSURE_INSTALL = "pnpm install --filter rightkit-shared --filter @rightkit/release... --frozen-lockfile --ignore-scripts";
const TREE_CHECK = `set -euo pipefail
test "$(git rev-parse HEAD)" = "$RK_EXPECTED_SHA"
test "$(git rev-parse 'HEAD^{tree}')" = "$RK_EXPECTED_TREE"`;
const beforePreflight = (s) => /^(actions\/(checkout|setup-node)|pnpm\/action-setup)@/.test(s.uses ?? "") || [CLOSURE_INSTALL, TREE_CHECK].includes(s.run?.trim());
/**
 * Commit and push run no gate and no local hook check (docs/GATE-CONTRACT.md:32). What the contract needs of ci.yml, as problems: it starts
 * only by dispatch (9e9f6a23f), the plan job runs scripts/preflight.mjs before anything else runs, and hygiene needs plan. No hosted job
 * runs Class A (98ae420ec; ci-scans-contract.mjs holds that rule). Takes the parsed workflow so a test can damage it and see this fail.
 */
export function pushCheckProblems(parsed) {
  const problems = [];
  const on = parsed.on ?? parsed.true;
  if (!on || typeof on !== "object" || Object.keys(on).join() !== "workflow_dispatch") problems.push("ci.yml does not start by dispatch only");
  const plan = parsed.jobs?.plan?.steps ?? [];
  const preflight = plan.findIndex(isPreflight);
  if (preflight < 0) problems.push("the plan job does not run node scripts/preflight.mjs");
  else if (!plan.slice(0, preflight).every(beforePreflight)) problems.push("something other than checkout and setup runs before preflight in plan");
  if (!(parsed.jobs?.hygiene?.needs ?? []).includes("plan")) problems.push("hygiene does not need plan");
  return problems;
}

test("P1: ci.yml starts by dispatch only, plan runs preflight first and hygiene needs plan; breaking any of them fails", () => {
  const parsed = workflow("ci.yml");
  assert.deepEqual(pushCheckProblems(parsed), []);
  // Remove the preflight step: the contract fails.
  const noPreflight = structuredClone(parsed);
  noPreflight.jobs.plan.steps = noPreflight.jobs.plan.steps.filter((s) => !isPreflight(s));
  assert.match(pushCheckProblems(noPreflight).join("\n"), /plan job does not run node scripts\/preflight\.mjs/);
  // Move preflight behind another step, add a push trigger, or cut hygiene loose from plan: the contract fails.
  const late = structuredClone(parsed);
  late.jobs.plan.steps = [{ run: "echo first" }, ...late.jobs.plan.steps];
  assert.match(pushCheckProblems(late).join("\n"), /before preflight/);
  const pushed = structuredClone(parsed);
  pushed.on.push = { branches: ["main"] };
  assert.match(pushCheckProblems(pushed).join("\n"), /dispatch only/);
  const loose = structuredClone(parsed);
  loose.jobs.hygiene.needs = [];
  assert.match(pushCheckProblems(loose).join("\n"), /hygiene does not need plan/);
  // No local hook is part of it: the tree commits none.
  assert.equal(fs.existsSync(path.join(ROOT, ".githooks")), false, "RightKit commits no git hook (GATE-CONTRACT:32)");
});

/** Every job a job needs, directly or not. */
const needsOf = (jobs, name, seen = new Set()) => {
  for (const dep of [].concat(jobs[name]?.needs ?? [])) if (!seen.has(dep)) { seen.add(dep); needsOf(jobs, dep, seen); }
  return seen;
};
const stepIndex = (steps, predicate) => steps.findIndex(predicate);

test("P1: ci.yml runs preflight first in plan, and every other job needs plan", () => {
  const { jobs } = workflow("ci.yml");
  const steps = jobs.plan.steps;
  const check = stepIndex(steps, isPreflight);
  assert.ok(check >= 0, "plan runs node scripts/preflight.mjs");
  assert.ok(steps.slice(0, check).every(beforePreflight), "only checkout and setup come before it");
  for (const name of Object.keys(jobs).filter((j) => !["private-repo-guard", "plan"].includes(j))) {
    assert.ok(needsOf(jobs, name).has("plan"), `${name} must need plan`);
  }
});

test("P1: publish.yml runs preflight in scans before installing any tool", () => {
  const { jobs } = workflow("publish.yml");
  const steps = jobs.scans.steps;
  const check = stepIndex(steps, (s) => s.run?.trim() === "node live/scripts/preflight.mjs");
  assert.ok(check >= 0, "scans runs node live/scripts/preflight.mjs");
  // The merge-base fetch and the script-free install of the release closure are what preflight needs (7899ed382).
  const FETCH = `for dir in source live; do
  git -C "$dir" fetch --no-tags --depth=200 origin +refs/heads/main:refs/remotes/origin/main
  git -C "$dir" fetch --no-tags --deepen=200 origin "$HEAD_SHA" || true
done`;
  assert.ok(steps.slice(0, check).every((s) => beforePreflight(s) || s.run?.trim() === FETCH), "only checkouts, the merge-base fetch and setup come before it");
  const scans = stepIndex(steps, (s) => /run-deterministic-scans\.mjs/.test(s.run ?? ""));
  assert.ok(scans > check, "the class A scans run after it");
  for (const name of Object.keys(jobs).filter((j) => !["guard", "scans"].includes(j))) {
    assert.ok(needsOf(jobs, name).has("scans"), `${name} must need scans`);
  }
});

test("P4: ci.yml compiles natively only on a broker dispatch", () => {
  const { jobs } = workflow("ci.yml");
  const native = Object.entries(jobs).filter(([, job]) => /^(windows|macos|xcode)-/.test(String(job["runs-on"] ?? "")));
  assert.ok(native.length >= 4, "the native shard and closure jobs are present");
  for (const [name, job] of native) assert.match(String(job.if ?? ""), /github\.event_name == 'workflow_dispatch'/, `${name} runs natively on push or pull request`);
});
