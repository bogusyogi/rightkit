// The door to the RustRight gate (CROSS-REPO.md R1-R3). `rightkit-gate --to <stage>` offers the three
// canonical commands: `--to check` (Class A), `--to compile` (Class A + local compile + tests), and
// `--to ci` (Class A + local compile + tests + workflow_dispatch CI). Packaging is reached through
// `right-release` (E2), never a fourth door command. It never falls back to the legacy JS gate, never
// retries, and never passes `--nonce` (R2).
//
// Hosted CI (GITHUB_ACTIONS=true) has no resident service, so the door asks `gate ci`, which runs the same
// pipeline in one process. Elsewhere it asks the running service with `gate run`, and waits for every job it
// queued with `gate wait`.
//
// `--to ci` (bogusyogi/rightkit#2245): the gate answers `pass` as soon as GitHub has accepted the workflow
// start, with the start in `dispatch`. That is a started run, not a green one. The door finds that run by the
// gate's `run_id`, which the workflow puts in its run name, and waits for its conclusion. The whole command has
// one budget (DOOR_BUDGET_S). Nothing is retried or cancelled; asking again for the same commit reads the same run.

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

// R1: the three canonical door stages mapped onto the Go gate's `--to` targets.
export const GO_STAGES = Object.freeze({ check: "check", compile: "build", ci: "ci" });

// R3: every door stage goes to the RustRight Go gate; legacy-main.mjs is retired for door commands.
export const SWITCHED_STAGES = Object.freeze(["check", "compile", "ci"]);
// orthic#36 proposal 77: `--to compile --unit cargo:<name>` asks for that crate's workspace, `crate-<name>`.
// Only this mapping is kept; a compile that names no crate goes to the Go gate whole, never to the old gate.
export const UNIT_SWITCHED_STAGES = Object.freeze(["compile"]);
// How long the door waits for queued jobs: Class A runs before them, and the two together stay under G16's
// 60-minute cap with room to report why the door stopped.
export const WAIT_TIMEOUT_S = 50 * 60;
export const UNIT_WAIT_S = WAIT_TIMEOUT_S;
// `--to ci`: one budget for the whole command (the gate's answer, then the CI run's conclusion), under G16's cap.
export const DOOR_BUDGET_S = 55 * 60;
// A started run is listed by GitHub within seconds; a run not listed in this long cannot be told apart.
export const CI_FIND_S = 3 * 60;
export const CI_POLL_S = 20;
// This many reads of the run in a row may fail (GitHub down, gh not signed in) before the door stops.
export const CI_READ_FAILURES = 3;

const REFUSED_FLAGS = Object.freeze({
  "--no-broker": "the RustRight gate has no broker exception: every build goes through it",
  "--all-units-exception": "the RustRight gate checks the whole repository; there is nothing to except",
  "--worktree": "the gate builds a commit, never a working folder",
});
const REUSE_FLAGS = Object.freeze(["--unit", "--changed", "--base", "--units-file", "--receipt-dir", "--platform", "--nonce"]);

export function locateGate({ env = process.env, platform = process.platform, exists = fs.existsSync } = {}) {
  if (env.RK_GATE) return exists(env.RK_GATE) ? env.RK_GATE : null;
  const names = platform === "win32" ? ["gate.exe"] : ["gate"];
  for (const dir of String(env.PATH ?? env.Path ?? "").split(path.delimiter).filter(Boolean)) {
    for (const name of names) { const candidate = path.join(dir, name); if (exists(candidate)) return candidate; }
  }
  return null;
}

const value = (argv, flag) => {
  const eq = argv.find((a) => a.startsWith(`${flag}=`));
  if (eq) return eq.slice(flag.length + 1);
  const i = argv.indexOf(flag);
  return i >= 0 ? argv[i + 1] : undefined;
};

export function crateUnit(argv) {
  const unit = value(argv, "--unit");
  const m = /^cargo:([A-Za-z0-9_-]+)$/.exec(String(unit ?? ""));
  return m ? m[1] : null;
}

export function wantsGoGate(argv) {
  const to = value(argv, "--to");
  return SWITCHED_STAGES.includes(to) ? to : null;
}

function parseJson(text) {
  const body = String(text ?? "").trim();
  if (!body) return null;
  try { return JSON.parse(body); } catch { /* fall through */ }
  const last = body.split(/\r?\n/).reverse().find((l) => l.trim().startsWith("{"));
  try { return last ? JSON.parse(last) : null; } catch { return null; }
}

function failingChecks(reply) {
  const checks = Array.isArray(reply?.class_a?.checks) ? reply.class_a.checks : [];
  return checks.filter((c) => c && (c.status === "fail" || c.status === "not-run"));
}

const sleepSync = (ms) => { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); };

export function runGoDoor(argv, { cwd = process.cwd(), env = process.env, platform = process.platform, spawn = spawnSync, out = (l) => console.log(l), err = (l) => console.error(l), exists = fs.existsSync, now = Date.now, sleep = sleepSync } = {}) {
  const startedAt = now();
  const stage = wantsGoGate(argv);
  if (!stage) {
    const requested = value(argv, "--to");
    err(`rightkit-gate: unsupported stage${requested ? ` --to ${requested}` : ""}; use --to check, --to compile, or --to ci (packaging runs via right-release)`);
    return 2;
  }
  for (const [flag, why] of Object.entries(REFUSED_FLAGS)) if (argv.includes(flag)) { err(`rightkit-gate: ${flag} is refused: ${why}`); return 2; }
  const unit = UNIT_SWITCHED_STAGES.includes(stage) && value(argv, "--workspace") === undefined ? crateUnit(argv) : null;
  const workspace = value(argv, "--workspace") ?? (unit ? `crate-${unit}` : undefined);
  if (unit) out(`rightkit-gate: --unit cargo:${unit} asks for the workspace crate-${unit}`);
  const reused = REUSE_FLAGS.filter((f) => !(unit && f === "--unit") && (argv.includes(f) || argv.some((a) => a.startsWith(`${f}=`))));
  if (reused.length) out(`rightkit-gate: ${reused.join(", ")} ignored/accepted: the Go gate checks the whole commit and reuses every step whose inputs did not change`);
  const gate = locateGate({ env, platform, exists });
  if (!gate) { err("rightkit-gate: the RustRight gate is not installed on this host (set RK_GATE, or put gate on PATH: RustRight qualification-gate/INSTALL.md); nothing ran, and the old gate is not used in its place"); return 2; }
  const repo = path.resolve(value(argv, "--repo") ?? cwd);
  const commit = value(argv, "--commit") ?? "HEAD";
  const hosted = env.GITHUB_ACTIONS === "true";
  if (hosted && !env.GATE_HOME) { err("rightkit-gate: hosted CI runs `gate ci`, which needs GATE_HOME set to this run's own folder; nothing ran"); return 2; }
  // R2: never pass --nonce to the Go gate.
  const args = [hosted ? "ci" : "run", repo, "--to", GO_STAGES[stage], "--commit", commit, "--json"];
  if (workspace) args.push("--workspace", workspace);
  // `--to ci`: the service waits for its own jobs before it starts CI, so it is given the door's budget and not
  // its default of ten minutes; when the time runs out it stops waiting and the jobs go on. Not on hosted CI:
  // there `gate ci` ends its jobs at its timeout, and the door ends nothing.
  if (stage === "ci" && !hosted) args.push("--timeout", String(DOOR_BUDGET_S));
  const r = spawn(gate, args, { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (r.error) { err(`rightkit-gate: the RustRight gate could not be started (${r.error.code ?? r.error.message}); nothing ran`); return 2; }
  if (r.stderr) process.stderr.write(r.stderr);
  const reply = parseJson(r.stdout);
  if (r.status === 3) { err("rightkit-gate: the RustRight gate service is not running on this host; start it with `gate serve` and `gate broker` (INSTALL.md)"); return 2; }
  if (r.status === 4) { err(`rightkit-gate: the RustRight gate gave no answer in time${reply?.request ? ` (request ${reply.request}; \`gate status ${reply.request}\` gives its answer)` : ""}; not asked again`); return 2; }
  // `gate ci --to ci` (hosted) leaves `status` at "queued" when it ran jobs and gives its one answer in `final`.
  const status = stage === "ci" ? (reply?.final ?? reply?.status) : (reply?.status ?? reply?.final);
  if (stage === "ci") {
    // #2245: the gate's pass means Class A and the local jobs passed and CI was started. The run decides the rest.
    const notPass = (why) => { err(`rightkit-gate: --to ci: ${why}; this is not a pass`); return 2; };
    const d = reply?.dispatch;
    if (d && typeof d === "object" && d.status !== "dispatched") return notPass(`CI was not started (${d.status ?? "no status"}${d.reason ? `: ${d.reason}` : ""})`);
    if (status === "refused") return notPass(`the gate refused${reply?.error ? `: ${reply.error}` : ""}`);
    if (status === "dispatched") return notPass("the gate said only that CI was started, with no pass and no start record");
    if (status === "queued") return notPass("the gate queued jobs and started no CI (a gate that waits for its jobs before CI is needed); the job(s) keep running");
    if (status === "pass" && r.status === 0) return waitForCiRun(reply, { commit, repo, env, spawn, out, err, now, sleep, deadline: startedAt + DOOR_BUDGET_S * 1000 });
  } else if (status === "pass" && r.status === 0) {
    out(`rightkit-gate: --to ${stage}: pass (RustRight gate, ${GO_STAGES[stage]})`);
    return 0;
  }
  if (status === "class-a-failed" || status === "fail" || r.status === 1) {
    const failed = failingChecks(reply);
    err(`rightkit-gate: --to ${stage}: the code failed${failed.length ? `: ${failed.map((c) => `${c.id ?? c.name}${c.log ? ` (log ${c.log})` : ""}`).join(", ")}` : ""}`);
    return 1;
  }
  // R3: wait on every queued job for whole-repository requests (compile or ci) on a service host.
  if (status === "queued" && stage !== "check" && !hosted) {
    return waitForJobs(gate, reply, { stage, workspace, repo, env, spawn, out, err });
  }
  if (status === "queued") { err(`rightkit-gate: --to ${stage} queued a job${stage === "check" ? "; a check queues nothing" : " the door cannot wait for here"}, so this is refused rather than read as a pass`); return 2; }
  const problems = Array.isArray(reply?.problems) ? reply.problems : [];
  err(`rightkit-gate: --to ${stage}: ${status ?? `the gate exited ${r.status}`}${problems.length ? `: ${problems.join("; ")}` : reply?.reason ? `: ${reply.reason}` : ""}`);
  return 2;
}

// On a host with the running service: `gate run` answers once Class A passed and jobs are queued;
// the door waits for every queued job and reads the gate's own verdict. Nothing is retried or cancelled.
function waitForJobs(gate, reply, { stage, workspace, repo, env, spawn, out, err }) {
  const jobs = (Array.isArray(reply?.jobs) ? reply.jobs : []).map((j) => j?.job).filter((j) => typeof j === "string" && j);
  const label = `--to ${stage}${workspace ? ` --workspace ${workspace}` : ""}`;
  if (!jobs.length) { err(`rightkit-gate: ${label}: the gate said queued but named no job; refused rather than read as a pass`); return 2; }
  out(`rightkit-gate: ${label}: waiting for job(s) ${jobs.join(" ")} (gate wait, ${WAIT_TIMEOUT_S / 60} min at most)`);
  const w = spawn(gate, ["wait", ...jobs, "--timeout", String(WAIT_TIMEOUT_S)], { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (w.error) { err(`rightkit-gate: gate wait could not be started (${w.error.code ?? w.error.message}); the job(s) keep running: ${jobs.join(" ")}`); return 2; }
  if (w.stdout) out(String(w.stdout).trimEnd());
  if (w.stderr) process.stderr.write(w.stderr);
  if (w.status === 0) { out(`rightkit-gate: ${label}: pass (RustRight gate)`); return 0; }
  if (w.status === 1) { err(`rightkit-gate: ${label}: the code failed (gate status <job> names the step)`); return 1; }
  if (w.status === 4) { err(`rightkit-gate: ${label}: not done in ${WAIT_TIMEOUT_S / 60} min; the job(s) were not cancelled: ${jobs.join(" ")}`); return 2; }
  err(`rightkit-gate: ${label}: gate wait exited ${w.status}`);
  return 2;
}

const SHA = /^[0-9a-f]{40}$/;
const GITHUB_SLUG = /github\.com[:/]+([A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+?)(?:\.git)?\/?$/;
const WORKFLOW_FILE = /^[A-Za-z0-9._-]+\.ya?ml$/;
const RUN_ID = /^[A-Za-z0-9._-]+$/;
const RUN_ID_CHAR = /[A-Za-z0-9._-]/;

// True when a run name carries the gate's run id as a whole token: no character an id can contain touches it
// on either side. RightKit's ci.yml names its runs `... <id>` and the app templates `... (request <id>)`
// (bogusyogi/rightkit#2259); an id that only starts or ends with this one is another request's.
export function runNameCarries(title, runId) {
  const id = String(runId ?? "");
  if (!RUN_ID.test(id)) return false;
  const text = String(title ?? "");
  for (let at = text.indexOf(id); at >= 0; at = text.indexOf(id, at + 1)) {
    const before = text[at - 1];
    const after = text[at + id.length];
    if (!(before !== undefined && RUN_ID_CHAR.test(before)) && !(after !== undefined && RUN_ID_CHAR.test(after))) return true;
  }
  return false;
}

// `--to ci` after the gate's pass: find the run the gate started and wait for its conclusion.
// 0: the run concluded success. 1: it concluded failure. 2: anything else, with the reason. Nothing is cancelled.
function waitForCiRun(reply, { commit, repo, env, spawn, out, err, now, sleep, deadline }) {
  const refuse = (why) => { err(`rightkit-gate: --to ci: ${why}; this is not a pass`); return 2; };
  const d = reply?.dispatch;
  if (!d || typeof d !== "object") return refuse("the gate passed but named no CI run it started");
  const { run_id: runId, commit: sha, workflow } = d;
  if (typeof runId !== "string" || !RUN_ID.test(runId)) return refuse("the gate's start record names no run id");
  if (typeof sha !== "string" || !SHA.test(sha)) return refuse("the gate's start record names no commit");
  if (typeof workflow !== "string" || !WORKFLOW_FILE.test(workflow)) return refuse("the gate's start record names no workflow file");
  if (typeof reply.commit === "string" && reply.commit !== sha) return refuse(`CI was started for ${sha}, but the gate passed ${reply.commit}`);
  if (SHA.test(commit) && commit !== sha) return refuse(`CI was started for ${sha}, not the commit asked for (${commit})`);
  const opts = { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 26, windowsHide: true };
  const origin = spawn("git", ["-C", repo, "remote", "get-url", "origin"], opts);
  const slug = GITHUB_SLUG.exec(String(origin?.stdout ?? "").trim())?.[1];
  if (!slug) return refuse("this repository's origin is not on GitHub, so the run cannot be read");
  const label = `CI run for request ${runId} (${workflow} on ${slug})`;
  const left = () => Math.max(0, Math.round((deadline - now()) / 1000));
  if (left() === 0) return refuse(`no time is left of the ${DOOR_BUDGET_S / 60} min budget to wait for the ${label}; it was not cancelled, and asking again reads the same run`);
  out(`rightkit-gate: --to ci: the gate passed and started CI${d.reused ? " earlier" : ""}; waiting for the ${label}, ${Math.ceil(left() / 60)} min at most`);
  const findBy = now() + CI_FIND_S * 1000;
  const query = `repos/${slug}/actions/workflows/${workflow}/runs?event=workflow_dispatch&head_sha=${sha}&per_page=100`;
  let failures = 0;
  let seen = null;
  for (;;) {
    const g = spawn("gh", ["api", query], opts);
    let runs = null;
    if (!g?.error && g?.status === 0) { try { runs = JSON.parse(g.stdout).workflow_runs; } catch { /* a failed read */ } }
    if (!Array.isArray(runs)) {
      failures += 1;
      if (failures >= CI_READ_FAILURES) return refuse(`the ${label} could not be read ${failures} times in a row (${g?.error?.code ?? `gh exited ${g?.status}`}${g?.stderr ? `: ${String(g.stderr).trim().split(/\r?\n/).pop()}` : ""}); it was not cancelled`);
    } else {
      failures = 0;
      // The run name carries the gate's run id as a whole token (`run-name: ... ${{ inputs.request_id }}`); the
      // API gives the run name as display_title.
      const mine = runs.filter((run) => runNameCarries(run?.display_title, runId));
      if (mine.length > 1) return refuse(`${mine.length} runs carry the request id ${runId} (${mine.map((run) => run.id).join(", ")}), so the gate's run cannot be told apart`);
      if (mine.length === 1) {
        const run = mine[0];
        if (run.head_sha !== sha) return refuse(`run ${run.id} carries the request id but is on ${run.head_sha}, not ${sha}`);
        // The gate starts a run once. A later attempt was started on GitHub, outside the gate (GC-T25).
        if (run.run_attempt !== 1) return refuse(`${run.html_url ?? `run ${run.id}`} is attempt ${run.run_attempt ?? "unknown"}: it was run again outside the gate, which started only the first attempt`);
        seen = run;
        if (run.status === "completed") {
          const where = run.html_url ?? `run ${run.id}`;
          if (run.conclusion === "success") { out(`rightkit-gate: --to ci: pass (RustRight gate, then CI ${where} concluded success)`); return 0; }
          if (run.conclusion === "failure") { err(`rightkit-gate: --to ci: CI failed: ${where}`); return 1; }
          return refuse(`CI ${where} concluded ${run.conclusion ?? "with no conclusion"}`);
        }
      } else if (!seen && now() >= findBy) {
        return refuse(`no ${workflow} run on ${sha} carries the request id ${runId} after ${CI_FIND_S / 60} min; the workflow must put inputs.request_id in its run-name, or the run cannot be told apart`);
      }
    }
    if (left() === 0) return refuse(`the ${label} was not done inside the ${DOOR_BUDGET_S / 60} min budget${seen ? ` (${seen.html_url ?? `run ${seen.id}`}, ${seen.status})` : ""}; it was not cancelled, and asking again reads the same run`);
    sleep(Math.min(CI_POLL_S, left()) * 1000);
  }
}
