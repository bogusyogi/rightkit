#!/usr/bin/env node
// A publish is judged only on the commit it publishes (GC-T23, GC-A03; owner, 15 December 2026: "RightKit is a collection of
// packages and being green is not at all a requirement."). Every route that reaches a registry runs this as its first job,
// before any build, with the commit it publishes: qualify-direct (the commit it runs on), publish-direct (the qualified run's
// head_sha), publish-owner (the approval's source commit), publish-npm-owner (the selected commit) and publish-reviewed (the
// candidate's source commit); publish-relay runs it for each qualified run before it dispatches that run. The rule: the gate's
// own dispatched `ci` run on that exact sha (workflow_dispatch; ci.yml refuses a dispatch whose expected_sha is not the commit
// it runs on) is completed and green. No run, a run still going, a red run, only a push or pull request run, or an API error
// refuses (exit 1, its own message, nothing published). With no commit it refuses; it never falls back to main's tip.
// What main's tip is does not matter: red, mid-run or ahead of the commit, it never blocks a qualified commit, so one broken
// package cannot stop an unrelated package from publishing (#2386). The published bytes stay protected by the exact commit,
// the gate-dispatch-only rule and the sealed-bytes checks of each route. publish.yml uploads nothing: it packs and seals between
// qualify-direct and publish-direct, which both run this, and its contract fixes its job list. registry-admin (yank, deprecate)
// is left out on purpose: it recalls a bad release and must work most when main is red.
// It records nothing and commits nothing, so it never holds or reddens main (G17). A push or pull request never has to start
// CI for RightKit to publish: the owner, 11 December 2026, "no push to ci", and RightKit stays "publishable from ci as and when".
import process from "node:process";
import { pathToFileURL } from "node:url";

// Only the gate's dispatch qualifies (orthic#36 7651249510): ci.yml has no push trigger, and an old push run compiled
// nothing, so a green push run must never let anything publish.
const QUALIFYING_EVENTS = new Set(["workflow_dispatch"]);

// The rule: the newest qualifying ci run on main for this very commit (head_sha equal to it), whatever main's tip is.
// A qualifying run is the gate's dispatch only; a push run (cheap rows, no compile) never qualifies.
export function commitGreenProblem({ commit, runs }) {
  if (!/^[0-9a-f]{40}$/.test(String(commit ?? ""))) return `the selected commit ${JSON.stringify(commit ?? null)} is not a full 40-character SHA`;
  const ci = (runs ?? []).filter((r) => QUALIFYING_EVENTS.has(r.event) && r.head_branch === "main" && r.head_sha === commit)
    .sort((x, y) => String(y.created_at).localeCompare(String(x.created_at)));
  const latest = ci[0];
  if (!latest) return `commit ${commit} has no gate-dispatched ci run on main`;
  if (latest.status !== "completed") return `ci run ${latest.id} (${latest.event}) on commit ${commit} is ${latest.status}`;
  if (latest.conclusion !== "success") return `ci run ${latest.id} (${latest.event}) on commit ${commit} is ${latest.conclusion}`;
  return null;
}

async function get(path, token) {
  const r = await fetch(`https://api.github.com/${path}`, {
    headers: { accept: "application/vnd.github+json", ...(token ? { authorization: `Bearer ${token}` } : {}) },
  });
  if (!r.ok) throw new Error(`${path}: HTTP ${r.status}`);
  return r.json();
}

export async function checkCommitGreen({ commit, repo = process.env.GITHUB_REPOSITORY, token = process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN } = {}) {
  if (!/^[0-9a-f]{40}$/.test(String(commit ?? ""))) return commitGreenProblem({ commit, runs: [] });
  try {
    const runs = (await get(`repos/${repo}/actions/workflows/ci.yml/runs?head_sha=${commit}&per_page=100`, token)).workflow_runs;
    return commitGreenProblem({ commit, runs });
  } catch (e) {
    return `commit ${commit}'s ci runs could not be read (${e.message})`;
  }
}

// `--commit <sha>` or `--commit=<sha>`, else env COMMIT; null when neither is given (a refusal: there is no tip fallback).
export function selectedCommit(argv = process.argv, env = process.env) {
  const i = argv.findIndex((a) => a === "--commit" || a.startsWith("--commit="));
  if (i >= 0) return argv[i] === "--commit" ? String(argv[i + 1] ?? "") : argv[i].slice("--commit=".length);
  return env.COMMIT ? env.COMMIT : null;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const level = process.argv.includes("--notice") ? "notice" : "error";
  const commit = selectedCommit();
  if (commit === null || commit === "") {
    console.log(`::${level}::RK_MAIN_NOT_GREEN: no commit was given (--commit <sha> or COMMIT). Nothing was published. A publish is judged on the commit it publishes, never on main's tip.`);
    process.exit(1);
  }
  const bad = await checkCommitGreen({ commit });
  if (bad) {
    console.log(`::${level}::RK_MAIN_NOT_GREEN: ${bad}. Nothing was published. The commit being published needs its own green gate-dispatched ci run; dispatch ci for the commit and run this again.`);
    process.exit(1);
  }
  console.log(`main-green: the gate-dispatched ci run on commit ${commit} is green`);
}
