// Read-only diagnosis. A job report never authorizes a release.
// node scripts/ci/gate-run-report.mjs OWNER/REPO RUN ATTEMPT SHA JOB_ID...
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";

function interval(from, to) {
  const start = Date.parse(from), end = Date.parse(to);
  assert.ok(Number.isFinite(start) && Number.isFinite(end) && end >= start, "invalid job interval");
  return { start, end, ms: end - start };
}

function jobReport(job) {
  const { id, name, conclusion } = job;
  const started = job.steps.filter(step => step.started_at && step.conclusion !== "skipped");
  const assigned = job.runner_id > 0 && started.length > 0;
  if (!assigned) {
    // GitHub fills in started_at even for a job that never received a runner.
    const unplaced = !job.runner_id && !started.length && conclusion === "cancelled";
    return { id, name, conclusion, placement: unplaced ? "unplaced" : "unverified",
      queueMs: unplaced ? interval(job.created_at, job.completed_at).ms : null,
      runnerMs: null, steps: [], verdict: null };
  }
  const steps = started.map(s => ({ step: s.number, name: s.name, conclusion: s.conclusion,
    ...interval(s.started_at, s.completed_at) }));
  const verdict = conclusion === "failure" ? "failed" :
    conclusion === "success" && steps.every(s => s.conclusion === "success") ? "passed" : null;
  return { id, name, conclusion, placement: "assigned", queueMs: interval(job.created_at, job.started_at).ms,
    runnerMs: interval(job.started_at, job.completed_at).ms, steps, verdict };
}

// Use the same enclosing window when comparing subsets. Work on two hosts
// can overlap. Time without a measured step is unknown, never added to work.
function timeline(all, selected) {
  const window = all.filter(j => j.conclusion !== "skipped");
  const start = Math.min(...window.map(j => Date.parse(j.created_at)));
  const end = Math.max(...window.map(j => Date.parse(j.completed_at)));
  assert.ok(Number.isFinite(end - start) && end >= start, "no completed measurement window");
  let cursor = start, measuredMs = 0;
  for (const span of selected.flatMap(j => j.steps).sort((a, b) => a.start - b.start)) {
    assert.ok(span.start >= start && span.end <= end, "step outside run window");
    measuredMs += Math.max(0, span.end - Math.max(span.start, cursor));
    cursor = Math.max(cursor, span.end);
  }
  return { start, end, measuredMs, unattributedMs: end - start - measuredMs };
}

function report([repo, run, attempt, sha, ...ids]) {
  assert.match(repo, /^[\w-]+\/[\w.-]+$/);
  assert.match(sha, /^[a-f0-9]{40}$/);
  for (const value of [run, attempt, ...ids]) {
    assert.match(value, /^[1-9]\d*$/);
    assert.ok(Number.isSafeInteger(Number(value)));
  }
  assert.ok(ids.length && new Set(ids).size === ids.length, "name each job exactly once");
  const route = `repos/${repo}/actions/runs/${run}/attempts/${attempt}/jobs?per_page=100`;
  const result = spawnSync("gh", ["api", route], { encoding: "utf8", timeout: 20000, windowsHide: true, maxBuffer: 8 << 20 });
  assert.equal(result.status, 0, "cannot read GitHub job evidence");
  const { jobs, total_count } = JSON.parse(result.stdout);
  assert.ok(jobs.length === total_count && new Set(jobs.map(j => j.id)).size === jobs.length, "incomplete job listing");
  for (const j of jobs) {
    assert.ok(j.run_id === Number(run) && j.run_attempt === Number(attempt) && j.head_sha === sha, "run identity mismatch");
    assert.equal(j.status, "completed", "attempt still open");
  }
  const selected = ids.map(id => {
    const job = jobs.find(j => j.id === Number(id));
    assert.ok(job, "job not in this attempt: " + id);
    return jobReport(job);
  });
  console.log(JSON.stringify({ repo, run, attempt, sha, jobs: selected, timeline: timeline(jobs, selected) }));
  return selected.some(j => j.verdict === "failed") ? 1 : selected.every(j => j.verdict === "passed") ? 0 : 2;
}

try { process.exitCode = report(process.argv.slice(2)); }
catch (error) { console.error(error.message); process.exitCode = 2; }
