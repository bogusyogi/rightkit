#!/usr/bin/env node
// Publishes open npm packages one at a time, each after the packages it needs, through publish-npm-owner.yml. One run is open at a time:
// the run started is the one whose title and start time match, never the newest. A red or cancelled run holds that package and every
// package that needs it; the rest goes on. Every package is started, even one whose version is live: the publishing job compares the
// registry's checksum with the packed file and says so. The manifests are read with git at the commit, never from the working tree.
// A failure while waiting is asked again once; a second failure, a title that never appears, or a run that never ends stops the batch:
// that package is held and no later package is started.
//   publish-npm-batch.mjs [--dry-run] [--ref <branch>] <commit> <check-run-id>... <package>...
import { execFileSync, spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { gitFile, resolveCommit } from "./publish-batch.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const REPOSITORY = "bogusyogi/rightkit";
export const WORKFLOW = "publish-npm-owner.yml";
export const DEFAULT_REF = "main";
const REF_NAME = /^[A-Za-z0-9][A-Za-z0-9._/-]*$/;
const USAGE = "usage: publish-npm-batch.mjs [--dry-run] [--ref <branch>] <commit> <check-run-id>... <package>...\n";
// GitHub's clock and this one may differ: a run created a little before the start call still counts.
const CLOCK_SLACK_MS = 5 * 60_000;
const FIND_LIMIT = 20;
const POLL_MS = 15_000;
const POLL_LIMIT = 1200;

/** The packages in an order where each comes after the requested packages it needs (dependencies, peer and optional ones). */
export function orderPackages(units, names) {
  const wanted = new Set(names);
  const order = [];
  const state = new Map();
  const visit = (name, trail) => {
    if (state.get(name) === "done") return;
    if (state.get(name) === "open") throw new Error(`cycle among the packages: ${[...trail, name].join(" -> ")}`);
    state.set(name, "open");
    for (const dep of units.get(name).deps) if (wanted.has(dep.name)) visit(dep.name, [...trail, name]);
    state.set(name, "done");
    order.push(name);
  };
  for (const name of [...names].sort()) visit(name, []);
  return order;
}

/** The npm packages of one commit, read with git: Map name -> { name, version, dir, private, deps } with dir "packages/<folder>". */
export function readNpmAt(root, commit) {
  const listed = spawnSync("git", ["-C", root, "ls-tree", "--name-only", "-d", commit, "packages/"], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (listed.status !== 0) throw new Error(`git ls-tree ${commit} packages/ failed: ${String(listed.stderr).trim().slice(0, 300)}`);
  const units = new Map();
  for (const dir of listed.stdout.split("\n").filter(Boolean)) {
    const text = gitFile(root, commit, `${dir}/package.json`);
    if (text === null) continue;
    const manifest = JSON.parse(text);
    if (!manifest?.name) continue;
    const deps = [];
    for (const kind of ["dependencies", "optionalDependencies", "peerDependencies"]) {
      for (const [name, spec] of Object.entries(manifest[kind] ?? {})) deps.push({ name, spec, kind });
    }
    units.set(manifest.name, { name: manifest.name, version: manifest.version ?? "", dir, private: manifest.private === true, deps });
  }
  return units;
}

const defaultGh = (args) => execFileSync("gh", args, { encoding: "utf8" });
const firstLine = (error) => String(error.message).split("\n")[0];

/** A gh call made while waiting: a failure is asked again once after a pause; a second failure stops the batch. */
async function askGh(gh, args, { sleep, pollMs }) {
  try {
    return gh(args);
  } catch (first) {
    await sleep(pollMs);
    try {
      return gh(args);
    } catch (second) {
      throw new Error(`gh failed twice on ${args[0]} ${args[1]} (${firstLine(first)}; ${firstLine(second)}); the run is not followed further`);
    }
  }
}

/** Starts the publication of one package, finds that run, waits until it has ended, and returns its id and conclusion. */
async function publishOne({ unit, commit, runIds, ref, gh, now, sleep, pollMs, pollLimit }) {
  const startedAt = now();
  // A failure of the start itself is not retried: the run may have started, and a second start would publish twice.
  gh(["workflow", "run", WORKFLOW, "-R", REPOSITORY, "--ref", ref, "-f", `package=${unit.dir}`, "-f", `commit=${commit}`, "-f", "check_only=false", "-f", `proof_runs=${runIds.join(" ")}`]);
  // The whole title, exactly: a package "packages/ab" has a title that starts like "packages/a" and must never match it.
  const title = `publish-npm-owner publish @ ${commit}: ${unit.dir}`;
  let run = null;
  for (let poll = 1; !run; poll += 1) {
    const listed = JSON.parse(await askGh(gh, ["run", "list", "-R", REPOSITORY, "--workflow", WORKFLOW, "--limit", "100", "--json", "databaseId,displayTitle,createdAt,status,conclusion"], { sleep, pollMs }));
    const found = listed.filter((item) => Date.parse(item.createdAt) >= startedAt - CLOCK_SLACK_MS && item.displayTitle === title);
    if (found.length > 1) throw new Error(`${found.length} runs are titled "${title}" since the start; refusing to guess which one is this one`);
    if (found.length === 1) run = found[0];
    else if (poll >= FIND_LIMIT) throw new Error(`no run titled "${title}" appeared within ${FIND_LIMIT} checks; it may still start, and nothing else is started`);
    else await sleep(pollMs);
  }
  for (let poll = 1; ; poll += 1) {
    const view = JSON.parse(await askGh(gh, ["run", "view", String(run.databaseId), "-R", REPOSITORY, "--json", "status,conclusion"], { sleep, pollMs }));
    if (view.status === "completed") return { id: run.databaseId, conclusion: view.conclusion };
    if (poll >= pollLimit) throw new Error(`run ${run.databaseId} is still ${view.status} after ${pollLimit} checks; nothing else is started`);
    await sleep(pollMs);
  }
}

/** The command: prints the order and what is held or published. Returns the exit code (1 when anything is held). */
export async function main(args, { root = ROOT, gh = defaultGh, now = () => Date.now(), sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), pollMs = POLL_MS, pollLimit = POLL_LIMIT, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  let dryRun = false;
  let ref = DEFAULT_REF;
  const rest = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--dry-run") dryRun = true;
    else if (args[i] === "--ref") { ref = args[i + 1]; i += 1; }
    else rest.push(args[i]);
  }
  const [commit, ...tokens] = rest;
  const runIds = tokens.filter((token) => /^\d+$/.test(token));
  const names = [...new Set(tokens.filter((token) => !/^\d+$/.test(token)))];
  if (!/^[0-9a-f]{40}$/.test(commit ?? "") || !REF_NAME.test(ref ?? "") || runIds.length === 0 || names.length === 0) {
    err(USAGE);
    return 2;
  }
  try {
    const sha = resolveCommit(root, commit);
    const units = readNpmAt(root, sha);
    const unknown = names.filter((name) => !units.has(name));
    if (unknown.length) throw new Error(`not a package of this workspace at ${sha}: ${unknown.join(", ")}`);
    const plan = orderPackages(units, names);
    out(`order: ${plan.join(" ") || "none"}\n`);
    if (dryRun) {
      out("dry run: starts nothing\n");
      return 0;
    }
    const held = new Map();
    const published = [];
    for (const name of plan) {
      const unit = units.get(name);
      const blocker = unit.deps.map((dep) => dep.name).find((dep) => names.includes(dep) && held.has(dep));
      if (blocker) { held.set(name, `needs ${blocker}, which is held`); continue; }
      let outcome;
      try {
        outcome = await publishOne({ unit, commit, runIds, ref, gh, now, sleep, pollMs, pollLimit });
      } catch (error) {
        held.set(name, error.message);
        for (const later of plan.slice(plan.indexOf(name) + 1)) held.set(later, `not started: ${name} could not be followed`);
        break;
      }
      if (outcome.conclusion === "success") published.push(name);
      else held.set(name, `run ${outcome.id} ended ${outcome.conclusion}`);
    }
    for (const [name, reason] of held) out(`held ${name}: ${reason}\n`);
    out(`published: ${published.join(" ") || "none"}\n`);
    return held.size ? 1 : 0;
  } catch (error) {
    err(`publish-npm-batch: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
