// orthic#36 RK-06 (G16, GC-A27): every job in every .github/workflows file has a timeout-minutes, and no arm of it is
// above 60 except the rows below. The list only shrinks: a row whose job is gone or is now at 60 or less fails, and so
// does raising a listed limit or adding a job above 60. Publication jobs are lowered row by row once their runs are
// measured; publish-relay waits for crates.io rate limits and compiles nothing.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const WORKFLOWS = path.join(ROOT, ".github/workflows");
const MAX = 60;

// { file, job, limit }: the limit each job carries today, as the ceiling it may not rise above.
export const ABOVE_60 = [
  { file: "publish.yml", job: "scans", limit: 120 },
  { file: "publish.yml", job: "pack", limit: 120 },
  { file: "publish.yml", job: "verify", limit: 120 },
  { file: "publish.yml", job: "verify-linux", limit: 120 },
  { file: "qualify-direct.yml", job: "qualify", limit: 120 },
  { file: "qualify-runtime.yml", job: "measure", limit: 100 },
  { file: "publish-direct.yml", job: "upload", limit: 120 },
  { file: "publish-reviewed.yml", job: "upload", limit: 120 },
  { file: "publish-app.yml", job: "publish", limit: 90 },
  { file: "reviewed-registry-readback.yml", job: "consumer", limit: 90 },
  { file: "ffmpeg-windows.yml", job: "build", limit: 120 },
  { file: "publish-relay.yml", job: "relay", limit: 180 },
];

/** Every number a `timeout-minutes` value can take: a plain number, or each numeric arm of an `a && N || M` expression. */
export function limitArms(value) {
  const text = String(value);
  if (/^\d+$/.test(text)) return [Number(text)];
  const inner = /^\$\{\{([\s\S]*)\}\}$/.exec(text.trim())?.[1];
  const arms = inner === undefined ? [] : [...inner.matchAll(/(?:&&|\|\|)\s*(\d+)(?![\w.])/g)].map((m) => Number(m[1]));
  if (arms.length === 0) throw new Error(`timeout-minutes ${JSON.stringify(text)} is neither a number nor an expression with numeric arms`);
  return arms;
}

/** Problems of a set of parsed workflows against an exception list; [] when none. */
export function limitProblems(workflows, exceptions) {
  const problems = [];
  const seen = new Set();
  for (const [file, workflow] of Object.entries(workflows)) {
    for (const [job, body] of Object.entries(workflow.jobs ?? {})) {
      const where = `${file} job ${job}`;
      if (body["timeout-minutes"] === undefined) { problems.push(`${where}: no timeout-minutes (GitHub's default is 360)`); continue; }
      const top = Math.max(...limitArms(body["timeout-minutes"]));
      const row = exceptions.find((e) => e.file === file && e.job === job);
      if (!row) { if (top > MAX) problems.push(`${where}: limit ${top} is above ${MAX} and not on the list`); continue; }
      seen.add(row);
      if (top > row.limit) problems.push(`${where}: limit ${top} is above its listed ${row.limit}`);
      else if (top <= MAX) problems.push(`${where}: limit ${top} is within ${MAX}; delete its row from the list`);
      else if (top < row.limit) problems.push(`${where}: limit ${top} is below its listed ${row.limit}; lower the row`);
    }
  }
  for (const row of exceptions) if (!seen.has(row)) problems.push(`list row ${row.file} job ${row.job}: the job is gone; delete the row`);
  return problems;
}

const workflows = () => Object.fromEntries(fs.readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).sort()
  .map((f) => [f, parseYaml(fs.readFileSync(path.join(WORKFLOWS, f), "utf8"))]));

test("every job of every workflow has a limit, and none is above 60 except the shrinking list", () => {
  assert.deepEqual(limitProblems(workflows(), ABOVE_60), []);
});

test("limit arms are read from a number and from a gate-start expression", () => {
  assert.deepEqual(limitArms(30), [30]);
  assert.deepEqual(limitArms("${{ needs.plan.outputs.gate_start == 'true' && 20 || 60 }}"), [20, 60]);
  assert.deepEqual(limitArms("${{ needs.plan.outputs.gate_start == 'true' && 20 || 150 }}"), [20, 150]);
  assert.throws(() => limitArms("${{ inputs.minutes }}"), /neither a number/);
});

test("a missing limit, a 61, a raised listed limit, a stale row and a gone job are each a problem", () => {
  const wf = (limit) => ({ "w.yml": { jobs: { a: limit === undefined ? {} : { "timeout-minutes": limit } } } });
  const row = (limit) => [{ file: "w.yml", job: "a", limit }];
  assert.deepEqual(limitProblems(wf(60), []), []);
  assert.match(limitProblems(wf(undefined), [])[0], /no timeout-minutes/);
  assert.match(limitProblems(wf(61), [])[0], /above 60 and not on the list/);
  assert.match(limitProblems(wf("${{ x && 20 || 150 }}"), [])[0], /limit 150 is above 60/);
  assert.deepEqual(limitProblems(wf(120), row(120)), []);
  assert.match(limitProblems(wf(121), row(120))[0], /above its listed 120/);
  assert.match(limitProblems(wf(60), row(120))[0], /delete its row/);
  assert.match(limitProblems(wf(90), row(120))[0], /lower the row/);
  assert.match(limitProblems({ "w.yml": { jobs: {} } }, row(120))[0], /job is gone/);
});

test("the list names a job that exists, once, with a limit above 60", () => {
  assert.equal(new Set(ABOVE_60.map((r) => `${r.file}/${r.job}`)).size, ABOVE_60.length);
  for (const r of ABOVE_60) assert.ok(r.limit > MAX, `${r.file} ${r.job}`);
});
