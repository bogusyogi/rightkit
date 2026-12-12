#!/usr/bin/env node
// B07 part 3, case 2 (orthic#67; orthic#36 7589819526): no publish while main is red or mid-run. Every route that
// reaches a registry to publish runs this as its first job, before any build: qualify-direct, publish-direct,
// publish-owner, publish-npm-owner and publish-reviewed (its contract, reviewed-workflow-contract.mjs, pins the job).
// publish-relay runs it before each pass and, while main is not green, dispatches nothing and waits (--notice makes the
// message a notice: a held scheduled tick is not a failure). publish.yml uploads nothing: it packs and seals
// between qualify-direct and publish-direct, which both run this, and its contract fixes its job list. registry-admin
// (yank, deprecate) is left out on purpose: it recalls a bad release and must work most when main is red. It reads main's present tip
// and the latest `ci` run on main started by the gate (`workflow_dispatch`; ci.yml refuses a dispatch whose expected_sha is
// not the commit it runs on) or, until the push trigger is removed, by a push. It refuses (exit 1, its own message, nothing
// published) unless that run is on the tip, completed and green. No run, a run on another commit, or an API error refuses.
// publish-npm-owner publishes one chosen commit, not the tip, so it also passes --commit <sha> (or env COMMIT): then the same
// kind of run must be green on that exact commit too (commitGreenProblem), and both rules must hold. The tip rule is unchanged.
// It records nothing and commits nothing, so it never holds or reddens main (G17). A push or pull request never has to start
// CI for RightKit to publish: the owner, 11 December 2026, "no push to ci", and RightKit stays "publishable from ci as and when".
// Taking a refused route up again: a dispatched route is dispatched again once main is green; the relay re-derives
// its work from the last day's green publish runs on every pass, so a pass it skips is taken up by the next tick.
import process from "node:process";
import { pathToFileURL } from "node:url";

// The gate's dispatch, and push only while ci.yml still has its push trigger.
const QUALIFYING_EVENTS = new Set(["workflow_dispatch", "push"]);

export function mainGreenProblem({ mainSha, runs }) {
  if (!/^[0-9a-f]{40}$/.test(String(mainSha ?? ""))) return "main's tip could not be read";
  const ci = (runs ?? []).filter((r) => QUALIFYING_EVENTS.has(r.event) && r.head_branch === "main")
    .sort((x, y) => String(y.created_at).localeCompare(String(x.created_at)));
  const latest = ci[0];
  if (!latest) return "main has no gate-dispatched ci run";
  if (latest.head_sha !== mainSha) return `main's latest ci run ${latest.id} (${latest.event}) is on ${latest.head_sha.slice(0, 9)}, not main's tip ${mainSha.slice(0, 9)}`;
  if (latest.status !== "completed") return `main's ci run ${latest.id} on ${mainSha.slice(0, 9)} is ${latest.status}`;
  if (latest.conclusion !== "success") return `main's ci run ${latest.id} on ${mainSha.slice(0, 9)} is ${latest.conclusion}`;
  return null;
}

// The exact-commit rule (publish-npm-owner): the newest qualifying ci run on main for this very commit, whatever main's tip is.
// A qualifying run is a gate dispatch or a push to main; a push run executes only the cheap rows (plan, hygiene, ownership), so
// it qualifies the commit for those rows and not for native shards. The "gate-dispatched" in the messages names both.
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

export async function checkMainGreen({ repo = process.env.GITHUB_REPOSITORY, token = process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN } = {}) {
  try {
    const mainSha = (await get(`repos/${repo}/commits/main`, token)).sha;
    const runs = (await get(`repos/${repo}/actions/workflows/ci.yml/runs?branch=main&per_page=20`, token)).workflow_runs;
    return mainGreenProblem({ mainSha, runs });
  } catch (e) {
    return `main's state could not be read (${e.message})`;
  }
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

// `--commit <sha>` or `--commit=<sha>`, else env COMMIT; null when neither is given (the tip rule alone).
export function selectedCommit(argv = process.argv, env = process.env) {
  const i = argv.findIndex((a) => a === "--commit" || a.startsWith("--commit="));
  if (i >= 0) return argv[i] === "--commit" ? String(argv[i + 1] ?? "") : argv[i].slice("--commit=".length);
  return env.COMMIT ? env.COMMIT : null;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const commit = selectedCommit();
  if (commit !== null) {
    const bad = (await checkCommitGreen({ commit })) ?? (await checkMainGreen());
    if (bad) {
      console.log(`::error::RK_MAIN_NOT_GREEN: ${bad}. Nothing was published. The selected commit's ci run and main's tip's must both be green; dispatch ci for the commit (or wait for main) and run this again.`);
      process.exit(1);
    }
    console.log(`main-green: ci is green on commit ${commit} and on main's tip`);
    process.exit(0);
  }
  const problem = await checkMainGreen();
  if (problem) {
    const level = process.argv.includes("--notice") ? "notice" : "error";
    console.log(`::${level}::RK_MAIN_NOT_GREEN: ${problem}. Nothing was published. Dispatch again once the gate's ci run on main's tip is green (the relay takes it up on its next pass).`);
    process.exit(1);
  }
  console.log("main-green: main's ci run on its tip is green");
}
