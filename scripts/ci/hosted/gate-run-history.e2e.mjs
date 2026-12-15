// Live, read-only. Run on demand while GitHub retains the incidents.
// These tests must never fall back to a local response or a different run.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("../gate-run-report.mjs", import.meta.url));
const windows = 151356709012, mac = 151356708947;
const failure = ["bogusyogi/rightkit", "49200285212", "1", "84e994ebb06f2b74205ceb55a6f36ceab1cf402c"];
const later = ["bogusyogi/rightkit", "49218135437", "1", "1dbed8b6920c787984410ac2670c893e9f02971a"];
const placement = ["bogusyogi/rustright", "48758701392", "1", "5fe12b657f4875f5b2f66efd19f2efb79ad9f737"];
function run(identity, ids, code, refusal) {
  const r = spawnSync(process.execPath, [cli, ...identity, ...ids.map(String)], { encoding: "utf8", timeout: 25000 });
  assert.ifError(r.error);
  assert.equal(r.status, code, r.stderr);
  if (refusal) {
    assert.equal(r.stdout, "");
    assert.match(r.stderr, refusal);
    return;
  }
  const doc = JSON.parse(r.stdout);
  assert.deepEqual([doc.repo, doc.run, doc.attempt, doc.sha], identity);
  assert.deepEqual(doc.jobs.map(j => j.id), ids);
  return doc;
}

test("L156 cancelled Mac placements never report a test duration or a verdict", () => {
  const { jobs } = run(placement, [149892725141, 149892725236, 149892725403], 2);
  for (const job of jobs.slice(0, 2)) {
    assert.equal(job.placement, "unplaced");
    assert.equal(job.queueMs, 901000);
    assert.equal(job.runnerMs, null);
    assert.equal(job.verdict, null);
    assert.deepEqual(job.steps, []);
  }
  assert.equal(jobs[2].verdict, "passed");
  assert.equal(jobs[2].queueMs, 604000);
  assert.equal(jobs[2].runnerMs, 571000);
  assert.ok(jobs[2].steps.length > 0);
});

test("L212 preserve the Windows failure after a different commit passed the same step", () => {
  const original = run(failure, [windows], 1);
  const failed = original.jobs[0].steps.filter(s => s.conclusion === "failure");
  assert.equal(failed.length, 1);
  assert.equal(failed[0].name, "Exercise the packed entry point with the generated floor");
  assert.equal(failed[0].step, 9);
  // Full workflow step, not the ~129.6 seconds between launcher log messages.
  assert.equal(failed[0].ms, 186000);
  const good = run(later, [151413868099], 0);
  assert.equal(good.jobs[0].steps.find(s => s.name === failed[0].name).conclusion, "success");
  run([...failure.slice(0, 3), later[3]], [windows], 2, /run identity mismatch/);
  run(later, [windows], 2, /job not in this attempt/);
  assert.deepEqual(run(failure, [windows], 1), original);
});

test("L197 L87 simultaneous native jobs account only for time uniquely covered by real steps", () => {
  const both = run(failure, [windows, mac], 1);
  const one = run(failure, [mac], 0);
  const [win, apple] = both.jobs;
  // Independent oracle at GitHub's one-second precision, without sorting spans.
  const seconds = job => new Set(job.steps.flatMap(({ start, ms }) =>
    Array.from({ length: ms / 1000 }, (_, i) => start / 1000 + i)));
  const w = seconds(win), m = seconds(apple);
  const unique = [...w].filter(s => !m.has(s)).length;
  assert.ok(unique > 0 && unique < w.size, "need both overlapping and exclusive spans");
  assert.equal(both.timeline.measuredMs, (m.size + unique) * 1000);
  assert.equal(one.timeline.unattributedMs - both.timeline.unattributedMs, unique * 1000);
  for (const { timeline: t } of [both, one]) assert.equal(t.end - t.start, t.measuredMs + t.unattributedMs);
});
