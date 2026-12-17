// Public stages are preflight, compile, ci (local compile and tests before dispatch), and ci-only
// (preflight directly to dispatch). Packaging stays with right-release. Only RustRight runs the gate.
// One managed gate (bogusyogi/orthic#36 RK-01): the one installed in the RustRight folder, never one found on PATH, and
// only after `gate version` reports the minimum version or later (gate-pin.mjs). RK_GATE is honoured on hosted CI alone.
//
// Hosted CI (GITHUB_ACTIONS=true) has no resident service, so the door asks `gate ci`, which runs the same
// pipeline in one process. Elsewhere it asks the running service with `gate run`, and waits for every job it
// queued with `gate wait`.
//
// `--to ci` (bogusyogi/rightkit#2245): the gate answers `pass` as soon as GitHub has accepted the workflow
// start, with the start in `dispatch`. That is a started run, not a green one. The door finds that run by the
// gate's `run_id`, which the workflow puts in its run name, and waits for its conclusion. The whole command has
// one budget (DOOR_BUDGET_S), given to `gate run` and `gate wait` as the time left. Nothing is retried. When the time
// runs out the door cancels the jobs its own request queued (never another request's) and is 2, but only jobs it was told of: when the
// CLI's ask itself timed out (Class A or the wait still going) there is no answer and nothing to cancel, and the service may still start
// jobs or CI. A CI run already
// started is not cancelled, and asking again for the same commit reads the same run.
//
// The door takes only the flags it acts on (bogusyogi/orthic#36 RK-01): any other flag or word is 2 with nothing
// started, so a request is never run wider or different from what was typed.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { MIN_GATE_VERSION } from "./gate-pin.mjs";
import { fillGateAdmission, unfilledSealedReleases } from "../gate-admission-fill.mjs";
import { readGateStored } from "../gate-release-admission.mjs";

// R1: the four canonical door stages mapped onto the Go gate's `--to` targets.
export const GO_STAGES = Object.freeze({ preflight: "check", compile: "build", ci: "ci", "ci-only": "ci-only" });

// R3: every door stage goes to the RustRight Go gate; legacy-main.mjs is retired for door commands.
export const SWITCHED_STAGES = Object.freeze(Object.keys(GO_STAGES));
// One budget for the whole command (the gate's answer, the wait for its jobs, then for `--to ci` the CI run's
// conclusion), under G16's cap. The gate is given what is left of it, never a clock of its own.
export const DOOR_BUDGET_S = 55 * 60;
// A request that timed out is looked up by its id this many times, one second apart: the service writes its answer
// just after the CLI stopped waiting.
export const REQUEST_POLLS = 10;
// A busy answer is followed by one more asking after the held jobs pass; the door stops after this many askings in all.
export const MAX_ASKS = 5;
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
// Flags of the retired unit gate. The gate takes a workspace id, or nothing for the whole commit.
const RETIRED_FLAGS = Object.freeze(["--unit", "--units-file", "--changed", "--base", "--receipt-dir", "--receipt-out", "--platform", "--nonce"]);
const RETIRED_HINT = "pass --workspace <id> (a root crate is `crate-<name>`, made by the owner step list: splitRootByCrate in packages/release/gate/scan-steps.mjs; any other id is a workspace of the repository's gate.json), or nothing for the whole commit";
// The flags the door reads; each takes one value. `--rule-tier` is judged here for `check` (compile only) and is not passed on: compile is what the gate runs.
const VALUE_FLAGS = Object.freeze(["--to", "--repo", "--commit", "--workspace", "--rule-tier"]);

const NOT_INSTALLED = "the RustRight gate is not installed on this host";
const INSTALL_HINT = "RustRight qualification-gate/INSTALL.md; PATH is not searched; nothing ran, and the old gate is not used in its place";
const MANAGED_NAME = Object.freeze({ win32: "gate.exe", darwin: "gate" });

/**
 * The one gate this host manages: Windows %LOCALAPPDATA%\RustRight\bin\gate.exe, macOS ~/Library/RustRight/bin/gate (RustRight
 * INSTALL.md); any other host has none. PATH is never searched. `RK_GATE` is honoured only on hosted CI, with GATE_HOME set,
 * for the gate the pipeline template built under RUNNER_TEMP/gate-bin (packages/ci/manifest.mjs gateOnRunnerSteps); anywhere
 * else it is refused. Returns { gate } or { problem }.
 */
export function locateManagedGate({ env = process.env, platform = process.platform, exists = fs.existsSync, homedir = os.homedir } = {}) {
  if (env.RK_GATE) {
    if (env.GITHUB_ACTIONS !== "true" || !env.GATE_HOME) return { problem: "RK_GATE is not honoured on a managed host: the door runs the gate installed in the RustRight folder, and only hosted CI names its own built gate (with GATE_HOME)" };
    const same = (a, b) => (platform === "win32" ? path.resolve(a).toLowerCase() === path.resolve(b).toLowerCase() : path.resolve(a) === path.resolve(b));
    if (!env.RUNNER_TEMP || !same(path.dirname(env.RK_GATE), path.join(env.RUNNER_TEMP, "gate-bin"))) return { problem: `RK_GATE ${env.RK_GATE} is not under RUNNER_TEMP/gate-bin, where the pipeline builds its gate; not honoured` };
    return exists(env.RK_GATE) ? { gate: env.RK_GATE } : { problem: `RK_GATE ${env.RK_GATE} does not exist; ${NOT_INSTALLED}; nothing ran` };
  }
  const name = MANAGED_NAME[platform];
  if (!name) return { problem: `${NOT_INSTALLED} (${platform} has no managed gate folder: only Windows and macOS do); nothing ran, and the old gate is not used in its place` };
  const candidate = platform === "win32"
    ? path.win32.join(env.LOCALAPPDATA || path.win32.join(homedir(), "AppData", "Local"), "RustRight", "bin", name)
    : path.posix.join(homedir(), "Library", "RustRight", "bin", name);
  return exists(candidate) ? { gate: candidate } : { problem: `${NOT_INSTALLED} (looked for ${candidate}; ${INSTALL_HINT})` };
}

// `gate version` prints `simple-gate <version>` and, for a build that knows it, its commit. A build with changes not
// committed, or without its commit, adds other words after the version, and is not run.
const GATE_VERSION_LINE = /^simple-gate (\d+)\.(\d+)\.(\d+)(?: ([0-9a-f]{40}))?$/;
const MIN_GATE = MIN_GATE_VERSION.split(".").map(Number);

/** The located gate's version, read from `gate version` once and held to MIN_GATE_VERSION, with its commit when it says one and the
 * sha256 of its file (reported, never compared). Returns { version, commit, sha256 } or { problem }. */
export function verifyManagedGate(gate, { spawn, env, readFile }) {
  const v = spawn(gate, ["version"], { env, encoding: "utf8", maxBuffer: 1 << 20, windowsHide: true, timeout: 60_000 });
  if (v?.error) return { problem: `the installed gate could not be asked its version (${v.error.code ?? v.error.message}); nothing ran` };
  const said = String(v?.stdout ?? "").trim();
  const shown = JSON.stringify(said.replace(/[^\x20-\x7e]/g, "?").slice(0, 160));
  const needs = `the door needs ${MIN_GATE_VERSION} or later: upgrade it (RustRight qualification-gate/INSTALL.md); nothing ran`;
  if (v?.status !== 0) return { problem: `the installed gate's version could not be read (gate version exited ${v?.status}, said ${shown}); ${needs}` };
  const m = GATE_VERSION_LINE.exec(said);
  if (!m) return { problem: `the installed gate is ${shown}, ${needs}` };
  const parts = m.slice(1, 4).map(Number);
  const at = parts.findIndex((n, i) => n !== MIN_GATE[i]);
  if (at >= 0 && parts[at] < MIN_GATE[at]) return { problem: `the installed gate is ${parts.join(".")}, ${needs}` };
  const commit = m[4] ?? null;
  let bytes;
  try { bytes = readFile(gate); } catch (e) { return { problem: `the installed gate file cannot be read to be hashed (${e.code ?? e.message}); nothing ran` }; }
  return { version: parts.join("."), commit, sha256: createHash("sha256").update(bytes).digest("hex") };
}

// The stage asked for, read loosely: it only routes, and parseDoorArgs judges every token.
const requestedStage = (argv) => {
  const eq = argv.find((a) => String(a).startsWith("--to="));
  if (eq) return eq.slice("--to=".length);
  const i = argv.indexOf("--to");
  return i >= 0 ? argv[i + 1] : undefined;
};

export function wantsGoGate(argv) {
  const to = requestedStage(argv);
  if (to === "check") return "preflight"; // Deprecated spelling used by older admission scripts.
  return SWITCHED_STAGES.includes(to) ? to : null;
}

/**
 * Every token of the command, or the first problem with it. `--flag value` and `--flag=value` for --to, --repo,
 * --commit, --rule-tier and a repeatable --workspace; a value is not empty and does not start with `--`. Any other
 * token, flag or word, is a problem, so nothing that was typed is dropped without a word.
 */
export function parseDoorArgs(argv) {
  const found = { workspaces: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const token = String(argv[i]);
    const eq = token.startsWith("--") ? token.indexOf("=") : -1;
    const flag = eq > 0 ? token.slice(0, eq) : token;
    if (token === "--json") {
      if (found.json) return { problem: "--json is given more than once" };
      found.json = true;
      continue;
    }
    if (REFUSED_FLAGS[flag]) return { problem: `${flag} is refused: ${REFUSED_FLAGS[flag]}` };
    if (RETIRED_FLAGS.includes(flag)) return { problem: `${flag} is not supported by the door; ${RETIRED_HINT}` };
    if (!VALUE_FLAGS.includes(flag)) return { problem: `${token} is not supported by the door` };
    const given = eq > 0 ? token.slice(eq + 1) : argv[(i += 1)];
    if (typeof given !== "string" || given === "" || given.startsWith("--")) return { problem: `${flag} needs a value` };
    if (flag === "--workspace") { found.workspaces.push(given); continue; }
    const key = flag.slice(2);
    if (found[key] !== undefined) return { problem: `${flag} is given more than once` };
    found[key] = given;
  }
  return found;
}

function parseJson(text) {
  const body = String(text ?? "").trim();
  if (!body) return null;
  try { return JSON.parse(body); } catch { /* fall through */ }
  const last = body.split(/\r?\n/).reverse().find((l) => l.trim().startsWith("{"));
  try { return last ? JSON.parse(last) : null; } catch { return null; }
}

// A successful process alone cannot prove any check ran. In particular, refuse an empty or
// truncated report before printing a pass or waiting on jobs or a workflow.
function completePreflight(report) {
  const rows = report?.checks;
  const counts = report?.counts;
  return report?.status === "pass" && Array.isArray(rows) && rows.length > 0
    && counts?.total === rows.length && counts.failed === 0 && (counts.skipped ?? 0) === 0
    && counts.cached === rows.filter((row) => row?.status === "cached").length
    && counts.ran === rows.length - counts.cached
    && rows.every((row) => row?.id && (row.status === "pass" || row.status === "cached"));
}

function failingChecks(reply) {
  const checks = Array.isArray(reply?.class_a?.checks) ? reply.class_a.checks : [];
  return checks.filter((c) => c && (c.status === "fail" || c.status === "not-run"));
}

// A hosted run returns its terminal job records inline. Do not lose the
// failure after a green Class A, or attribute a runner failure to app code.
export function jobFailureLines(reply) {
  const lines = [];
  const rows = (xs) => Array.isArray(xs) ? xs.filter((x) => x && typeof x === "object") : [];
  const clean = (v) => typeof v === "string" ? v.replace(/[\r\n]+/g, " ").slice(0, 1200) : "";
  function report(row, label) {
    const seconds = Number.isFinite(row.seconds) ? " in " + row.seconds + "s" : "";
    const reason = clean(row.reason || row.error || row.why);
    const log = clean(row.log);
    lines.push(`rightkit-gate: ${label} ${clean(row.status) || "failed"}${seconds}${reason ? ": " + reason : ""}${log ? " (log " + log + ")" : ""}`);
    if (typeof row.tail === "string") {
      for (const line of row.tail.trimEnd().split(/\r?\n/).slice(-12)) {
        if (line) lines.push("rightkit-gate: | " + clean(line));
      }
    }
  }
  for (const job of rows(reply?.results)) {
    if (job.status === "pass") continue;
    report(job, `workspace ${clean(job.workspace) || "?"}, job ${clean(job.job || job.id) || "?"}`);
    for (const step of rows(job.steps)) {
      if (step.status !== "pass" && step.status !== "cached") report(step, "step " + clean(step.name));
    }
  }
  for (const qa of rows(reply?.go_qa)) {
    if (qa.status !== "pass") report(qa, `Go QA ${clean(qa.workspace)} ${clean(qa.name)}`);
  }
  if (!lines.length && (reply?.reason || reply?.error)) report(reply, "request");
  return lines;
}

/** How many of the checks that ran are named, slowest first. */
export const CLASS_A_SLOWEST = 10;

/**
 * What the gate's Class A did, in two lines for the log: how many checks there were, how many ran and how many came
 * from the gate's cache, how long it took, and the slowest of those that ran. The gate's reply carries all of it
 * (`class_a.counts`, `class_a.seconds`, and `seconds` on each check that ran); the door used to print one word. A run's
 * log then showed that Class A took 16 minutes or 24 and not why (bogusyogi/orthic#36: `hygiene`, 13 runs, 950 to 1444 s
 * against a limit of 1800). Read-only: nothing here changes the answer, and a reply without the numbers prints nothing.
 */
export function classASummary(reply, { top = CLASS_A_SLOWEST, legacy = false } = {}) {
  const name = legacy ? "Class A" : "Preflight";
  const classA = reply?.class_a;
  const counts = classA?.counts;
  const whole = (n) => Number.isInteger(n) && n >= 0;
  if (!counts || !whole(counts.total)) return [];
  const seconds = (n) => `${(Math.round(n * 10) / 10).toFixed(1)} s`;
  const parts = [];
  for (const [key, label] of [["ran", "ran"], ["cached", "from the gate's cache"], ["failed", "failed"], ["skipped", "skipped"]]) {
    if (whole(counts[key]) && (counts[key] > 0 || key === "ran" || key === "cached")) parts.push(`${counts[key]} ${label}`);
  }
  const took = Number.isFinite(classA.seconds) && classA.seconds >= 0 ? `, ${seconds(classA.seconds)}` : "";
  const lines = [`rightkit-gate: ${name}: ${counts.total} checks: ${parts.join(", ")}${took}`];
  const timed = (Array.isArray(classA.checks) ? classA.checks : [])
    .filter((c) => c && typeof c.id === "string" && Number.isFinite(c.seconds) && c.seconds >= 0)
    .map((c) => ({ id: c.id.replace(/[^A-Za-z0-9._:@/+-]/g, "?").slice(0, 120), seconds: c.seconds }))
    .sort((a, b) => b.seconds - a.seconds || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  if (timed.length && top > 0) {
    const shown = timed.slice(0, top);
    const sum = timed.reduce((total, c) => total + c.seconds, 0);
    lines.push(`rightkit-gate: ${name}: slowest ${shown.length} of the ${timed.length} that ran (${seconds(sum)} of check time in all): ${shown.map((c) => `${c.id} ${seconds(c.seconds)}`).join(", ")}`);
  }
  return lines;
}

const sleepSync = (ms) => { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); };

function runGate(argv, { cwd = process.cwd(), env = process.env, platform = process.platform, spawn = spawnSync, out = (l) => console.log(l), err = (l) => console.error(l), exists = fs.existsSync, homedir = os.homedir, readFile = fs.readFileSync, managedGate = locateManagedGate, now = Date.now, sleep = sleepSync, observed = null } = {}) {
  const startedAt = now();
  const stage = wantsGoGate(argv);
  if (!stage) {
    const requested = requestedStage(argv);
    err(`rightkit-gate: unsupported stage${requested ? ` --to ${requested}` : ""}; use --to preflight, --to compile, --to ci, or --to ci-only (packaging runs via right-release)`);
    return 2;
  }
  const parsed = parseDoorArgs(argv);
  if (parsed.problem) { err(`rightkit-gate: ${parsed.problem}`); return 2; }
  const workspaces = parsed.workspaces;
  const dispatches = stage === "ci" || stage === "ci-only";
  const light = stage === "preflight" || stage === "ci-only";
  // Older publication scripts parse the exact "check" output. Keep it only for the deprecated alias.
  const legacy = parsed.to === "check";
  // The CI workflow takes the whole commit; a workspace asked for would be run wider than asked, so it is refused.
  if (dispatches && workspaces.length) { err("rightkit-gate: --to " + stage + ": the CI workflow runs the whole commit; it cannot be limited to a workspace"); return 2; }
  // The entry judges --rule-tier for preflight only; on any other stage it would be taken and acted on by nothing.
  if (parsed["rule-tier"] && stage !== "preflight") { err(`rightkit-gate: --rule-tier is not supported by the door with --to ${stage}`); return 2; }
  // The Go gate runs one Class A for the commit, which is the compile tier; a tier it does not run is refused, never taken and dropped.
  if (parsed["rule-tier"] === "release") { err("rightkit-gate: --rule-tier release is not supported by the door: the gate runs preflight at the compile tier; nothing ran"); return 2; }
  if (parsed["rule-tier"] && parsed["rule-tier"] !== "compile") { err(`rightkit-gate: --rule-tier must be compile or release, not ${JSON.stringify(parsed["rule-tier"])}`); return 2; }
  const located = managedGate({ env, platform, exists, homedir });
  if (!located.gate) { err(`rightkit-gate: ${located.problem}`); return 2; }
  const gate = located.gate;
  const repo = path.resolve(parsed.repo ?? cwd);
  const commit = parsed.commit ?? "HEAD";
  const hosted = env.GITHUB_ACTIONS === "true";
  if (hosted && !env.GATE_HOME) { err("rightkit-gate: hosted CI runs `gate ci`, which needs GATE_HOME set to this run's own folder; nothing ran"); return 2; }
  // The gate must be new enough before it is asked anything but its version.
  const identity = verifyManagedGate(gate, { spawn, env, readFile });
  if (identity.problem) { err(`rightkit-gate: ${identity.problem}`); return 2; }
  if (observed) observed.identity = { engine_path: gate, engine_commit: identity.commit, engine_sha256: identity.sha256 };
  out(`rightkit-gate: the RustRight gate: commit ${identity.commit ?? "not stated"}, ${gate} sha256 ${identity.sha256}`);
  // One deadline for the whole command; the gate is told the seconds that are left, and at least one.
  const deadline = startedAt + DOOR_BUDGET_S * 1000;
  const left = () => Math.max(0, Math.ceil((deadline - now()) / 1000));
  const ctx = { gate, repo, env, spawn, out, err, sleep, left, dispatches };
  // `ask` is one asking of the gate. A busy answer (another request holds a workspace's job) queues nothing of this request, so after the
  // held jobs pass the door asks again for the same commit and stage; a pass is only ever the gate's own answer to a request it took whole.
  const ask = (round) => {
    // R2: never pass --nonce to the Go gate.
    const args = [hosted ? "ci" : "run", repo, "--to", GO_STAGES[stage], "--commit", commit, "--json"];
    for (const workspace of workspaces) args.push("--workspace", workspace);
    // Not on hosted CI: there `gate ci` ends its jobs at its own timeout, and the door ends nothing.
    if (!hosted) args.push("--timeout", String(Math.max(1, left())));
    const r = spawn(gate, args, spawnOptions(repo, env));
    if (r.error) { err(`rightkit-gate: the RustRight gate could not be started (${r.error.code ?? r.error.message}); nothing ran`); return 2; }
    if (r.stderr) process.stderr.write(r.stderr);
    const reply = parseJson(r.stdout);
    if (observed) observed.reply = reply;
    if (r.status === 3) { err("rightkit-gate: the RustRight gate service is not running on this host; start it with `gate serve` and `gate broker` (INSTALL.md)"); return 2; }
    if (hosted && r.status !== 0) for (const line of jobFailureLines(reply)) err(line);
    if (r.status === 4) {
      if (hosted) { err("rightkit-gate: the RustRight gate gave no answer in time; not asked again"); return 2; }
      return requestTimedOut(ctx, { reply, stderr: r.stderr });
    }
    for (const line of classASummary(reply, { legacy })) out(line);
    // `gate ci --to ci` (hosted) leaves `status` at "queued" when it ran jobs and gives its one answer in `final`.
    const status = (dispatches || hosted) ? (reply?.final ?? reply?.status) : (reply?.status ?? reply?.final);
    const label = `--to ${stage}${workspaces.map((w) => ` --workspace ${w}`).join("")}`;
    if (light && (["busy", "queued"].includes(reply?.status) || ["jobs", "busy", "job_results", "results", "go_qa"].some((key) => reply?.[key]?.length))) {
      err("rightkit-gate: --to " + stage + " returned unexpected local work");
      return 2;
    }
    if (r.status === 0 && (status === "pass" || status === "dispatched" || (status === "queued" && stage === "compile"))) {
      if (!completePreflight(reply.class_a)) { err("rightkit-gate: " + label + ": missing or inconsistent preflight results"); return 2; }
      if (reply.to !== GO_STAGES[stage] || (!dispatches && reply.dispatch) || !SHA.test(reply.commit) || (SHA.test(commit) && commit !== reply.commit)) {
        err("rightkit-gate: " + label + ": the gate answered for another stage or commit");
        return 2;
      }
    }
    // A busy compile must wait for the held jobs before asking for the rest.
    if (status === "busy" && !hosted) {
      const held = (Array.isArray(reply?.busy) ? reply.busy : []).filter((b) => b && typeof b.job === "string" && b.job);
      for (const b of held) out(`rightkit-gate: ${label}: held by another request: job ${b.job} (workspace ${b.workspace ?? "?"}, ${b.state ?? "state unknown"}, commit ${b.commit ?? "?"})`);
      if (held.length) {
        const waited = waitForJobs(ctx, { label, jobs: held.map((b) => b.job), owned: [], heldCi: dispatches });
        // The held jobs passing is not this request's pass: the gate queued nothing else of it (other workspaces' todo is dropped).
        // Ask again; the answer to that is the pass, the failure, or another busy.
        if (waited !== 0 || dispatches) return waited;
        if (round >= MAX_ASKS) { err(`rightkit-gate: ${label}: the gate said busy ${round} times; not a pass, and not asked again`); return 2; }
        if (left() === 0) { err(`rightkit-gate: ${label}: the held job(s) passed but the ${DOOR_BUDGET_S / 60} min budget is spent before the gate could be asked for the rest; not a pass`); return 2; }
        out(`rightkit-gate: ${label}: the held job(s) passed; asking the gate again for the rest of this request`);
        return ask(round + 1);
      }
    }
    // Admission: the machine's pinned standard check failed on this commit, and nothing the app supplies ran. That is the
    // commit's own failure (`gate run` exits 1 for it, `gate ci` 2), so the door says the code failed and names the check.
    // A refusal for any other reason (the floor pins another program, no standard check) stays a refusal.
    if (status === "refused" && /^not-admitted: the standard check did not pass\b/.test(reply?.error ?? "")) {
      const failed = (Array.isArray(reply?.admission?.checks) ? reply.admission.checks : []).filter((c) => c && c.status === "fail");
      const named = failed.length ? failed.map((c) => `${c.id ?? c.name}${c.log ? ` (log ${c.log})` : ""}`).join(", ") : "standard";
      err(`rightkit-gate: --to ${stage}: the code failed: ${named}: ${reply.error}`);
      for (const c of failed) for (const line of String(c.tail ?? "").split(/\r?\n/).filter(Boolean).slice(-10)) err(`rightkit-gate: | ${line}`);
      return 1;
    }
    if (dispatches) {
      // Dispatch is not a verdict. Wait for the run started for this request.
      const notPass = (why) => { err(`rightkit-gate: --to ${stage}: ${why}; this is not a pass`); return 2; };
      const d = reply?.dispatch;
      if (d && typeof d === "object" && d.status !== "dispatched") return notPass(`CI was not started (${d.status ?? "no status"}${d.reason ? `: ${d.reason}` : ""})`);
      if (status === "refused") return notPass(`the gate refused${reply?.error ? `: ${reply.error}` : ""}`);
      if (status === "dispatched" && !(d && typeof d === "object")) return notPass("the gate said only that CI was started, with no start record");
      if (status === "queued") return notPass("the gate queued jobs and started no CI (a gate that waits for its jobs before CI is needed); the job(s) keep running");
      if ((status === "pass" || status === "dispatched") && r.status === 0) return waitForCiRun(reply, { stage, commit, repo, env, spawn, out, err, now, sleep, deadline, observed });
    } else if (status === "pass" && r.status === 0) {
      out(`rightkit-gate: --to ${parsed.to}: pass (RustRight gate, ${stage === "preflight" ? parsed.to : GO_STAGES[stage]})`);
      return 0;
    }
    if (status === "class-a-failed" || status === "fail" || r.status === 1) {
      const failed = failingChecks(reply);
      if (hosted && !failed.length) { err(`rightkit-gate: ${label}: gate failed`); return 1; }
      err(`rightkit-gate: --to ${stage}: the code failed${failed.length ? `: ${failed.map((c) => `${c.id ?? c.name}${c.log ? ` (log ${c.log})` : ""}`).join(", ")}` : ""}`);
      return 1;
    }
    // R3: wait on every queued job for whole-repository requests (compile or ci) on a service host.
    if (status === "queued" && r.status === 0 && stage === "compile" && !hosted) {
      const jobs = jobIds(reply);
      const code = waitForJobs(ctx, { label, jobs, owned: newJobs(reply) });
      if (observed && (code === 0 || code === 1)) {
        const results = [];
        for (const job of jobs) {
          if (left() === 0) { err(`rightkit-gate: ${label}: no time remains to read terminal job evidence`); return 2; }
          const state = spawn(gate, ["status", job, "--json"], { ...spawnOptions(repo, env), timeout: left() * 1000 });
          const result = state.status === 0 && !state.error ? parseJson(state.stdout) : null;
          if (!result || (code === 0 && result.status !== "pass")) {
            err(`rightkit-gate: ${label}: terminal evidence for job ${job} is missing or disagrees with gate wait`);
            return 2;
          }
          results.push(result);
        }
        observed.reply = { ...reply, final: code === 0 ? "pass" : "fail", results };
      }
      return code;
    }
    if (status === "queued") { err(`rightkit-gate: --to ${stage} queued a job the door cannot wait for here, so this is refused rather than read as a pass`); return 2; }
    const problems = Array.isArray(reply?.problems) ? reply.problems : [];
    const detail = [reply?.error, ...(problems.length ? problems : [reply?.reason])].filter((t) => typeof t === "string" && t);
    err(`rightkit-gate: --to ${parsed.to}: ${status ?? `the gate exited ${r.status}`}${detail.length ? `: ${detail.join("; ")}` : ""}`);
    return 2;
  };
  return ask(1);
}

/**
 * The door's one answer, and after a pass the step that completes a sealed app release (bogusyogi/orthic#36 RK-03): the seal was made inside the
 * gate's package step, before the gate stored that output, so it carries no gateAdmission. When a sealed release of this repository lacks one, `gate stored`
 * is asked once for the exact commit and stage and a clean reply is written into the manifest (gate-admission-fill.mjs). A repository with no such
 * sealed release costs nothing: no gate start, no spawn. A failed fill is told on stderr and never changes the gate's own exit.
 */
export function runGoDoor(argv, options = {}) {
  const parsed = parseDoorArgs(argv);
  const json = argv.includes("--json");
  const observed = {};
  const messages = [];
  const output = options.out ?? ((line) => console.log(line));
  const errors = options.err ?? ((line) => console.error(line));
  const execution = json ? { ...options, observed,
    out: (line) => errors(line),
    err: (line) => { messages.push(line); errors(line); },
  } : options;
  const code = runGate(argv, execution);
  // Preflight and CI-only cannot complete a local sealed release as a side effect.
  if (code === 0 && (parsed.to === "compile" || parsed.to === "ci")) fillLocalAdmission(argv, execution);
  if (json) {
    const reply = observed.reply && typeof observed.reply === "object" ? { ...observed.reply } : {};
    if (observed.ci) reply.ci = observed.ci;
    output(JSON.stringify({ ...reply,
      door: { schema: "rightkit.gate-result/1", stage: wantsGoGate(argv) ?? parsed.to ?? null, ...observed.identity,
        status: code === 0 ? "pass" : code === 1 ? "fail" : "refused", exit_code: code },
      ...(messages.length ? { door_errors: messages } : {}),
    }));
  }
  return code;
}

function fillLocalAdmission(argv, options) {
  const { cwd = process.cwd(), env = process.env, platform = process.platform, spawn = spawnSync, err = (l) => console.error(l), out = (l) => console.log(l), exists = fs.existsSync, homedir = os.homedir, readFile = fs.readFileSync, managedGate = locateManagedGate } = options;
  const parsed = parseDoorArgs(argv);
  const repo = path.resolve(parsed.repo ?? cwd);
  if (!unfilledSealedReleases({ repo, commit: null }).length) return;
  const asked = parsed.commit ?? "HEAD";
  const head = SHA.test(asked) ? { stdout: asked } : spawn("git", ["-C", repo, "rev-parse", `${asked}^{commit}`], { encoding: "utf8", windowsHide: true });
  const commit = String(head?.stdout ?? "").trim();
  const result = fillGateAdmission({ repo, commit, readStored: ({ commit: c, repo: r, to, requireOutputs }) => readGateStored({ commit: c, repo: r, ...(to ? { to } : {}), ...(requireOutputs !== undefined ? { requireOutputs } : {}), env, platform, spawn, exists, homedir, managedGate, readFile }) });
  for (const dir of result.filled) out(`rightkit-gate: gateAdmission written for ${commit} into ${dir}`);
  for (const p of result.problems) err(`rightkit-gate: ${p}`);
}

/** Seconds a hosted run waited for a runner (created_at to run_started_at); undefined when either stamp does not parse. */
const queueWaitSeconds = (run) => {
  const created = Date.parse(run?.created_at); const started = Date.parse(run?.run_started_at);
  return Number.isFinite(created) && Number.isFinite(started) ? Math.max(0, Math.round((started - created) / 1000)) : undefined;
};
const spawnOptions = (repo, env) => ({ cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
const jobIds = (reply) => (Array.isArray(reply?.jobs) ? reply.jobs : []).map((j) => j?.job).filter((j) => typeof j === "string" && j);
// The jobs this request queued itself (the gate marks them `new`); a job another request holds is not ours to cancel.
// A job the door does cancel may still be one another request waits on through `busy` (it queued the job first, or asked for the same work
// after it was queued); that waiter's `gate wait` then sees a cancelled job and is 2.
const newJobs = (reply) => (Array.isArray(reply?.jobs) ? reply.jobs : []).filter((j) => j && j.new === true && typeof j.job === "string" && j.job).map((j) => j.job);
const CANCEL_ANSWERS = Object.freeze({ 0: "cancelled", 1: "not cancelled: it had finished or was not queued or running", 4: "no answer in time" });

// `gate cancel <job>` for each job, and what each said. The door's own request is over: nothing here retries it.
function cancelJobs(ctx, jobs) {
  for (const job of jobs) {
    const c = ctx.spawn(ctx.gate, ["cancel", job], spawnOptions(ctx.repo, ctx.env));
    ctx.out(`rightkit-gate: gate cancel ${job}: ${c.error ? `could not be started (${c.error.code ?? c.error.message})` : CANCEL_ANSWERS[c.status] ?? `exit ${c.status}`}`);
  }
}

// `gate run` gave no answer in time (exit 4). The request is not asked again. Either the service answered with
// `timeout` and its jobs, or the CLI stopped waiting and named only the request, on stderr: the answer is then read
// from `gate status <request>`, which has it once the service finished. Jobs this request queued are cancelled once the answer names them;
// while Class A is still running there is no answer, nothing is cancelled and the service may start jobs or CI later (it is not true that
// the door cancels its own work on every timeout).
function requestTimedOut(ctx, { reply, stderr }) {
  const { gate, repo, env, spawn, err, sleep, left } = ctx;
  if (reply?.status === "timeout" || reply?.status === "running") {
    // `running` (newer gate) lists the jobs still running with the deadline the gate holds them to; `timeout` (pinned gate)
    // does not. Either way only the jobs this request queued (`new`) are cancelled: a running job may be one another request waits on.
    const running = Array.isArray(reply?.running_jobs) ? reply.running_jobs.filter((j) => j && typeof j.id === "string" && j.id) : [];
    err(`rightkit-gate: the RustRight gate stopped waiting for its jobs in time; not asked again${running.length ? ` (still running: ${running.map((j) => `${j.id}${j.deadline ? ` until ${j.deadline}` : ""}`).join(", ")})` : ""}`);
    cancelJobs(ctx, newJobs(reply));
    return 2;
  }
  const id = /this request is (\S+?),/.exec(String(stderr ?? ""))?.[1];
  if (!id) { err("rightkit-gate: the RustRight gate gave no answer in time; request id unknown, so nothing can be read or cancelled; not asked again"); return 2; }
  let late = null;
  for (let i = 0; i < REQUEST_POLLS && !late; i += 1) {
    if (i > 0) { if (left() === 0) break; sleep(1000); }
    const s = spawn(gate, ["status", id, "--json"], spawnOptions(repo, env));
    const body = s.error ? null : parseJson(s.stdout);
    if (body && typeof body === "object" && body.status !== "checking") late = body;
  }
  if (!late) {
    err(`rightkit-gate: request ${id}: no answer yet: when last read (\`gate status ${id}\`) preflight was still running; nothing is cancelled, because the gate has no request-level cancel and this request has queued no job the door knows of; ${ctx.dispatches ? "CI may still start" : "the request may still finish"}; not asked again`);
    return 2;
  }
  err(`rightkit-gate: request ${id} was answered after the door stopped waiting (${late.status ?? "no status"}); not asked again`);
  cancelJobs(ctx, newJobs(late));
  return 2;
}

// On a host with the running service: `gate run` answers once Class A passed and jobs are queued (or another request
// holds them); the door waits for those jobs within what is left of its one budget and reads the gate's own verdict.
// `owned` are the jobs this request queued: they are cancelled when the time runs out. `heldCi`: the jobs are
// another request's, and for `--to ci` their pass starts no CI run for this request.
function waitForJobs(ctx, { label, jobs, owned, heldCi = false }) {
  const { gate, repo, env, spawn, out, err, left } = ctx;
  if (!jobs.length) { err(`rightkit-gate: ${label}: the gate said queued but named no job; refused rather than read as a pass`); return 2; }
  const budget = left();
  if (budget === 0) {
    err(`rightkit-gate: ${label}: the ${DOOR_BUDGET_S / 60} min budget was used before the wait began; not asked again${owned.length ? "; its job(s) are cancelled" : ""}`);
    cancelJobs(ctx, owned);
    return 2;
  }
  out(`rightkit-gate: ${label}: waiting for job(s) ${jobs.join(" ")} (gate wait, ${Math.ceil(budget / 60)} min at most)`);
  const w = spawn(gate, ["wait", ...jobs, "--timeout", String(budget)], spawnOptions(repo, env));
  if (w.error) { err(`rightkit-gate: gate wait could not be started (${w.error.code ?? w.error.message}); the job(s) keep running: ${jobs.join(" ")}`); return 2; }
  if (w.stdout) out(String(w.stdout).trimEnd());
  if (w.stderr) process.stderr.write(w.stderr);
  if (w.status === 0) {
    if (heldCi) { err(`rightkit-gate: ${label}: another request's job(s) passed; this request started no CI run, so this is not a pass: ask again`); return 2; }
    out(`rightkit-gate: ${label}: pass (RustRight gate)`);
    return 0;
  }
  if (w.status === 1) return judgeFailedWait(ctx, { label, jobs });
  if (w.status === 4) {
    // `gate wait` names the jobs still unfinished on stderr; only this request's own are cancelled, and a held job never.
    const named = /still waiting on:\s*(.+)/.exec(String(w.stderr ?? ""))?.[1];
    const pending = named ? named.split(/[\s,]+/).filter(Boolean) : jobs;
    const mine = owned.filter((job) => pending.includes(job));
    err(`rightkit-gate: ${label}: not done in the ${DOOR_BUDGET_S / 60} min budget${mine.length ? `; cancelling its job(s): ${mine.join(" ")}` : owned.length ? "" : "; the job(s) belong to another request and are not cancelled"}: ${jobs.join(" ")}`);
    cancelJobs(ctx, mine);
    return 2;
  }
  err(`rightkit-gate: ${label}: gate wait exited ${w.status}`);
  return 2;
}

// `gate wait` exits 1 for any job that did not pass: cancelled, refused and unknown as well as failed. Each job's own
// status says which: a failed job is the code failing (1); anything else is not a pass and not the code's fault (2).
function judgeFailedWait(ctx, { label, jobs }) {
  const seen = jobs.map((job) => {
    const s = ctx.spawn(ctx.gate, ["status", job, "--json"], spawnOptions(ctx.repo, ctx.env));
    const body = s.error ? null : parseJson(s.stdout);
    const state = body?.status ?? body?.state;
    return { job, state: typeof state === "string" && state ? state : null };
  });
  if (seen.some((s) => s.state === "fail")) { ctx.err(`rightkit-gate: ${label}: the code failed (gate status <job> names the step): ${seen.map((s) => `${s.job} ${s.state ?? "unreadable"}`).join(", ")}`); return 1; }
  ctx.err(`rightkit-gate: ${label}: not a pass: gate wait exited 1; ${seen.map((s) => `${s.job} ${s.state ?? "unreadable"}`).join(", ")}`);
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
function waitForCiRun(reply, { stage, commit, repo, env, spawn, out, err, now, sleep, deadline, observed = null }) {
  const refuse = (why) => { err(`rightkit-gate: --to ${stage}: ${why}; this is not a pass`); return 2; };
  const d = reply?.dispatch;
  if (!d || typeof d !== "object") return refuse("the gate passed but named no CI run it started");
  const { run_id: runId, commit: sha, workflow } = d;
  if (typeof runId !== "string" || !RUN_ID.test(runId)) return refuse("the gate's start record names no run id");
  if (typeof sha !== "string" || !SHA.test(sha)) return refuse("the gate's start record names no commit");
  if (typeof workflow !== "string" || !WORKFLOW_FILE.test(workflow)) return refuse("the gate's start record names no workflow file");
  if (!Number.isSafeInteger(d.workflow_run_id) || d.workflow_run_id <= 0 || d.binding !== "refs/rightkit-gate-starts/" + runId) return refuse("the gate did not bind this request to a workflow run");
  if (reply.commit !== sha) return refuse(`CI was started for ${sha}, but the gate passed ${reply.commit}`);
  if (SHA.test(commit) && commit !== sha) return refuse(`CI was started for ${sha}, not the commit asked for (${commit})`);
  const opts = { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 26, windowsHide: true };
  const origin = spawn("git", ["-C", repo, "remote", "get-url", "origin"], opts);
  const slug = GITHUB_SLUG.exec(String(origin?.stdout ?? "").trim())?.[1];
  if (!slug) return refuse("this repository's origin is not on GitHub, so the run cannot be read");
  const label = `CI run for request ${runId} (${workflow} on ${slug})`;
  const left = () => Math.max(0, Math.round((deadline - now()) / 1000));
  if (left() === 0) return refuse(`no time is left of the ${DOOR_BUDGET_S / 60} min budget to wait for the ${label}; it was not cancelled, and asking again reads the same run`);
  out(`rightkit-gate: --to ${stage}: the gate passed and started CI${d.reused ? " earlier" : ""}; waiting for the ${label}, ${Math.ceil(left() / 60)} min at most`);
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
        if (run.id !== d.workflow_run_id || run.event !== "workflow_dispatch" || run.path !== ".github/workflows/" + workflow) return refuse("the run does not match the gate's dispatch record");
        if (run.head_sha !== sha) return refuse(`run ${run.id} carries the request id but is on ${run.head_sha}, not ${sha}`);
        // The gate starts a run once. A later attempt was started on GitHub, outside the gate (GC-T25).
        if (run.run_attempt !== 1) return refuse(`${run.html_url ?? `run ${run.id}`} is attempt ${run.run_attempt ?? "unknown"}: it was run again outside the gate, which started only the first attempt`);
        seen = run;
        if (observed) observed.ci = { id: run.id, url: run.html_url, commit: run.head_sha,
          attempt: run.run_attempt, status: run.status, conclusion: run.conclusion,
          created_at: run.created_at, run_started_at: run.run_started_at, queue_wait_seconds: queueWaitSeconds(run) };
        if (run.status === "completed") {
          const where = run.html_url ?? `run ${run.id}`;
          if (run.conclusion === "success") { out(`rightkit-gate: --to ${stage}: pass (RustRight gate, then CI ${where} concluded success)`); return 0; }
          if (run.conclusion === "failure") { err(`rightkit-gate: --to ${stage}: CI failed: ${where}`); return 1; }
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
