// The door to the RustRight gate (R2.2, 02-TRUST-AND-CONTRACTS.md section 2.3; cut steps 3 to 6 in
// 05-ORDER-OF-WORK.md). `rightkit-gate --to <stage>` asks the gate on this host for the commit and maps its
// answer to the exit codes apps and workflows know: 0 pass, 1 the code failed, 2 anything else. It never
// falls back to the old gate, never retries, and never lets the gate's 3 (service down) or 4 (timed out)
// through. It installs no step list and signs nothing: the owner's step list is the gate's
// (<GATE_HOME>/owner/<repository>.json, written with `right-release steps`).
//
// Hosted CI (GITHUB_ACTIONS=true) has no resident service, so the door asks `gate ci`, which runs the same
// pipeline in one process. Elsewhere it asks the running service with `gate run`, and waits for every job it
// queued with `gate wait`.

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";

// R2.2 maps the door's stages onto the gate's: check is Class A only; compile runs Class B and the build, and
// the gate runs tests after any stage past check; package is the gate's package stage.
export const GO_STAGES = Object.freeze({ check: "check", compile: "build", package: "package" });

// The stages the door sends to the RustRight gate. A stage not listed here still runs through the old gate:
// each cut step adds one, and its revert removes it again.
export const SWITCHED_STAGES = Object.freeze(["check"]);
// Stages the door sends to the RustRight gate when the call names one crate (`--unit cargo:<name>`): the gate builds
// and tests that crate's own workspace, `crate-<name>` in the step list (orthic#36 proposal 77). A unit-less
// `--to compile` (the apps' CI door, the Mac and Dell receipt route) stays on the old gate until its own cut step.
export const UNIT_SWITCHED_STAGES = Object.freeze(["compile"]);
// How long the door waits for the jobs a unit compile queued: under G16's hour, with room to post why it stopped.
export const UNIT_WAIT_S = 50 * 60;

const REFUSED_FLAGS = Object.freeze({
  "--no-broker": "the RustRight gate has no broker exception: every build goes through it",
  "--all-units-exception": "the RustRight gate checks the whole repository; there is nothing to except",
  "--worktree": "the gate builds a commit, never a working folder",
});
const REUSE_FLAGS = Object.freeze(["--unit", "--changed", "--base", "--units-file", "--receipt-dir", "--platform"]);

export function locateGate({ env = process.env, platform = process.platform, exists = fs.existsSync } = {}) {
  if (env.RK_GATE) return exists(env.RK_GATE) ? env.RK_GATE : null;
  const names = platform === "win32" ? ["gate.exe"] : ["gate"];
  for (const dir of String(env.PATH ?? env.Path ?? "").split(path.delimiter).filter(Boolean)) {
    for (const name of names) { const candidate = path.join(dir, name); if (exists(candidate)) return candidate; }
  }
  return null;
}

const value = (argv, flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };

export function crateUnit(argv) {
  const unit = value(argv, "--unit") ?? argv.find((a) => a.startsWith("--unit="))?.slice(7);
  const m = /^cargo:([A-Za-z0-9_-]+)$/.exec(String(unit ?? ""));
  return m ? m[1] : null;
}

export function wantsGoGate(argv) {
  const to = value(argv, "--to") ?? argv.find((a) => a.startsWith("--to="))?.slice(5);
  if (SWITCHED_STAGES.includes(to)) return to;
  return UNIT_SWITCHED_STAGES.includes(to) && crateUnit(argv) ? to : null;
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
  if (!stage) { err("rightkit-gate: the RustRight door was asked for a stage it does not serve"); return 2; }
  for (const [flag, why] of Object.entries(REFUSED_FLAGS)) if (argv.includes(flag)) { err(`rightkit-gate: ${flag} is refused: ${why}`); return 2; }
  const crate = UNIT_SWITCHED_STAGES.includes(stage) ? crateUnit(argv) : null;
  const reused = REUSE_FLAGS.filter((f) => argv.includes(f) && !(crate && f === "--unit"));
  if (reused.length) out(`rightkit-gate: ${reused.join(", ")} accepted: the gate checks the whole commit and reuses every check whose inputs did not change`);
  const gate = locateGate({ env, platform, exists });
  if (!gate) { err("rightkit-gate: the RustRight gate is not installed on this host (set RK_GATE, or put gate on PATH: RustRight qualification-gate/INSTALL.md); nothing ran, and the old gate is not used in its place"); return 2; }
  const repo = path.resolve(value(argv, "--repo") ?? cwd);
  const commit = value(argv, "--commit") ?? "HEAD";
  const hosted = env.GITHUB_ACTIONS === "true";
  if (hosted && !env.GATE_HOME) { err("rightkit-gate: hosted CI runs `gate ci`, which needs GATE_HOME set to this run's own folder; nothing ran"); return 2; }
  const args = [hosted ? "ci" : "run", repo, "--to", GO_STAGES[stage], "--commit", commit, "--json"];
  if (crate) args.push("--workspace", `crate-${crate}`);
  const nonce = value(argv, "--nonce");
  if (nonce) args.push("--nonce", nonce);
  const r = spawn(gate, args, { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (r.error) { err(`rightkit-gate: the RustRight gate could not be started (${r.error.code ?? r.error.message}); nothing ran`); return 2; }
  if (r.stderr) process.stderr.write(r.stderr);
  const reply = parseJson(r.stdout);
  if (r.status === 3) { err("rightkit-gate: the RustRight gate service is not running on this host; start it with `gate serve` and `gate broker` (INSTALL.md)"); return 2; }
  if (r.status === 4) { err(`rightkit-gate: the RustRight gate gave no answer in time${reply?.request ? ` (request ${reply.request}; \`gate status ${reply.request}\` gives its answer)` : ""}; not asked again`); return 2; }
  const status = reply?.status ?? reply?.final;
  if (status === "pass" && r.status === 0) { out(`rightkit-gate: --to ${stage}: pass (RustRight gate, ${GO_STAGES[stage]})`); return 0; }
  if (status === "class-a-failed" || status === "fail" || r.status === 1) {
    const failed = failingChecks(reply);
    err(`rightkit-gate: --to ${stage}: the code failed${failed.length ? `: ${failed.map((c) => `${c.id ?? c.name}${c.log ? ` (log ${c.log})` : ""}`).join(", ")}` : ""}`);
    return 1;
  }
  if (status === "queued" && crate && !hosted) return waitForJobs(gate, reply, { stage, crate, repo, env, spawn, out, err });
  if (status === "queued") { err(`rightkit-gate: --to ${stage} queued a job${crate ? " the door cannot wait for here" : "; a check queues nothing"}, so this is refused rather than read as a pass`); return 2; }
  const problems = Array.isArray(reply?.problems) ? reply.problems : [];
  err(`rightkit-gate: --to ${stage}: ${status ?? `the gate exited ${r.status}`}${problems.length ? `: ${problems.join("; ")}` : reply?.reason ? `: ${reply.reason}` : ""}`);
  return 2;
}

// A unit compile on a host with the running service: `gate run` answers once Class A passed and the crate's jobs are
// queued; the door waits for every one of them and reads the gate's own verdict. Nothing is retried or cancelled.
function waitForJobs(gate, reply, { stage, crate, repo, env, spawn, out, err }) {
  const jobs = (Array.isArray(reply?.jobs) ? reply.jobs : []).map((j) => j?.job).filter((j) => typeof j === "string" && j);
  if (!jobs.length) { err(`rightkit-gate: --to ${stage} --unit cargo:${crate}: the gate said queued but named no job; refused rather than read as a pass`); return 2; }
  out(`rightkit-gate: --to ${stage} --unit cargo:${crate}: waiting for job(s) ${jobs.join(" ")} (gate wait, ${UNIT_WAIT_S / 60} min at most)`);
  const w = spawn(gate, ["wait", ...jobs, "--timeout", String(UNIT_WAIT_S)], { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (w.error) { err(`rightkit-gate: gate wait could not be started (${w.error.code ?? w.error.message}); the job(s) keep running: ${jobs.join(" ")}`); return 2; }
  if (w.stdout) out(String(w.stdout).trimEnd());
  if (w.stderr) process.stderr.write(w.stderr);
  if (w.status === 0) { out(`rightkit-gate: --to ${stage} --unit cargo:${crate}: pass (RustRight gate, build and tests of crate-${crate})`); return 0; }
  if (w.status === 1) { err(`rightkit-gate: --to ${stage} --unit cargo:${crate}: the code failed (gate status <job> names the step)`); return 1; }
  if (w.status === 4) { err(`rightkit-gate: --to ${stage} --unit cargo:${crate}: not done in ${UNIT_WAIT_S / 60} min; the job(s) were not cancelled: ${jobs.join(" ")}`); return 2; }
  err(`rightkit-gate: --to ${stage} --unit cargo:${crate}: gate wait exited ${w.status}`);
  return 2;
}
