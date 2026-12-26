#!/usr/bin/env node
// Starts the checks that a publication needs, and lists the ids of the ones that passed.
//   start-checks.mjs [--dry-run] [--ref <branch>] [--not-a-proof] [--mac-runner <macos-15|macos-26>] [--solo] <linux|macos|windows> <commit> <width> [name...]
//       the open crates of one system, most needed first, at most 250 crates per workflow run. Without names the open crates are the
//       publishable crates whose version the registry does not list as live.
//   start-checks.mjs [--dry-run] [--ref <branch>] [--not-a-proof] [--mac-runner <macos-15|macos-26>] npm <commit> [package...]
//       one publish-npm-owner check run per package and per system npmSystemsFor names. Without names the open packages are the public
//       @rightkit packages whose version the registry does not list as live.
//   start-checks.mjs [--accept-older] --runs <commit>
//       the ids of the passed check runs of <commit>, in the form proof_runs takes, and the names that still lack a passed check. Only runs
//       whose scripts and check workflow equal the commit's are read. For each crate or package and system the newest such run decides: a
//       newer red or cancelled run hides an older pass, which then counts as missing (named with both ids) unless --accept-older is given.
// Small crates share a machine (check-batches.mjs); --solo gives every crate its own, and is needed
// with a --ref whose workflow has no batch input: GitHub refuses an input that the workflow does not declare.
// --mac-runner chooses the runner of the macos checks (the workflows' default is macos-26); it is passed for the macos system only.
// The checks are started from --ref (default main; the branch that IS the commit when it is a candidate). A check counts as proof only
// when that branch's scripts/ci and check workflow equal the commit's: otherwise the start names the differing files and refuses, unless
// --not-a-proof is given. --dry-run prints each gh command and starts nothing.
import { execFileSync, spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { npmSystemsFor, systemsFor } from "./check-systems.mjs";
import { liveVersions, readWorkspace, resolveCommit } from "./publish-batch.mjs";
import { checkResults } from "./publish-proof.mjs";
import { npmRegistryVersions } from "./publish.mjs";
import { readNpmAt } from "./publish-npm-batch.mjs";
import { npmStartDifferences } from "./publish-npm-proof.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const RUN_LIMIT = 250;
const SYSTEMS = ["linux", "macos", "windows"];
const MAC_RUNNERS = ["macos-15", "macos-26"];
const CRATE_NAME = /^[A-Za-z0-9_-]+$/;
const REPOSITORY = "bogusyogi/rightkit";
const CRATE_WORKFLOW = "publish-crate-owner.yml";
const CRATE_WORKFLOW_PATH = `.github/workflows/${CRATE_WORKFLOW}`;
const NPM_WORKFLOW = "publish-npm-owner.yml";
const NPM_WORKFLOW_PATH = `.github/workflows/${NPM_WORKFLOW}`;
export const DEFAULT_REF = "main";
const REF_NAME = /^[A-Za-z0-9][A-Za-z0-9._/-]*$/;
const NPM_JOB = /^check \((packages\/[^,)]+)(?:, (macos|windows))?\)$/;
const RUN_LIST_LIMIT = 500;
const USAGE = [
  "usage: start-checks.mjs [--dry-run] [--ref <branch>] [--not-a-proof] [--mac-runner <macos-15|macos-26>] [--solo] <linux|macos|windows> <commit> <width> [name...]",
  "       start-checks.mjs [--dry-run] [--ref <branch>] [--not-a-proof] [--mac-runner <macos-15|macos-26>] npm <commit> [package...]",
  "       start-checks.mjs [--accept-older] --runs <commit>",
  "",
].join("\n");

/** Orders names so that the most needed come first: by the number of names that need each one, directly or through others; ties by name. */
export function mostNeededFirst(dependents, names) {
  const above = (name) => {
    const seen = new Set();
    const stack = [name];
    while (stack.length) {
      const current = stack.pop();
      for (const next of dependents.get(current) ?? []) {
        if (!seen.has(next)) { seen.add(next); stack.push(next); }
      }
    }
    return seen.size;
  };
  return names
    .map((name) => [name, above(name)])
    .sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0))
    .map(([name]) => name);
}

/** The crates in the order they are started: most needed first (dev needs left out). */
export function neededFirst(workspace, names) {
  const dependents = new Map();
  for (const crate of workspace.values()) {
    for (const need of crate.needs) if (need.kind !== "dev") dependents.set(need.name, [...(dependents.get(need.name) ?? []), crate.name]);
  }
  return mostNeededFirst(dependents, names);
}

/** The npm packages in the order they are started: most needed first (every kind of dependency counts). */
export function npmNeededFirst(units, names) {
  const dependents = new Map();
  for (const unit of units.values()) {
    for (const dep of unit.deps) dependents.set(dep.name, [...(dependents.get(dep.name) ?? []), unit.name]);
  }
  return mostNeededFirst(dependents, names);
}

/** The publishable crates whose version the registry does not list as live. */
export async function openCrates(workspace, indexBase, fetchImpl) {
  const open = [];
  for (const crate of workspace.values()) {
    if (!crate.publishable || !crate.version) continue;
    if (!(await liveVersions(crate.name, indexBase, fetchImpl)).includes(crate.version)) open.push(crate.name);
  }
  return open;
}

/** The public @rightkit packages whose version the registry does not list as live. */
export async function openPackages(units, fetchImpl) {
  const open = [];
  for (const unit of units.values()) {
    if (!unit.name.startsWith("@rightkit/") || unit.private || !unit.version) continue;
    if (!(await npmRegistryVersions(unit.name, fetchImpl)).has(unit.version)) open.push(unit.name);
  }
  return open;
}

/** The mac_runner argument of a macos start: passed for the macos system only, and only when a runner was chosen. */
function macRunnerArgs(system, macRunner) {
  return system === "macos" && macRunner !== undefined ? ["-f", `mac_runner=${macRunner}`] : [];
}

/** The arguments of the gh command that starts the check of `names` on one system. */
export function startCommand({ system, commit, width, names, ref = DEFAULT_REF, macRunner, batch = true }) {
  return ["workflow", "run", CRATE_WORKFLOW, "-R", REPOSITORY, "--ref", ref, "-f", `crates=${names.join(" ")}`, "-f", `commit=${commit}`, "-f", `system=${system}`, "-f", `parallel=${width}`, "-f", "check_only=true", ...(batch ? ["-f", "batch=true"] : []), ...macRunnerArgs(system, macRunner)];
}

/** The arguments of the gh command that starts one npm package's check on one system. */
export function npmStartCommand({ system, commit, dir, ref = DEFAULT_REF, macRunner, notAProof }) {
  return ["workflow", "run", NPM_WORKFLOW, "-R", REPOSITORY, "--ref", ref, "-f", `package=${dir}`, "-f", `commit=${commit}`, "-f", `system=${system}`, "-f", "check_only=true", ...macRunnerArgs(system, macRunner), ...(notAProof ? ["-f", "not_a_proof=true"] : [])];
}

function parseArgs(args) {
  const options = { dryRun: false, ref: DEFAULT_REF, notAProof: false, runs: false, acceptOlder: false, solo: false, macRunner: undefined };
  const rest = [];
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--dry-run") options.dryRun = true;
    else if (arg === "--not-a-proof") options.notAProof = true;
    else if (arg === "--accept-older") options.acceptOlder = true;
    else if (arg === "--solo") options.solo = true;
    else if (arg === "--runs") options.runs = true;
    else if (arg === "--ref") { options.ref = args[i + 1]; i += 1; }
    else if (arg === "--mac-runner") { options.macRunner = args[i + 1] ?? ""; i += 1; }
    else rest.push(arg);
  }
  return { ...options, rest };
}

/** The commit that a branch names: origin/<branch> when this checkout has it, else the local branch. */
function branchHead(root, ref) {
  for (const candidate of [`origin/${ref}`, ref]) {
    const result = spawnSync("git", ["-C", root, "rev-parse", "--verify", "--quiet", `${candidate}^{commit}`], { windowsHide: true, encoding: "utf8" });
    if (result.status === 0) return result.stdout.trim();
  }
  throw new Error(`no branch named ${ref} (looked for origin/${ref} and ${ref})`);
}

/** The files that make a check at `head` differ from `commit` in what decides proof: scripts/ci and the check's own workflow. */
export function proofDifferences(root, head, commit, workflowPath) {
  const result = spawnSync("git", ["-C", root, "diff", "--name-only", "--no-renames", head, commit, "--", "scripts/ci", workflowPath], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true });
  if (result.status !== 0) throw new Error(`git diff ${head} ${commit} failed: ${String(result.stderr).trim().slice(0, 300)}`);
  return result.stdout.split("\n").filter(Boolean);
}

/** Says what would not count as proof, and returns whether the start may go on: nothing differs, --not-a-proof is given, or it is a dry run. */
function proofGate({ root, ref, head = branchHead(root, ref), commit, workflowPath, dirs, dryRun, notAProof, out, err }) {
  const differing = dirs ? npmStartDifferences(root, head, commit, dirs) : proofDifferences(root, head, commit, workflowPath);
  for (const file of differing) out(`these checks will not count as proof: ${file} differs (${ref} is not ${commit.slice(0, 12)})\n`);
  if (differing.length === 0 || dryRun || notAProof) return true;
  err(`not started: the checks would not count as proof; use --ref with a branch at ${commit.slice(0, 12)}, or pass --not-a-proof\n`);
  return false;
}

/** Starts or prints each gh command; returns after every command is done. */
function emit(commands, { dryRun, exec, out }) {
  for (const command of commands) {
    out(dryRun ? `gh ${command.join(" ")}\n` : `${String(exec("gh", command)).trim()}\n`);
  }
}

async function crateStart({ root, commitArg, width, names, system, dryRun, ref, notAProof, macRunner, solo, indexBase, fetchImpl, exec, out, err }) {
  const commit = resolveCommit(root, commitArg);
  const workspace = readWorkspace(root, commit);
  const requested = [...new Set(names.length ? names : await openCrates(workspace, indexBase, fetchImpl))];
  const unknown = requested.filter((name) => !CRATE_NAME.test(name) || !workspace.has(name));
  if (unknown.length) throw new Error(`not a crate of this workspace at ${commit}: ${unknown.join(", ")}`);
  const ordered = neededFirst(workspace, requested.filter((name) => systemsFor(name, root).includes(system)));
  if (!proofGate({ root, ref, commit, workflowPath: CRATE_WORKFLOW_PATH, dryRun, notAProof, out, err })) return 1;
  const runs = [];
  for (let i = 0; i < ordered.length; i += RUN_LIMIT) runs.push(ordered.slice(i, i + RUN_LIMIT));
  out(`${system}: ${ordered.length} crates in ${runs.length} run(s)\n`);
  emit(runs.map((batch) => startCommand({ system, commit, width, names: batch, ref, macRunner, batch: !solo })), { dryRun, exec, out });
  return 0;
}

async function npmStart({ root, commitArg, names, dryRun, ref, notAProof, macRunner, fetchImpl, exec, out, err }) {
  const commit = resolveCommit(root, commitArg);
  const units = readNpmAt(root, commit);
  const requested = [...new Set(names.length ? names : await openPackages(units, fetchImpl))];
  const unknown = requested.filter((name) => !units.has(name));
  if (unknown.length) throw new Error(`not a package of this workspace at ${commit}: ${unknown.join(", ")}`);
  const ordered = npmNeededFirst(units, requested);
  const dirs = ordered.map((name) => units.get(name).dir);
  const head = branchHead(root, ref);
  if (!proofGate({ root, ref, head, commit, dirs, dryRun, notAProof, out, err })) return 1;
  // Older dispatch refs have no guard and reject unknown inputs. Probe the selected revision, never the checkout.
  const diagnostic = notAProof && execFileSync("git", ["-C", root, "show", `${head}:${NPM_WORKFLOW_PATH}`],
    { encoding: "utf8", windowsHide: true }).includes("inputs.not_a_proof");
  const commands = [];
  for (const name of ordered) {
    const unit = units.get(name);
    for (const system of npmSystemsFor(path.basename(unit.dir), root)) commands.push(npmStartCommand({ system, commit, dir: unit.dir, ref, macRunner, notAProof: diagnostic }));
  }
  out(`npm: ${commands.length} runs for ${ordered.length} packages\n`);
  emit(commands, { dryRun, exec, out });
  return 0;
}

/**
 * The completed check runs of one commit that would count as proof, read per crate or package and system: Map "<key>|<system>" ->
 * { newest: { id, conclusion } (the newest run with that job), passed: the newest run id whose job passed, or null }. A run counts only
 * when its scripts/ci and check workflow equal the commit's; a run that cannot be compared (its head is not in this checkout) does not count.
 */
export function checkedRuns(root, commit, exec) {
  const found = new Map();
  for (const [workflow, workflowPath, kind] of [[CRATE_WORKFLOW, CRATE_WORKFLOW_PATH, "crate"], [NPM_WORKFLOW, NPM_WORKFLOW_PATH, "npm"]]) {
    const listed = JSON.parse(exec("gh", ["run", "list", "-R", REPOSITORY, "--workflow", workflow, "--limit", String(RUN_LIST_LIMIT), "--json", "databaseId,displayTitle,createdAt,headSha,status,conclusion"]));
    const prefix = `publish-${kind}-owner check @ ${commit}: `;
    const own = listed.filter((run) => run.displayTitle.startsWith(prefix) && run.status === "completed").sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt));
    for (const run of own) {
      const dir = run.displayTitle.slice(prefix.length);
      let counts = false;
      try {
        counts = kind === "npm"
          ? npmStartDifferences(root, run.headSha, commit, [dir]).length === 0
          : proofDifferences(root, run.headSha, commit, workflowPath).length === 0;
      } catch {
        counts = false;
      }
      if (!counts) continue;
      const jobs = JSON.parse(exec("gh", ["run", "view", String(run.databaseId), "-R", REPOSITORY, "--json", "jobs"])).jobs ?? [];
      const results = kind === "crate"
        ? jobs.flatMap(checkResults).map(({ crate, system, conclusion }) => ({ key: `crate:${crate}`, system, conclusion }))
        : jobs.flatMap((job) => {
          const match = NPM_JOB.exec(job.name);
          return match && match[1] === dir ? [{ key: `npm:${dir}`, system: match[2] ?? "linux", conclusion: job.conclusion }] : [];
        });
      for (const { key, system, conclusion } of results) {
        const slot = found.get(`${key}|${system}`) ?? { newest: null, passed: null };
        slot.newest ??= { id: run.databaseId, conclusion };
        if (conclusion === "success" && slot.passed === null) slot.passed = run.databaseId;
        found.set(`${key}|${system}`, slot);
      }
    }
  }
  return found;
}

/** The verdict for one crate or package and system: { id } when it counts, else { reason } (empty when nothing ran). */
export function verdict(slot, acceptOlder) {
  if (!slot || !slot.newest) return { reason: "" };
  if (slot.newest.conclusion === "success") return { id: slot.newest.id };
  if (slot.passed !== null && acceptOlder) return { id: slot.passed };
  if (slot.passed !== null) return { reason: `passed in ${slot.passed}, but ${slot.newest.id} is ${slot.newest.conclusion}` };
  return { reason: `${slot.newest.id} is ${slot.newest.conclusion}` };
}

async function runsReport({ root, commitArg, exec, out, acceptOlder }) {
  const commit = resolveCommit(root, commitArg);
  const wanted = new Map();
  const workspace = readWorkspace(root, commit);
  for (const crate of workspace.values()) if (crate.publishable) wanted.set(`crate:${crate.name}`, systemsFor(crate.name, root));
  const units = readNpmAt(root, commit);
  for (const unit of units.values()) {
    if (unit.name.startsWith("@rightkit/") && !unit.private) wanted.set(`npm:${unit.dir}`, npmSystemsFor(path.basename(unit.dir), root));
  }
  const found = checkedRuns(root, commit, exec);
  const ids = new Set();
  const missing = [];
  for (const [key, systems] of wanted) {
    for (const system of systems) {
      const result = verdict(found.get(`${key}|${system}`), acceptOlder);
      if (result.id !== undefined) ids.add(result.id);
      else missing.push(`${key} (${system})${result.reason ? `: ${result.reason}` : ""}`);
    }
  }
  out(`runs: ${[...ids].join(" ") || "none"}\n`);
  if (missing.length === 0) out("missing: none\n");
  for (const line of missing) out(`missing: ${line}\n`);
  return 0;
}

/** The command: prints each gh command (--dry-run) or starts it and prints its answer, or lists the passed runs. Returns the exit code. */
export async function main(args, { root = ROOT, indexBase = "https://index.crates.io", fetchImpl = fetch, exec = (file, argv) => execFileSync(file, argv, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true }), out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  const { dryRun, ref, notAProof, runs, rest, acceptOlder, macRunner, solo } = parseArgs(args);
  if (!REF_NAME.test(ref ?? "")) { err(USAGE); return 2; }
  if (macRunner !== undefined && !MAC_RUNNERS.includes(macRunner)) { err(`${USAGE}--mac-runner takes ${MAC_RUNNERS.join(" or ")}\n`); return 2; }
  // --mac-runner belongs to macos checks only: the npm mode passes it for its macos commands; a crate mode of another system, or --runs, refuses.
  if (macRunner !== undefined && (runs || (rest[0] !== "npm" && rest[0] !== "macos"))) { err(`${USAGE}--mac-runner applies to macos checks only\n`); return 2; }
  try {
    if (runs) {
      if (rest.length !== 1) { err(USAGE); return 2; }
      return await runsReport({ root, commitArg: rest[0], exec, out, acceptOlder });
    }
    if (rest[0] === "npm") {
      const [, commitArg, ...names] = rest;
      if (!commitArg) { err(USAGE); return 2; }
      return await npmStart({ root, commitArg, names, dryRun, ref, notAProof, macRunner, fetchImpl, exec, out, err });
    }
    const [system, commitArg, width, ...names] = rest;
    if (!SYSTEMS.includes(system) || !commitArg || !/^[1-9]\d*$/.test(width ?? "")) { err(USAGE); return 2; }
    return await crateStart({ root, commitArg, width, names, system, dryRun, ref, notAProof, macRunner, solo, indexBase, fetchImpl, exec, out, err });
  } catch (error) {
    err(`start-checks: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
