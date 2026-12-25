#!/usr/bin/env node
// Starts the checks of the open crates of one system, most needed first, at most 250 crates per workflow run.
//   start-checks.mjs [--dry-run] [--ref <branch>] <linux|macos|windows> <commit> <width> [name...]   (the branch defaults to main)
// Without names, the open crates are the publishable crates of the workspace at <commit> whose version the registry does not list as
// live. --dry-run prints each command; otherwise each one is started with gh.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { systemsFor } from "./check-systems.mjs";
import { liveVersions, readWorkspace, resolveCommit } from "./publish-batch.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const RUN_LIMIT = 250;
const SYSTEMS = ["linux", "macos", "windows"];
const CRATE_NAME = /^[A-Za-z0-9_-]+$/;
const REPOSITORY = "bogusyogi/rightkit";
const WORKFLOW = "publish-crate-owner.yml";
export const DEFAULT_REF = "main";
const REF_NAME = /^[A-Za-z0-9][A-Za-z0-9._/-]*$/;
const USAGE = "usage: start-checks.mjs [--dry-run] [--ref <branch>] <linux|macos|windows> <commit> <width> [name...]\n";

/** The names, most needed first: by the number of crates that need each one, directly or through others (dev needs left out); ties by name. */
export function neededFirst(workspace, names) {
  const dependents = new Map();
  for (const crate of workspace.values()) {
    for (const need of crate.needs) if (need.kind !== "dev") dependents.set(need.name, [...(dependents.get(need.name) ?? []), crate.name]);
  }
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

/** The publishable crates whose version the registry does not list as live. */
export async function openCrates(workspace, indexBase, fetchImpl) {
  const open = [];
  for (const crate of workspace.values()) {
    if (!crate.publishable || !crate.version) continue;
    if (!(await liveVersions(crate.name, indexBase, fetchImpl)).includes(crate.version)) open.push(crate.name);
  }
  return open;
}

/** The arguments of the gh command that starts the check of `names` on one system. */
export function startCommand({ system, commit, width, names, ref = DEFAULT_REF }) {
  return ["workflow", "run", WORKFLOW, "-R", REPOSITORY, "--ref", ref, "-f", `crates=${names.join(" ")}`, "-f", `commit=${commit}`, "-f", `system=${system}`, "-f", `parallel=${width}`, "-f", "check_only=true"];
}

/** The command: prints each gh command (--dry-run) or starts it and prints its answer. Returns the exit code. */
export async function main(args, { root = ROOT, indexBase = "https://index.crates.io", fetchImpl = fetch, exec = execFileSync, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  let dryRun = false;
  let ref = DEFAULT_REF;
  const rest = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--dry-run") dryRun = true;
    else if (args[i] === "--ref") { ref = args[i + 1]; i += 1; }
    else rest.push(args[i]);
  }
  const [system, commitArg, width, ...requestedNames] = rest;
  if (!SYSTEMS.includes(system) || !commitArg || !/^[1-9]\d*$/.test(width ?? "") || !REF_NAME.test(ref ?? "")) {
    err(USAGE);
    return 2;
  }
  try {
    const commit = resolveCommit(root, commitArg);
    const workspace = readWorkspace(root, commit);
    const requested = [...new Set(requestedNames.length ? requestedNames : await openCrates(workspace, indexBase, fetchImpl))];
    const unknown = requested.filter((name) => !CRATE_NAME.test(name) || !workspace.has(name));
    if (unknown.length) throw new Error(`not a crate of this workspace at ${commit}: ${unknown.join(", ")}`);
    const ordered = neededFirst(workspace, requested.filter((name) => systemsFor(name, root).includes(system)));
    const runs = [];
    for (let i = 0; i < ordered.length; i += RUN_LIMIT) runs.push(ordered.slice(i, i + RUN_LIMIT));
    out(`${system}: ${ordered.length} crates in ${runs.length} run(s)\n`);
    for (const batch of runs) {
      const command = startCommand({ system, commit, width, names: batch, ref });
      out(dryRun ? `gh ${command.join(" ")}\n` : `${String(exec("gh", command, { encoding: "utf8" })).trim()}\n`);
    }
    return 0;
  } catch (error) {
    err(`start-checks: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
