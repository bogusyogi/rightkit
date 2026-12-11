// The door to the RustRight gate (CROSS-REPO.md R1-R3, OWNER-DECISIONS.md G17). `rightkit-gate --to <stage>`
// offers strictly three canonical commands: `--to check` (Class A), `--to compile` (Class A + local compile +
// tests), and `--to ci` (Class A + local compile + tests + workflow_dispatch CI). Packaging is reached through
// `right-release` (E2), never a fourth door command. Every door command goes to the Go gate; no stage routes to
// the legacy JS gate, the door never retries, and never passes `--nonce` (R2). Each `--workspace` id is passed
// through unchanged, as the app's gate.json names it.
//
// Hosted CI (GITHUB_ACTIONS=true) has no resident service, so the door asks `gate ci`, which runs the same
// pipeline in one process. Elsewhere it asks the running service with `gate run`, and waits for every job it
// queued with `gate wait`.

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

// R1 / G17: strictly the three canonical door stages mapped onto the Go gate's `--to` targets.
export const GO_STAGES = Object.freeze({ check: "check", compile: "build", ci: "ci" });

// R3 / G17: every door stage goes to the RustRight Go gate; no stage routes to the legacy JS gate.
export const SWITCHED_STAGES = Object.freeze(["check", "compile", "ci"]);
// How long the door waits for queued jobs: under G16's 60-minute cap, with room to report why it stopped.
export const WAIT_TIMEOUT_S = 55 * 60;

const REFUSED_FLAGS = Object.freeze({
  "--no-broker": "the RustRight gate has no broker exception: every build goes through it",
  "--all-units-exception": "the RustRight gate checks the whole repository; there is nothing to except",
  "--worktree": "the gate builds a commit, never a working folder",
  "--unit": "per-crate --unit is retired (pass --workspace <id> from gate.json instead so a one-crate request never silently becomes a full-repo build)",
  "--units-file": "per-unit --units-file is retired (pass --workspace <id> from gate.json instead so a unit-scoped request never silently becomes a full-repo build)",
});
const REUSE_FLAGS = Object.freeze(["--changed", "--base", "--receipt-dir", "--platform", "--nonce"]);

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

// Every `--workspace <id>` or `--workspace=<id>`, in order, unchanged.
// Refuses missing, empty, or flag-shaped values so a malformed `--workspace` never widens to a full-repo build.
function parseWorkspaces(argv) {
  const found = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--workspace") {
      const next = argv[i + 1];
      if (!next || next.startsWith("-")) {
        return { error: "rightkit-gate: --workspace requires a non-empty workspace id from gate.json" };
      }
      found.push(next);
      i++;
    } else if (arg.startsWith("--workspace=")) {
      const val = arg.slice("--workspace=".length);
      if (!val || val.startsWith("-")) {
        return { error: "rightkit-gate: --workspace requires a non-empty workspace id from gate.json" };
      }
      found.push(val);
    }
  }
  return { workspaces: found };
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

export function runGoDoor(argv, { cwd = process.cwd(), env = process.env, platform = process.platform, spawn = spawnSync, out = (l) => console.log(l), err = (l) => console.error(l), exists = fs.existsSync } = {}) {
  const stage = wantsGoGate(argv);
  if (!stage) {
    const requested = value(argv, "--to");
    err(`rightkit-gate: unsupported stage${requested ? ` --to ${requested}` : ""}; use --to check, --to compile, or --to ci (packaging runs via right-release)`);
    return 2;
  }
  for (const [flag, why] of Object.entries(REFUSED_FLAGS)) {
    if (argv.includes(flag) || argv.some((a) => a.startsWith(`${flag}=`))) {
      err(`rightkit-gate: ${flag} is refused: ${why}`);
      return 2;
    }
  }
  const parsedWs = parseWorkspaces(argv);
  if (parsedWs.error) { err(parsedWs.error); return 2; }
  const workspaces = parsedWs.workspaces;
  const reused = REUSE_FLAGS.filter((f) => argv.includes(f) || argv.some((a) => a.startsWith(`${f}=`)));
  if (reused.length) out(`rightkit-gate: ${reused.join(", ")} ignored/accepted: the Go gate checks the whole commit and reuses every step whose inputs did not change`);
  const gate = locateGate({ env, platform, exists });
  if (!gate) { err("rightkit-gate: the RustRight gate is not installed on this host (set RK_GATE, or put gate on PATH: RustRight qualification-gate/INSTALL.md); nothing ran, and the old gate is not used in its place"); return 2; }
  const repo = path.resolve(value(argv, "--repo") ?? cwd);
  const commit = value(argv, "--commit") ?? "HEAD";
  const hosted = env.GITHUB_ACTIONS === "true";
  if (hosted && !env.GATE_HOME) { err("rightkit-gate: hosted CI runs `gate ci`, which needs GATE_HOME set to this run's own folder; nothing ran"); return 2; }
  // R2: never pass --nonce to the Go gate.
  const args = [hosted ? "ci" : "run", repo, "--to", GO_STAGES[stage], "--commit", commit, "--json"];
  for (const id of workspaces) args.push("--workspace", id);
  const r = spawn(gate, args, { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (r.error) { err(`rightkit-gate: the RustRight gate could not be started (${r.error.code ?? r.error.message}); nothing ran`); return 2; }
  if (r.stderr) process.stderr.write(r.stderr);
  const reply = parseJson(r.stdout);
  if (r.status === 3) { err("rightkit-gate: the RustRight gate service is not running on this host; start it with `gate serve` and `gate broker` (INSTALL.md)"); return 2; }
  if (r.status === 4) { err(`rightkit-gate: the RustRight gate gave no answer in time${reply?.request ? ` (request ${reply.request}; \`gate status ${reply.request}\` gives its answer)` : ""}; not asked again`); return 2; }
  const status = reply?.status ?? reply?.final;
  const dispatch = reply?.dispatch && typeof reply.dispatch === "object" ? reply.dispatch : null;
  // #2245: RustRight's real `gate run --to ci` / `gate ci --to ci` reply sets top-level `status: "pass"`
  // alongside `dispatch: { status: "dispatched", run_id, workflow, ... }` (service.go:118, cli.go:626).
  // A dispatched workflow has only started, NOT passed — never report it as exit 0 pass.
  if (dispatch) {
    const dStatus = dispatch.status;
    const wf = dispatch.workflow ? ` ${dispatch.workflow}` : "";
    const runId = dispatch.run_id ? ` (run_id ${dispatch.run_id})` : "";
    const reason = dispatch.reason ? `: ${dispatch.reason}` : "";
    if (dStatus === "dispatched") {
      err(`rightkit-gate: --to ${stage}: CI workflow${wf} dispatched${runId} (not yet passed); wait for the GitHub Actions run to finish green`);
      return 2;
    }
    if (dStatus === "fail") {
      err(`rightkit-gate: --to ${stage}: CI dispatch${wf} failed${reason}`);
      return 1;
    }
    err(`rightkit-gate: --to ${stage}: CI dispatch${wf} ${dStatus ?? "did not complete"}${reason}`);
    return 2;
  }
  if (status === "dispatched") {
    err(`rightkit-gate: --to ${stage}: CI workflow dispatched (not yet passed); wait for the GitHub Actions run to finish green`);
    return 2;
  }
  if (stage === "ci" && status === "pass") {
    err("rightkit-gate: --to ci: gate returned pass without a completed CI verdict; refusing to report exit 0 pass");
    return 2;
  }
  if (status === "pass" && r.status === 0) {
    out(`rightkit-gate: --to ${stage}: pass (RustRight gate, ${GO_STAGES[stage]})`);
    return 0;
  }
  if (status === "class-a-failed" || status === "fail" || r.status === 1) {
    const failed = failingChecks(reply);
    err(`rightkit-gate: --to ${stage}: the code failed${failed.length ? `: ${failed.map((c) => `${c.id ?? c.name}${c.log ? ` (log ${c.log})` : ""}`).join(", ")}` : ""}`);
    return 1;
  }
  // R3: wait on every queued job for local compile requests on a service host.
  // Never wait-and-return-0 for `--to ci`: `gate wait` only waits for local compile jobs, never GitHub Actions (#2245).
  if (status === "queued" && stage === "compile" && !hosted) {
    return waitForJobs(gate, reply, { stage, workspaces, repo, env, spawn, out, err });
  }
  if (status === "queued") { err(`rightkit-gate: --to ${stage} queued a job${stage === "check" ? "; a check queues nothing" : stage === "ci" ? "; --to ci never reports exit 0 from queued local jobs without a completed CI verdict" : " the door cannot wait for here"}, so this is refused rather than read as a pass`); return 2; }
  const problems = Array.isArray(reply?.problems) ? reply.problems : [];
  err(`rightkit-gate: --to ${stage}: ${status ?? `the gate exited ${r.status}`}${problems.length ? `: ${problems.join("; ")}` : reply?.reason ? `: ${reply.reason}` : ""}`);
  return 2;
}

// On a host with the running service: `gate run` answers once Class A passed and jobs are queued;
// the door waits for every queued job and reads the gate's own verdict. Nothing is retried or cancelled.
function waitForJobs(gate, reply, { stage, workspaces, repo, env, spawn, out, err }) {
  const jobs = (Array.isArray(reply?.jobs) ? reply.jobs : []).map((j) => j?.job).filter((j) => typeof j === "string" && j);
  const label = `--to ${stage}${workspaces.map((id) => ` --workspace ${id}`).join("")}`;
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
