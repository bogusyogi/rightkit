#!/usr/bin/env node
// Waits for check runs on GitHub, and stops at once when a job has worked over 10 minutes: Adrian's limit of 22 December 2026, which Gate
// flags for a build on this machine (rustright qualification-gate/src/stages.go flagsOf) and nothing flagged for a hosted check.
//   watch-checks.mjs <run id>...     exit 0: all passed; 1: one did not pass, or could not be read; 3: a job is over the limit
// It asks once every 3 minutes per run.
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export const LIMIT_MINUTES = 10;
const EVERY_MS = 3 * 60_000;

/** What is to be said of one run (`gh run view --json status,conclusion,jobs`) at the time `now`. */
export function reading(run, now) {
  const over = (run.jobs ?? []).filter((job) => job.status === "in_progress")
    .map((job) => ({ name: job.name, minutes: Math.floor((now - Date.parse(job.startedAt)) / 60_000) }))
    .filter((job) => job.minutes >= LIMIT_MINUTES);
  return { done: run.status === "completed", passed: run.conclusion === "success", over };
}

const view = (id) => JSON.parse(execFileSync("gh", ["run", "view", id, "-R", "bogusyogi/rightkit", "--json", "status,conclusion,jobs"], { encoding: "utf8", windowsHide: true, stdio: ["ignore", "pipe", "ignore"] }));

async function main(ids) {
  if (!ids.length || ids.some((id) => !/^\d+$/.test(id))) { console.error("usage: watch-checks.mjs <run id>..."); return 1; }
  let open = ids;
  let failed = false;
  while (true) {
    const still = [];
    let late = false;
    for (const id of open) {
      const { done, passed, over } = reading(view(id), Date.now());
      if (done) { console.log(`${id} ${passed ? "passed" : "did not pass"}`); failed ||= !passed; } else still.push(id);
      for (const job of over) { late = true; console.log(`FLAG ${id} ${job.name} worked over ${LIMIT_MINUTES} minutes (${job.minutes}). Report this to Adrian now.`); }
    }
    if (late) return 3;
    if (!still.length) return failed ? 1 : 0;
    open = still;
    await new Promise((resolve) => setTimeout(resolve, EVERY_MS));
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) process.exitCode = await main(process.argv.slice(2));
