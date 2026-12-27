// Transitional (OD-01): `rightkit-gate` relays to the 0.6.0 `gate` verbs until callers use `gate` directly. Door stages
// preflight|check, compile, ci and ci-only map to `gate preflight`, `build`, `ci` and `remote`; the gate runs to completion
// and its exit code (0 pass, 1 code failed, 2 refused) is the door's. Only the RustRight folder's gate is run, never PATH;
// RK_GATE is honoured on hosted CI alone. Long local stages run `--detach` and `gate wait` for the budget; hosted CI calls the verb directly.
// Any flag the door does not act on is 2 with nothing started.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { MIN_GATE_VERSION } from "./gate-pin.mjs";
import { releaseStageAdvice } from "./release-stage.mjs";
import { fillGateAdmission, unfilledSealedReleases } from "../gate-admission-fill.mjs";
import { readGateStored } from "../gate-release-admission.mjs";
import { realHostPaths } from "../managed-roots.mjs";

export const GO_STAGES = Object.freeze({ preflight: "preflight", compile: "build", ci: "ci", "ci-only": "remote" });
export const SWITCHED_STAGES = Object.freeze(Object.keys(GO_STAGES));
// One budget for a long local stage, under G16's cap; `gate wait` is given what is left of it.
export const DOOR_BUDGET_S = 55 * 60;
const REFUSED_FLAGS = Object.freeze({
  "--no-broker": "the RustRight gate has no broker exception: every build goes through it",
  "--all-units-exception": "the RustRight gate checks the whole repository; there is nothing to except",
  "--worktree": "the gate builds a commit, never a working folder",
});
const RETIRED_FLAGS = Object.freeze(["--unit", "--units-file", "--changed", "--base", "--receipt-dir", "--receipt-out", "--platform", "--nonce"]);
const RETIRED_HINT = "pass --workspace <id> (a workspace id of the repository's gate.json), or every one: the gate checks only what is named";
const VALUE_FLAGS = Object.freeze(["--to", "--repo", "--commit", "--workspace", "--rule-tier"]);
const SHA = /^[0-9a-f]{40}$/;
const RUN_ID = /^[A-Za-z0-9._-]+$/;
const RUN_ID_CHAR = /[A-Za-z0-9._-]/;

const NOT_INSTALLED = "the RustRight gate is not installed on this host";
const INSTALL_HINT = "RustRight qualification-gate/INSTALL.md; PATH is not searched; nothing ran, and the old gate is not used in its place";
const MANAGED_NAME = Object.freeze({ win32: "gate.exe", darwin: "gate" });

/**
 * The one gate this host manages: Windows %LOCALAPPDATA%\RustRight\bin\gate.exe, macOS ~/Library/RustRight/bin/gate; any other
 * host has none. PATH is never searched. `RK_GATE` is honoured only on hosted CI, with GATE_HOME set, for the gate the pipeline
 * template built under RUNNER_TEMP/gate-bin. Returns { gate } or { problem }.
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
    ? path.win32.join(realHostPaths({ env, platform, home: homedir() }).localAppData, "RustRight", "bin", name)
    : path.posix.join(realHostPaths({ env, platform, home: homedir() }).home, "Library", "RustRight", "bin", name);
  return exists(candidate) ? { gate: candidate } : { problem: `${NOT_INSTALLED} (looked for ${candidate}; ${INSTALL_HINT})` };
}

const GATE_VERSION_LINE = /^simple-gate (\d+)\.(\d+)\.(\d+)(?: ([0-9a-f]{40}))?$/;
const MIN_GATE = MIN_GATE_VERSION.split(".").map(Number);

/** The located gate's version from `gate version`, held to MIN_GATE_VERSION, with its commit and file sha256. Returns { version, commit, sha256 } or { problem }. */
export function verifyManagedGate(gate, { spawn, env, readFile }) {
  const v = spawn(gate, ["version"], { env, encoding: "utf8", maxBuffer: 1 << 20, windowsHide: true, timeout: 60_000 });
  if (v?.error) return { problem: `the installed gate could not be asked its version (${v.error.code ?? v.error.message}); nothing ran` };
  const said = String(v?.stdout ?? "").trim();
  const needs = `the door needs ${MIN_GATE_VERSION} or later: upgrade it (RustRight qualification-gate/INSTALL.md); nothing ran`;
  const shown = JSON.stringify(said.replace(/[^\x20-\x7e]/g, "?").slice(0, 160));
  if (v?.status !== 0) return { problem: `the installed gate's version could not be read (gate version exited ${v?.status}, said ${shown}); ${needs}` };
  const m = GATE_VERSION_LINE.exec(said);
  if (!m) return { problem: `the installed gate is ${shown}, ${needs}` };
  const parts = m.slice(1, 4).map(Number);
  const at = parts.findIndex((n, i) => n !== MIN_GATE[i]);
  if (at >= 0 && parts[at] < MIN_GATE[at]) return { problem: `the installed gate is ${parts.join(".")}, ${needs}` };
  let bytes;
  try { bytes = readFile(gate); } catch (e) { return { problem: `the installed gate file cannot be read to be hashed (${e.code ?? e.message}); nothing ran` }; }
  return { version: parts.join("."), commit: m[4] ?? null, sha256: createHash("sha256").update(bytes).digest("hex") };
}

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

/** Every token of the command, or the first problem with it: --json and --detach, and `--flag value` or `--flag=value` for --to, --repo, --commit, --rule-tier and a repeatable --workspace. */
export function parseDoorArgs(argv) {
  const found = { workspaces: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const token = String(argv[i]);
    const eq = token.startsWith("--") ? token.indexOf("=") : -1;
    const flag = eq > 0 ? token.slice(0, eq) : token;
    if (token === "--json" || token === "--detach") {
      if (found[token.slice(2)]) return { problem: `${token} is given more than once` };
      found[token.slice(2)] = true;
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

// One line of what the gate's reply counted (`counts` of preflight.json and test.json); a reply without the numbers prints nothing.
const LOG_LINES = 40;

function summary(reply, legacy, readFile) {
  const c = reply?.counts;
  if (!Number.isInteger(c?.total)) return [];
  return [`rightkit-gate: ${legacy ? "Class A" : "Preflight"}: ${c.total} checks: ${c.pass ?? 0} pass, ${c.fail ?? 0} failed`, ...(c.fail ? unpassed(reply.checks, readFile) : [])];
}

// Every check that did not pass, by name, with the end of its log: a hosted runner's log file is gone with the runner.
function unpassed(checks, readFile) {
  return (Array.isArray(checks) ? checks : []).filter((check) => check?.status !== "pass").flatMap((check) => {
    let log = typeof check.tail === "string" ? check.tail : "";
    if (check.log) try { log = String(readFile(check.log)); } catch { /* the reply's own words stand */ }
    const last = log.trimEnd().split(/\r?\n/).filter(Boolean).slice(-LOG_LINES);
    return [`  ${check.status === "fail" ? "FAIL" : check.status ?? "unknown"} ${check.id ?? "unnamed"}${check.reason ? ` (${check.reason})` : ""}`, ...last.map((line) => `       ${line}`)];
  });
}

// A hosted job checks the whole commit and its generated command names no workspace, which the gate refuses: ask the gate for its own
// list and name them all. With no list the gate's refusal is what the job shows.
function everyWorkspace({ gate, repo, commit, spawn, env }) {
  const listed = parseJson(spawn(gate, ["preflight", repo, "--commit", commit, "--dry-run"], spawnOptions(repo, env)).stdout)?.workspaces;
  return (Array.isArray(listed) ? listed : []).map((w) => w?.id).filter((id) => typeof id === "string" && id);
}

const spawnOptions = (repo, env) => ({ cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
const exitOf = (r) => (r.status === 0 || r.status === 1 ? r.status : 2);

function runGate(argv, { cwd = process.cwd(), env = process.env, platform = process.platform, spawn = spawnSync, out = (l) => console.log(l), err = (l) => console.error(l), exists = fs.existsSync, homedir = os.homedir, readFile = fs.readFileSync, managedGate = locateManagedGate, now = Date.now, observed = null } = {}) {
  const startedAt = now();
  const stage = wantsGoGate(argv);
  if (!stage) {
    const requested = requestedStage(argv);
    const advice = releaseStageAdvice(requested);
    err(`rightkit-gate: unsupported stage${requested ? ` --to ${requested}` : ""}; use --to preflight, --to compile, --to ci, or --to ci-only${advice ? `. For --to ${requested}, ${advice}` : ""}`);
    return 2;
  }
  const parsed = parseDoorArgs(argv);
  if (parsed.problem) { err(`rightkit-gate: ${parsed.problem}`); return 2; }
  const { workspaces } = parsed;
  if (stage === "ci-only" && workspaces.length) { err("rightkit-gate: --to ci-only: the CI workflow runs the whole commit; it cannot be limited to a workspace"); return 2; }
  const tier = parsed["rule-tier"];
  if (tier && stage !== "preflight") { err(`rightkit-gate: --rule-tier is not supported by the door with --to ${stage}`); return 2; }
  if (tier === "release") { err("rightkit-gate: --rule-tier release is not supported by the door: the gate runs preflight at the compile tier; nothing ran"); return 2; }
  if (tier && tier !== "compile") { err(`rightkit-gate: --rule-tier must be compile or release, not ${JSON.stringify(tier)}`); return 2; }
  const located = managedGate({ env, platform, exists, homedir });
  if (!located.gate) { err(`rightkit-gate: ${located.problem}`); return 2; }
  const gate = located.gate;
  const repo = path.resolve(parsed.repo ?? cwd);
  const hosted = env.GITHUB_ACTIONS === "true";
  if (hosted && !env.GATE_HOME) { err("rightkit-gate: hosted CI needs GATE_HOME set to this run's own folder; nothing ran"); return 2; }
  const identity = verifyManagedGate(gate, { spawn, env, readFile });
  if (identity.problem) { err(`rightkit-gate: ${identity.problem}`); return 2; }
  if (observed) observed.identity = { engine_path: gate, engine_commit: identity.commit, engine_sha256: identity.sha256 };
  out(`rightkit-gate: the RustRight gate: commit ${identity.commit ?? "not stated"}, ${gate} sha256 ${identity.sha256}`);
  const legacy = parsed.to === "check";
  const label = `--to ${parsed.to}${workspaces.map((w) => ` --workspace ${w}`).join("")}`;
  const verb = GO_STAGES[stage];
  const long = !hosted && stage !== "preflight" && !parsed.detach;
  const args = [verb, repo, "--commit", parsed.commit ?? "HEAD", "--json"];
  const named = workspaces.length || !hosted || stage === "ci-only" ? workspaces : everyWorkspace({ gate, repo, commit: parsed.commit ?? "HEAD", spawn, env });
  for (const w of named) args.push("--workspace", w);
  if (long || parsed.detach) args.push("--detach");
  const r = spawn(gate, args, spawnOptions(repo, env));
  if (r.error) { err(`rightkit-gate: the RustRight gate could not be started (${r.error.code ?? r.error.message}); nothing ran`); return 2; }
  if (r.stderr) process.stderr.write(r.stderr);
  let reply = parseJson(r.stdout);
  let code = exitOf(r);
  if (parsed.detach || (long && code === 0)) {
    const id = reply?.run_id;
    if (code !== 0 || typeof id !== "string" || !RUN_ID.test(id)) { err(`rightkit-gate: ${label}: the gate started no run (exit ${r.status})`); return code === 1 ? 1 : 2; }
    if (observed) observed.reply = reply;
    if (parsed.detach) { out(parsed.json ? JSON.stringify(reply) : id); return 0; }
    const budget = Math.max(1, Math.ceil((startedAt + DOOR_BUDGET_S * 1000 - now()) / 1000));
    out(`rightkit-gate: ${label}: waiting for run ${id} (gate wait, ${Math.ceil(budget / 60)} min at most)`);
    const w = spawn(gate, ["wait", id, "--timeout", String(budget)], spawnOptions(repo, env));
    if (w.error) { err(`rightkit-gate: gate wait could not be started (${w.error.code ?? w.error.message}); run ${id} keeps running`); return 2; }
    if (w.stdout) out(String(w.stdout).trimEnd());
    if (w.stderr) process.stderr.write(w.stderr);
    if (w.status === 4) { err(`rightkit-gate: ${label}: run ${id} is not done in the ${DOOR_BUDGET_S / 60} min budget; not a pass (gate status ${id})`); return 2; }
    code = exitOf(w);
    const s = spawn(gate, ["status", id, "--json"], spawnOptions(repo, env));
    reply = s.error ? reply : parseJson(s.stdout) ?? reply;
  }
  if (observed) observed.reply = reply;
  for (const line of summary(reply, legacy, readFile)) out(line);
  if (code === 0) out(`rightkit-gate: ${label}: pass (RustRight gate, ${verb})`);
  else if (reply?.error) err(`rightkit-gate: ${label}: ${reply.error}`);
  if (code !== 0) err(`rightkit-gate: ${label}: ${code === 1 ? "the code failed" : "refused or not a pass"} (gate ${verb} exited ${code})`);
  return code;
}

/**
 * The door's one answer. After a compile or ci pass, a sealed app release of this repository that lacks a gateAdmission is completed
 * from `gate stored` (gate-admission-fill.mjs); a failed fill is told on stderr and never changes the gate's own exit.
 */
export function runGoDoor(argv, options = {}) {
  const parsed = parseDoorArgs(argv);
  const observed = {};
  const messages = [];
  const output = options.out ?? ((line) => console.log(line));
  const errors = options.err ?? ((line) => console.error(line));
  const execution = parsed.json ? { ...options, observed,
    out: (line) => errors(line),
    err: (line) => { messages.push(line); errors(line); },
  } : options;
  const code = runGate(argv, execution);
  if (code === 0 && !parsed.detach && (parsed.to === "compile" || parsed.to === "ci")) fillLocalAdmission(argv, execution);
  if (parsed.json && !(parsed.detach && code === 0)) {
    const reply = observed.reply && typeof observed.reply === "object" ? { ...observed.reply } : {};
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

// True when a run name carries a run id as a whole token: no character an id can contain touches it on either side
// (RightKit's ci.yml names its runs `... <id>`; app templates `... (request <id>)`, bogusyogi/rightkit#2259).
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
