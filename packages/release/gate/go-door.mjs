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
export const SWITCHED_STAGES = Object.freeze(["check", "compile", "package"]);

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

export function wantsGoGate(argv) {
  const to = value(argv, "--to") ?? argv.find((a) => a.startsWith("--to="))?.slice(5);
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

// A compile that fails names its failing job steps (each with its log), not only failing Class A checks.
function failingSteps(reply) {
  const results = Array.isArray(reply?.results) ? reply.results : [];
  return results.flatMap((r) => (Array.isArray(r?.steps) ? r.steps : []).filter((st) => st && st.status === "fail"));
}

export function runGoDoor(argv, { cwd = process.cwd(), env = process.env, platform = process.platform, spawn = spawnSync, out = (l) => console.log(l), err = (l) => console.error(l), exists = fs.existsSync } = {}) {
  const stage = wantsGoGate(argv);
  if (!stage) { err("rightkit-gate: the RustRight door was asked for a stage it does not serve"); return 2; }
  for (const [flag, why] of Object.entries(REFUSED_FLAGS)) if (argv.includes(flag)) { err(`rightkit-gate: ${flag} is refused: ${why}`); return 2; }
  const reused = REUSE_FLAGS.filter((f) => argv.includes(f));
  if (reused.length) out(`rightkit-gate: ${reused.join(", ")} accepted: the gate checks the whole commit and reuses every check whose inputs did not change`);
  const gate = locateGate({ env, platform, exists });
  if (!gate) { err("rightkit-gate: the RustRight gate is not installed on this host (set RK_GATE, or put gate on PATH: RustRight qualification-gate/INSTALL.md); nothing ran, and the old gate is not used in its place"); return 2; }
  const repo = path.resolve(value(argv, "--repo") ?? cwd);
  const commit = value(argv, "--commit") ?? "HEAD";
  const hosted = env.GITHUB_ACTIONS === "true";
  if (hosted && !env.GATE_HOME) { err("rightkit-gate: hosted CI runs `gate ci`, which needs GATE_HOME set to this run's own folder; nothing ran"); return 2; }
  const args = [hosted ? "ci" : "run", repo, "--to", GO_STAGES[stage], "--commit", commit, "--json"];
  const nonce = value(argv, "--nonce");
  if (nonce) args.push("--nonce", nonce);
  const r = spawn(gate, args, { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  if (r.error) { err(`rightkit-gate: the RustRight gate could not be started (${r.error.code ?? r.error.message}); nothing ran`); return 2; }
  if (r.stderr) process.stderr.write(r.stderr);
  const reply = parseJson(r.stdout);
  // RK_GATE_REPLY names a file that keeps the gate's own answer, so CI reads the logs of this run and not of a second request.
  if (env.RK_GATE_REPLY && r.stdout) { try { fs.writeFileSync(env.RK_GATE_REPLY, r.stdout); } catch (e) { err(`rightkit-gate: could not keep the gate's answer in ${env.RK_GATE_REPLY} (${e.code ?? e.message})`); } }
  if (r.status === 3) { err("rightkit-gate: the RustRight gate service is not running on this host; start it with `gate serve` and `gate broker` (INSTALL.md)"); return 2; }
  if (r.status === 4) { err(`rightkit-gate: the RustRight gate gave no answer in time${reply?.request ? ` (request ${reply.request}; \`gate status ${reply.request}\` gives its answer)` : ""}; not asked again`); return 2; }
  // gate ci answers once, when every job has ended: its `final` is the ending; a running service answers `status`.
  const status = hosted ? (reply?.final ?? reply?.status) : (reply?.status ?? reply?.final);
  if (status === "pass" && r.status === 0) { out(`rightkit-gate: --to ${stage}: pass (RustRight gate, ${GO_STAGES[stage]})`); return 0; }
  if (status === "class-a-failed" || status === "fail" || r.status === 1) {
    const failed = [...failingChecks(reply), ...failingSteps(reply)];
    err(`rightkit-gate: --to ${stage}: the code failed${failed.length ? `: ${failed.map((c) => `${c.id ?? c.name}${c.log ? ` (log ${c.log})` : ""}`).join(", ")}` : ""}`);
    return 1;
  }
  if (status === "queued") {
    if (stage === "check") { err("rightkit-gate: --to check queued a job; a check queues nothing, so this is refused rather than read as a pass"); return 2; }
    // A local host's service queued the compile: wait for every job it named, and pass only when each ended in a pass.
    const jobs = (Array.isArray(reply?.jobs) ? reply.jobs : []).map((j) => j?.job).filter(Boolean);
    if (!jobs.length) { err("rightkit-gate: the gate queued no job it named; nothing is read as a pass"); return 2; }
    const w = spawn(gate, ["wait", ...jobs, "--timeout", value(argv, "--timeout") ?? "86400"], { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
    if (w.stdout) process.stdout.write(w.stdout);
    if (w.stderr) process.stderr.write(w.stderr);
    if (w.status === 0) { out(`rightkit-gate: --to ${stage}: pass (RustRight gate, ${GO_STAGES[stage]}; jobs ${jobs.join(", ")})`); return 0; }
    if (w.status === 1) { err(`rightkit-gate: --to ${stage}: the code failed (jobs ${jobs.join(", ")}; \`gate status <job>\` gives each step's log)`); return 1; }
    err(`rightkit-gate: --to ${stage}: jobs ${jobs.join(", ")} did not settle (gate wait exited ${w.status}); not asked again`);
    return 2;
  }
  const problems = Array.isArray(reply?.problems) ? reply.problems : [];
  err(`rightkit-gate: --to ${stage}: ${status ?? `the gate exited ${r.status}`}${problems.length ? `: ${problems.join("; ")}` : reply?.reason ? `: ${reply.reason}` : ""}`);
  return 2;
}
