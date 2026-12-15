// Real gate-run-report.mjs as a process, with a stand-in `gh` that returns recorded-shape GitHub job listings.
// No network. The stand-in only replaces GitHub; the report's own parsing, identity checks and timeline run for real.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const cli = path.join(root, "scripts/ci/gate-run-report.mjs");
const SHA = "84e994ebb06f2b74205ceb55a6f36ceab1cf402c", OTHER = "1dbed8b6920c787984410ac2670c893e9f02971a";
const REPO = "bogusyogi/rightkit";
const at = s => new Date(Date.UTC(2026, 11, 14, 10, 0, s)).toISOString();

function job(id, runner, created, started, completed, steps, conclusion, sha = SHA) {
  return { id, name: "job " + id, status: "completed", conclusion, run_id: 49200285212, run_attempt: 1, head_sha: sha,
    runner_id: runner, created_at: at(created), started_at: at(started), completed_at: at(completed),
    steps: steps.map(([number, name, from, to, result]) => ({ number, name, conclusion: result, started_at: at(from), completed_at: at(to) })) };
}

function fixture(t, listing, { ghExit = 0 } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const bin = path.join(dir, "bin");
  fs.mkdirSync(bin);
  fs.writeFileSync(path.join(dir, "listing.json"), JSON.stringify(listing));
  fs.writeFileSync(path.join(bin, "gh"), `#!${process.execPath}\nconst fs = require("node:fs");\n` +
    `if (${ghExit}) { console.error("gh: HTTP 502"); process.exit(${ghExit}); }\n` +
    `fs.appendFileSync(${JSON.stringify(path.join(dir, "calls.log"))}, process.argv.slice(2).join(" ") + "\\n");\n` +
    `process.stdout.write(fs.readFileSync(${JSON.stringify(path.join(dir, "listing.json"))}, "utf8"));\n`, { mode: 0o755 });
  const env = { PATH: bin + path.delimiter + path.dirname(process.execPath) + path.delimiter + "/usr/bin:/bin", HOME: dir, TMPDIR: dir };
  return (sha, ids, run = "49200285212") => {
    const r = spawnSync(process.execPath, [cli, REPO, run, "1", sha, ...ids.map(String)], { env, encoding: "utf8", timeout: 30000 });
    assert.ifError(r.error);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr, doc: r.stdout ? JSON.parse(r.stdout) : null, calls: fs.existsSync(path.join(dir, "calls.log")) ? fs.readFileSync(path.join(dir, "calls.log"), "utf8") : "" };
  };
}

function listing(jobs) { return { total_count: jobs.length, jobs }; }

test("L212 a failed native run keeps its failing step and no other commit's green run clears or explains it", t => {
  const failedStep = [9, "Exercise the packed entry point with the generated floor", 40, 226, "failure"];
  const windows = job(1001, 7, 0, 30, 230, [[1, "Set up job", 30, 40, "success"], failedStep], "failure");
  const mac = job(1002, 8, 0, 20, 120, [[1, "Set up job", 20, 30, "success"], [2, "Build", 30, 120, "success"]], "success");
  const run = fixture(t, listing([windows, mac]));
  // The failure as it was: found, the step and its whole duration named, exit 1.
  const failed = run(SHA, [1001]);
  assert.equal(failed.status, 1, failed.stderr);
  const [w] = failed.doc.jobs;
  assert.equal(w.verdict, "failed");
  const bad = w.steps.filter(s => s.conclusion === "failure");
  assert.deepEqual(bad.map(s => [s.step, s.name, s.ms]), [[9, failedStep[1], 186000]]);
  // Asked with a green job beside it, the report still fails: a green job does not clear the failed one.
  const both = run(SHA, [1001, 1002]);
  assert.equal(both.status, 1);
  assert.deepEqual(both.doc.jobs.map(j => j.verdict), ["failed", "passed"]);
  // Negative controls: another commit's attempt (green) cannot be presented as this run; each is a refusal, with no report.
  const green = fixture(t, listing([job(2001, 9, 0, 20, 120, [[1, "Build", 20, 120, "success"]], "success", OTHER)]));
  const mismatch = green(SHA, [2001]);
  assert.equal(mismatch.status, 2);
  assert.equal(mismatch.stdout, "");
  assert.match(mismatch.stderr, /run identity mismatch/);
  assert.equal(green(OTHER, [2001]).status, 0, "the green run on its own commit is green");
  const foreign = run(SHA, [2001]);
  assert.equal(foreign.status, 2);
  assert.match(foreign.stderr, /job not in this attempt: 2001/);
  assert.equal(foreign.stdout, "");
  // Missing or open evidence is not a pass.
  const open = fixture(t, listing([{ ...windows, status: "in_progress" }]))(SHA, [1001]);
  assert.equal(open.status, 2);
  assert.match(open.stderr, /attempt still open/);
  const down = fixture(t, listing([windows]), { ghExit: 1 })(SHA, [1001]);
  assert.equal(down.status, 2);
  assert.match(down.stderr, /cannot read GitHub job evidence/);
  assert.equal(down.stdout, "");
  // The same request answers the same.
  assert.deepEqual(run(SHA, [1001]).doc, failed.doc);
});

test("L197 L87 simultaneous jobs are counted by interval union and the time no step covers is disclosed", t => {
  // Windows steps 10-100 s, Mac steps 60-150 s: they overlap 60-100. Nothing runs 150-200 or 0-10.
  const windows = job(1, 7, 0, 10, 100, [[1, "win build", 10, 100, "success"]], "success");
  const mac = job(2, 8, 0, 60, 150, [[1, "mac build", 60, 150, "success"]], "success");
  const tail = job(3, 9, 0, 150, 200, [], "success");
  const run = fixture(t, listing([windows, mac, tail]));
  const both = run(SHA, [1, 2]);
  assert.equal(both.status, 0, both.stderr);
  const one = run(SHA, [2]);
  const { timeline } = both.doc;
  // Independent oracle: whole seconds that at least one step covers.
  const covered = jobs => new Set(jobs.flatMap(j => { const out = []; for (const [, , from, to] of j.steps.map(s => [0, 0, s.start / 1000, s.end / 1000])) for (let s = from; s < to; s++) out.push(s); return out; }));
  const union = covered(both.doc.jobs).size * 1000;
  const naive = both.doc.jobs.flatMap(j => j.steps).reduce((sum, s) => sum + s.ms, 0);
  assert.ok(naive > union, "the control must overlap, or it does not test the union");
  assert.equal(timeline.measuredMs, union);
  assert.equal(timeline.measuredMs, 140000);
  assert.equal(timeline.end - timeline.start, timeline.measuredMs + timeline.unattributedMs);
  assert.equal(timeline.unattributedMs, 60000, "the time no recorded step covers is stated as unknown");
  // Withholding Windows exposes exactly its uncovered part (10-60): comparison uses the same window.
  assert.equal(one.doc.timeline.start, timeline.start);
  assert.equal(one.doc.timeline.end, timeline.end);
  assert.equal(one.doc.timeline.unattributedMs - timeline.unattributedMs, 50000);
  // The report only diagnoses: no workflow or release code runs it.
  const users = [];
  for (const dir of [".github/workflows", "packages/release", "scripts/ci"]) {
    const base = path.join(root, dir);
    if (!fs.existsSync(base)) continue;
    for (const name of fs.readdirSync(base)) {
      const file = path.join(base, name);
      if (fs.statSync(file).isFile() && !name.endsWith(".test.mjs") && name !== "gate-run-report.mjs" && /gate-run-report/.test(fs.readFileSync(file, "utf8"))) users.push(path.relative(root, file));
    }
  }
  assert.deepEqual(users, [], "a diagnostic comparison must stay off the mandatory path");
  // Defect control: a step outside the run window is refused, never added to the work.
  const broken = fixture(t, listing([job(1, 7, 0, 10, 100, [[1, "late", 10, 500, "success"]], "success"), tail]))(SHA, [1]);
  assert.equal(broken.status, 2);
  assert.match(broken.stderr, /step outside run window/);
});

test("L55 a helper's write into the selected snapshot is reported against that snapshot and its commit, and a write elsewhere is not", async t => {
  const { syncSnapshot, verifySnapshot } = await import("../../../packages/release/snapshot.mjs");
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const checkout = path.join(dir, "app");
  fs.mkdirSync(checkout);
  const env = { PATH: process.env.PATH, HOME: dir, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: os.devNull };
  const git = (...args) => spawnSync("git", args, { cwd: checkout, env, encoding: "utf8" });
  assert.equal(git("init", "-q").status, 0);
  fs.writeFileSync(path.join(checkout, "app.json"), '{"app":"x"}\n');
  assert.equal(git("add", ".").status, 0);
  assert.equal(git("-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qm", "input").status, 0);
  const spec = { checkout, root: path.join(dir, "snapshots"), managedRoot: null };
  const snapshot = syncSnapshot(spec);
  const outside = path.join(dir, "unrelated.json");
  fs.writeFileSync(outside, "{}\n");
  // A real helper process, as a separate program, appends to a file.
  const helper = file => {
    const r = spawnSync(process.execPath, ["-e", 'require("node:fs").appendFileSync(process.argv[1], "writer=" + process.pid)', file], { env, encoding: "utf8" });
    assert.equal(r.status, 0, r.stderr);
  };
  helper(outside);
  assert.equal(verifySnapshot(spec).tree, snapshot.tree, "a write outside the snapshot is not a snapshot failure");
  helper(path.join(snapshot.path, "app.json"));
  assert.throws(() => verifySnapshot(spec), e => e.code === "mismatch" && e.message.includes(snapshot.path) && e.message.includes(snapshot.commit) && e.message.includes(snapshot.tree));
  assert.equal(fs.readFileSync(path.join(checkout, "app.json"), "utf8"), '{"app":"x"}\n', "the source checkout was not touched");
});
