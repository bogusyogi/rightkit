#!/usr/bin/env node
// Publishes open npm packages one at a time, each after the packages it needs, through publish-npm-owner.yml. One run is open at a time:
// the run started is the one whose title and start time match, never the newest. A red or cancelled run holds that package and every
// package that needs it; the rest goes on. A version the registry already lists is skipped and named.
//   publish-npm-batch.mjs [--dry-run] <commit> <check-run-id|package>...
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { npmRegistryVersions, readNpmWorkspace } from "./publish.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const REPOSITORY = "bogusyogi/rightkit";
export const WORKFLOW = "publish-npm-owner.yml";
export const REF = "watchdog/publish-scripts";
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

const defaultGh = (args) => execFileSync("gh", args, { encoding: "utf8" });

/** Starts the publication of one package, finds that run, waits until it has ended, and returns its id and conclusion. */
async function publishOne({ unit, commit, runIds, gh, now, sleep, pollMs, pollLimit }) {
  const startedAt = now();
  gh(["workflow", "run", WORKFLOW, "-R", REPOSITORY, "--ref", REF, "-f", `package=${unit.dir}`, "-f", `commit=${commit}`, "-f", "check_only=false", "-f", `proof_runs=${runIds.join(" ")}`]);
  const wanted = `@ ${commit}: ${unit.dir}`;
  let run = null;
  for (let poll = 1; !run; poll += 1) {
    const listed = JSON.parse(gh(["run", "list", "-R", REPOSITORY, "--workflow", WORKFLOW, "--limit", "50", "--json", "databaseId,displayTitle,createdAt,status,conclusion"]));
    const found = listed.filter((item) => Date.parse(item.createdAt) >= startedAt - CLOCK_SLACK_MS && item.displayTitle.startsWith("publish-npm-owner publish ") && item.displayTitle.includes(wanted));
    if (found.length > 1) throw new Error(`${unit.name}: ${found.length} runs match "${wanted}" since the start; refusing to guess which one is this one`);
    if (found.length === 1) run = found[0];
    else if (poll >= FIND_LIMIT) throw new Error(`${unit.name}: no run titled "${wanted}" appeared after the start; nothing else is started`);
    else await sleep(pollMs);
  }
  for (let poll = 1; ; poll += 1) {
    const view = JSON.parse(gh(["run", "view", String(run.databaseId), "-R", REPOSITORY, "--json", "status,conclusion"]));
    if (view.status === "completed") return { id: run.databaseId, conclusion: view.conclusion };
    if (poll >= pollLimit) throw new Error(`${unit.name}: run ${run.databaseId} is still ${view.status} after ${pollLimit} checks; nothing else is started`);
    await sleep(pollMs);
  }
}

/** The command: prints the order and what is skipped, held or published. Returns the exit code (1 when anything is held). */
export async function main(args, { root = ROOT, fetchImpl = fetch, gh = defaultGh, now = () => Date.now(), sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), pollMs = POLL_MS, pollLimit = POLL_LIMIT, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  const dryRun = args[0] === "--dry-run";
  const [commit, ...tokens] = dryRun ? args.slice(1) : args;
  if (!/^[0-9a-f]{40}$/.test(commit ?? "") || tokens.length === 0) {
    err("usage: publish-npm-batch.mjs [--dry-run] <commit> <check-run-id|package>...\n");
    return 2;
  }
  const runIds = tokens.filter((token) => /^\d+$/.test(token));
  const names = [...new Set(tokens.filter((token) => !/^\d+$/.test(token)))];
  try {
    const units = readNpmWorkspace(root);
    const unknown = names.filter((name) => !units.has(name));
    if (unknown.length) throw new Error(`not a package of this workspace: ${unknown.join(", ")}`);
    const order = orderPackages(units, names);
    const skipped = [];
    const plan = [];
    for (const name of order) {
      const unit = units.get(name);
      if ((await npmRegistryVersions(name, fetchImpl)).has(unit.version)) skipped.push(`${name}@${unit.version}`);
      else plan.push(name);
    }
    for (const version of skipped) out(`skipped ${version}: already live\n`);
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
      const { id, conclusion } = await publishOne({ unit, commit, runIds, gh, now, sleep, pollMs, pollLimit });
      if (conclusion === "success") published.push(name);
      else held.set(name, `run ${id} ended ${conclusion}`);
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
