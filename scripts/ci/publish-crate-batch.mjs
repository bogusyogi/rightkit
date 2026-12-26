#!/usr/bin/env node
// Publishes crates in as few runs of publish-crate-owner.yml as their needs allow, from main. A crate is ready when it has a passed check on
// every system it is written for and crates.io lists every workspace crate it needs. All ready crates go out together, up to 20 side by
// side; when a run ends, the crates it unblocked are ready. New names go in runs of their own beside the others, at the pace crates.io takes.
// A crate whose run ended without it live is not started again: it and the crates that need it are named at the end, and the exit code is 1.
// Started again, the command goes on from what crates.io lists; it starts nothing while a publishing run it did not start has not ended.
// Run it from a checkout whose crates are the commit's: it refuses any other.
//   publish-crate-batch.mjs [--dry-run] <commit> [crate...]     without names: every publishable crate whose version is not live
// --dry-run prints the runs in order, as if each one passed, and starts nothing.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { systemsFor } from "./check-systems.mjs";
import { knownRed, liveVersions, NEW_NAME_BURST, NEW_NAME_INTERVAL, readWorkspace, resolveCommit } from "./publish-batch.mjs";
import { satisfies } from "./publish.mjs";
import { checkedRuns, verdict } from "./start-checks.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const REPOSITORY = "bogusyogi/rightkit";
const USAGE = "usage: publish-crate-batch.mjs [--dry-run] <commit> [crate...]\n";
const WIDTH = 20;
const POLL_MS = 30_000;
const RUN_LIMIT_MS = 5 * 60 * 60_000;
const MINUTE = 60_000;
// crates.io's limits per account: how many uploads at once, then one more every so many minutes.
const LIMITS = { update: { burst: 30, every: 1 }, fresh: { burst: NEW_NAME_BURST, every: NEW_NAME_INTERVAL } };

/** How many uploads crates.io takes at `at`, after `taken` ([{ at, count }], oldest first). */
export function allowance({ burst, every }, taken, at) {
  let tokens = burst;
  let last = taken[0]?.at ?? at;
  for (const { at: when, count } of taken) {
    tokens = Math.min(burst, tokens + (when - last) / (every * MINUTE)) - count;
    last = when;
  }
  return Math.max(0, Math.floor(Math.min(burst, tokens + (at - last) / (every * MINUTE)) + 1e-9));
}

/** The workspace crates a crate waits for: the needs with a version (cargo drops a dev need without one) that no live version satisfies. */
export function waitsFor(crate, live) {
  const met = (need) => (live.get(need.name) ?? []).some((version) => { try { return satisfies(version, need.req, "cargo"); } catch { return false; } });
  return [...new Set(crate.needs.filter((need) => need.name !== crate.name && need.req !== null && !met(need)).map((need) => need.name))];
}

/** The publishing runs that have not ended, other than `own`: a second start beside one would queue the same crates again. */
export function otherPublishing(exec, own) {
  const listed = JSON.parse(exec("gh", ["run", "list", "-R", REPOSITORY, "--workflow", "publish-crate-owner.yml", "--limit", "500", "--json", "databaseId,displayTitle,status"]));
  return listed.filter((run) => run.status !== "completed" && !run.displayTitle.startsWith("publish-crate-owner check @ ") && !own.includes(String(run.databaseId))).map((run) => run.databaseId);
}

/** Refuses a checkout whose crates or gate settings are not the commit's: the systems a crate needs are read from its files. */
function requireSameCrates(root, commit) {
  const git = (...args) => execFileSync("git", ["-C", root, ...args, "--", "crates", "ci/gate.config.json"], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true }).split("\n").filter(Boolean);
  const files = [...git("diff", "--name-only", "--no-renames", commit), ...git("ls-files", "--others", "--exclude-standard")];
  if (files.length) throw new Error(`this checkout's crates are not those of ${commit} (${files.slice(0, 3).join(", ")}${files.length > 3 ? ` and ${files.length - 3} more` : ""}): run the command from a checkout of that commit`);
}

export async function main(args, { root = ROOT, indexBase = "https://index.crates.io", fetchImpl = fetch, exec = (file, argv) => execFileSync(file, argv, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true }), now = () => Date.now(), sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  const dryRun = args.includes("--dry-run");
  const [commitArg, ...names] = args.filter((arg) => arg !== "--dry-run");
  if (!commitArg || [commitArg, ...names].some((arg) => arg.startsWith("-"))) { err(USAGE); return 2; }
  try {
    const commit = resolveCommit(root, commitArg);
    requireSameCrates(root, commit);
    const workspace = readWorkspace(root, commit);
    const unknown = names.filter((name) => !workspace.get(name)?.publishable);
    if (unknown.length) throw new Error(`not a publishable crate at ${commit}: ${unknown.join(", ")}`);
    const live = new Map();
    const refresh = async (crates) => { for (const versions of await inTens(crates, async (name) => [name, await liveVersions(name, indexBase, fetchImpl)])) live.set(...versions); };
    await refresh([...workspace.keys()]);
    const isLive = (name) => live.get(name).includes(workspace.get(name).version);
    const open = new Set((names.length ? names : [...workspace.keys()].filter((name) => workspace.get(name).publishable && workspace.get(name).version)).filter((name) => !isLive(name)));
    const held = new Map();
    const hold = (name, reason) => { open.delete(name); held.set(name, reason); };
    const found = checkedRuns(root, commit, exec);
    const proof = new Map();
    for (const name of [...open]) {
      const red = knownRed(root, commit, name);
      const results = systemsFor(name, root).map((system) => ({ system, ...verdict(found.get(`crate:${name}|${system}`), false) }));
      const missing = results.filter((result) => result.id === undefined).map(({ system, reason }) => `${system}${reason ? ` (${reason})` : ""}`);
      if (red) hold(name, `listed in ci/known-red.json under ${red.system}`);
      else if (results.length === 0 || missing.length) hold(name, `no passed check on ${missing.join(", ") || "any system"}`);
      else proof.set(name, results.map((result) => result.id));
    }
    out(`${open.size} crates to publish, ${held.size} held\n`);

    const running = { update: null, fresh: null };
    const taken = { update: [], fresh: [] };
    const clock = { at: now() };
    const time = () => (dryRun ? clock.at : now());
    let started = 0;
    while (open.size || running.update || running.fresh) {
      const busy = new Set(Object.values(running).flatMap((run) => run?.crates ?? []));
      const ready = [...open].filter((name) => !busy.has(name) && waitsFor(workspace.get(name), live).length === 0).sort();
      let waiting = false;
      for (const kind of ["update", "fresh"]) {
        const mine = ready.filter((name) => (live.get(name).length === 0) === (kind === "fresh"));
        if (running[kind] || mine.length === 0) continue;
        const crates = mine.slice(0, allowance(LIMITS[kind], taken[kind], time()));
        if (crates.length === 0) { waiting = true; continue; }
        const runs = [...new Set(crates.flatMap((name) => proof.get(name)))];
        const command = ["workflow", "run", "publish-crate-owner.yml", "-R", REPOSITORY, "--ref", "main", "-f", `crates=${crates.join(" ")}`, "-f", `commit=${commit}`, "-f", `proof_runs=${runs.join(" ")}`, "-f", `parallel=${WIDTH}`, "-f", `new_names=${kind === "fresh"}`];
        const others = otherPublishing(exec, Object.values(running).filter((run) => run?.id).map((run) => run.id));
        if (others.length && !dryRun) throw new Error(`publishing run ${others.join(", ")} has not ended; nothing more is started. Start this command again when it has`);
        if (others.length && started === 0) out(`note: publishing run ${others.join(", ")} has not ended; without --dry-run nothing would start\n`);
        started += 1;
        out(`run ${started}, ${kind === "fresh" ? "new names" : "updates"} (${crates.length}): ${crates.join(" ")}\n`);
        let id = null;
        if (!dryRun) {
          const answer = String(exec("gh", command));
          id = /\/actions\/runs\/(\d+)/.exec(answer)?.[1];
          if (!id) throw new Error(`gh started a run without naming it (${JSON.stringify(answer.trim().slice(0, 200))}): look at the workflow's runs before starting again`);
          out(`  https://github.com/${REPOSITORY}/actions/runs/${id}\n`);
        }
        taken[kind].push({ at: time(), count: crates.length });
        running[kind] = { id, crates, since: time() };
      }
      if (!running.update && !running.fresh && !waiting) break;
      if (dryRun) {
        for (const kind of ["update", "fresh"]) {
          for (const name of running[kind]?.crates ?? []) { open.delete(name); live.set(name, [...live.get(name), workspace.get(name).version]); }
          running[kind] = null;
        }
        clock.at += MINUTE;
        continue;
      }
      await sleep(POLL_MS);
      for (const kind of ["update", "fresh"]) {
        const run = running[kind];
        if (!run) continue;
        const { status, conclusion } = await viewRun(exec, run.id, sleep);
        if (status !== "completed") {
          if (time() - run.since > RUN_LIMIT_MS) throw new Error(`run ${run.id} has not ended in five hours; nothing more is started`);
          continue;
        }
        running[kind] = null;
        await refresh(run.crates);
        // The index is a copy that can lag behind an upload: a crate it does not show yet is looked at again before it counts as failed.
        for (let look = 0; look < 6 && conclusion === "success" && !run.crates.every(isLive); look += 1) { await sleep(POLL_MS); await refresh(run.crates.filter((name) => !isLive(name))); }
        for (const name of run.crates) {
          if (isLive(name)) open.delete(name);
          else hold(name, `not live after run ${run.id} (${conclusion})`);
        }
        out(`run ${run.id} is ${conclusion}: ${run.crates.filter(isLive).length} of ${run.crates.length} live, ${open.size} to go\n`);
      }
    }
    for (const name of [...open].sort()) hold(name, `waits for ${waitsFor(workspace.get(name), live).join(", ")}`);
    for (const [name, reason] of held) out(`held: ${name}: ${reason}\n`);
    if (dryRun) out(`dry run: ${started} runs, nothing started\n`);
    return held.size ? 1 : 0;
  } catch (error) {
    err(`publish-crate-batch: ${error.message}\n`);
    return 1;
  }
}

/** The run's status; a failed request is asked again twice, as the wait lasts hours. */
async function viewRun(exec, id, sleep) {
  for (let tries = 0; ; tries += 1) {
    try { return JSON.parse(exec("gh", ["run", "view", id, "-R", REPOSITORY, "--json", "status,conclusion"])); } catch (error) {
      if (tries === 2) throw error;
      await sleep(POLL_MS);
    }
  }
}

/** `fn` over the list, ten at a time, in order. */
async function inTens(list, fn) {
  const results = [];
  for (let i = 0; i < list.length; i += 10) results.push(...await Promise.all(list.slice(i, i + 10).map(fn)));
  return results;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
