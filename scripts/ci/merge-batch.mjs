#!/usr/bin/env node
// B07 parts 1 and 2 (bogusyogi/orthic#67; proposal 39 as ruled in orthic#36 7587968032): the one merge route for
// RightKit main, run by the merger (K11). It moves main only through the pull-request merge API pinned to the head
// (proposal 28, condition 4 as amended), and refuses unless every check below holds. Every check fails closed: an API
// or git call that cannot be read is a refusal, never a pass.
//   (a) a reviewer verdict on the board approves this pull request at its exact head, in the reviewer's form
//       "rightkit#N at `<sha>`" (or "#N ... at `<sha>`"), and no later verdict rejects it. A line that only cites the
//       head as a base or a neighbour does not count as an approval; a rejection counts in any words that name the
//       pull request or the head.
//       Limit: every lane posts as one GitHub account, so this reads that an approval line names the head; it cannot
//       prove the reviewer wrote that line.
//   (b) a local Class A through the installed gate passed on the head. Only the five checks proposal 45(a) exempts may
//       fail, each with its environment reason in its own log; any other failure, or one of the five failing on a
//       finding, refuses. An environment failure is never counted as a pass: (d) must show those scans passing.
//   (c) main's latest `ci` push run is completed and green, and no `ci` run is in progress on main.
//   (d) the head is current: it contains main's present tip (git merge-base --is-ancestor), so the merged tree is main's
//       tip plus the change. No CI run on the head is asked for: a pull request starts no CI (G17, GC-T25) and the gate
//       dispatches ci.yml with --ref main (gate.json ci.ref), whose guard refuses unless expected_sha is the commit it
//       runs on, so a gate-started CI run can only prove main's tip and none can exist on a pull-request head before the
//       merge. The head's evidence before the merge is the reviewer's approval (a) and its Class A (b).
//   (e) no qualifying or publishing run is in progress on main (a merge must not move main under a publish), and no
//       lane holds main: B07 part 3, case 1 (orthic#36 7589819526). A lane posts a line "Hold: start rightkit <why>"
//       before it dispatches and "Hold: end rightkit" when its chain is done. The latest start without a later end
//       holds main for 60 minutes from that start; a chain that runs longer posts a new start. A hold naming another
//       repository does not hold RightKit. Publishing is never refused by a hold.
// After the merge (part 2): main's new tree must equal the head's tree and both tree ids are printed for the board, and
// the same local Class A runs on main's new tip. The qualifying run is then the gate-dispatched `ci.yml` run
// (workflow_dispatch, --ref main) whose head_sha is main's new tip: its jobs must all have succeeded and its hygiene log
// must show the gate's Class A passing with the four tools at CI's pins (checkMainGateRun). A push run on that tip only
// runs the cheap rows and compiles nothing, so it never qualifies. With --wait-main the script waits for that run and
// refuses unless it is green; without it, that run is read by hand before anything else merges. Nothing publishes
// until that run is green (exact-commit admission).
import { spawnSync } from "node:child_process";
import process from "node:process";
import { pathToFileURL } from "node:url";

export const REPO = "bogusyogi/rightkit";
export const BOARD = { repo: "bogusyogi/orthic", issue: 36 };
export const ENV_EXEMPT = Object.freeze({
  actionlint: /required tool actionlint is missing or not runnable .*ENOENT/,
  shellcheck: /required tool shellcheck is missing or not runnable .*ENOENT/,
  "cargo-audit": /cargo needs cargo-audit .*cannot be resolved \(ENOENT\)/,
  "cargo-deny": /cargo needs cargo-deny .*cannot be resolved \(ENOENT\)/,
  "ghsa-audit": /advisory database \(OSV\) could not be asked: fetch failed/,
});
const PUBLISH_WORKFLOWS = /^(qualify-direct|publish|publish-direct|publish-relay|publish-owner|publish-npm-owner|publish-reviewed|publish-swift|publish-app|registry-admin)$/;
const GATE_PASS = /rightkit-gate: --to check: pass \(RustRight gate, check\)/;
// 45(a) condition 5 as read at 19:40 IST: the gate's single pass line stands for the five scans only when the same job
// shows the four tools installed at CI's pins (ci.yml; 45(b)). A pin that moves makes this refuse until it is updated.
export const TOOL_EVIDENCE = Object.freeze({
  actionlint: [/ACTIONLINT_VERSION: 1\.7\.12\b/, /actionlint\.tar\.gz: OK/],
  shellcheck: [/^\S*\s*version: 0\.11\.0$/m],
  "cargo-deny": [/^\S*\s*cargo-deny 0\.20\.2$/m],
  "cargo-audit": [/^\S*\s*cargo-audit-audit 0\.22\.2$/m],
});

class Refusal extends Error {}
// The run name carries the event ("rightkit-shared-ci push"), so a run is matched by its workflow file.
const isCi = (r) => String(r.path ?? "").replace(/@.*$/, "") === ".github/workflows/ci.yml";
const refuse = (check, why) => { throw new Refusal(`(${check}) ${why}`); };
const short = (sha) => String(sha).slice(0, 9);

// (a) A verdict line starts "Reviewer" and carries "approved" or "rejected". It counts only when it names this pull
// request and, within the same clause, "at `<sha>`" where <sha> is at least nine hex digits of the head. The latest
// counting verdict decides.
export function checkApproval(comments, head, pr) {
  const subject = new RegExp(`(?:rightkit)?#${pr}\\b[^.;\\n]{0,80}?\\bat \`([0-9a-f]{9,40})\``, "g");
  const names = (line) => [...line.matchAll(subject)].some((m) => head.startsWith(m[1]));
  let verdict = null;
  for (const c of comments) {
    for (const line of String(c.body ?? "").split(/\r?\n/)) {
      const m = /^Reviewer[^:]*:\s*(approved|rejected)\b/i.exec(line.trim());
      if (!m) continue;
      const kind = m[1].toLowerCase();
      // An approval counts only in the strict form. A rejection counts in any words that name this pull request or
      // any nine or more hex digits of its head, so a later rejection is never missed for its wording.
      const loose = new RegExp(`(?:rightkit)?#${pr}\\b`).test(line)
        || [...line.matchAll(/\b[0-9a-f]{9,40}\b/g)].some((h) => head.startsWith(h[0]));
      if (kind === "approved" ? names(line) : loose) verdict = { kind, id: c.id };
    }
  }
  if (!verdict) refuse("a", `no reviewer verdict on the board approves #${pr} at head ${short(head)}`);
  if (verdict.kind !== "approved") refuse("a", `the latest verdict naming ${short(head)} rejects it (comment ${verdict.id})`);
  return verdict;
}

// (b) The door prints "the code failed: id (log path), ..." on a failure. Each failed id must be one of the five and
// its log must show the environment reason; the log is read, never assumed.
export function checkLocalClassA({ status, output }, readLog) {
  if (status === 0 && GATE_PASS.test(output)) return { failed: [] };
  if (status !== 1) refuse("b", `the local Class A did not answer pass or fail (exit ${status}): ${String(output).trim().split("\n").pop()}`);
  const listed = /the code failed: (.*)$/m.exec(output);
  if (!listed) refuse("b", "the local Class A failed and named no check");
  const failed = [...listed[1].matchAll(/([\w:@./-]+) \(log ([^)]+)\)/g)].map((m) => ({ id: m[1], log: m[2] }));
  if (!failed.length) refuse("b", "the local Class A failed and named no check");
  for (const f of failed) {
    const reason = ENV_EXEMPT[f.id];
    if (!reason) refuse("b", `${f.id} failed, and it is not one of the five environment exemptions (45a)`);
    let text;
    try { text = readLog(f.log); } catch { refuse("b", `${f.id}: its log ${f.log} cannot be read`); }
    const fails = String(text).split("\n").filter((l) => l.startsWith("FAIL "));
    if (!fails.length || !fails.every((l) => reason.test(l))) refuse("b", `${f.id} failed on something other than its environment reason`);
  }
  return { failed: failed.map((f) => f.id) };
}

export const HOLD_MINUTES = 60;
export const WAIT_APPEAR_MINUTES = 30;
export const WAIT_MAIN_MINUTES = 60;
const HOLD_LINE = /^Hold:\s+(start|end)\s+(?:bogusyogi\/)?([\w.-]+)\b/i;

// (e) The board's hold lines for RightKit, oldest first by comment time. A post's time is its created_at.
export function checkHold(comments, now) {
  let start = null;
  let end = null;
  for (const c of [...comments].sort((x, y) => String(x.created_at).localeCompare(String(y.created_at)))) {
    for (const line of String(c.body ?? "").split(/\r?\n/)) {
      const m = HOLD_LINE.exec(line.replace(/^[\s>*_-]+/, "").replace(/\*\*/g, ""));
      if (!m || m[2].toLowerCase() !== "rightkit") continue;
      const at = Date.parse(c.created_at);
      if (!Number.isFinite(at)) refuse("e", `hold line in comment ${c.id} has no readable time`);
      if (m[1].toLowerCase() === "start") start = { at, id: c.id };
      else end = { at, id: c.id };
    }
  }
  if (!start) return null;
  if (end && end.at >= start.at) return null;
  const left = start.at + HOLD_MINUTES * 60_000 - now;
  if (left > 0) refuse("e", `main is held by comment ${start.id} for ${Math.ceil(left / 60_000)} more minutes${end ? ` (the end post ${end.id} is older than that start)` : ""}`);
  return { expired: start.id };
}

// (c) and (e) from the runs on main.
export function checkMain(runs, mainSha) {
  const onMain = runs.filter((r) => isCi(r) && r.head_branch === "main");
  // Any ci run in progress on main blocks, a gate dispatch included; only push runs decide whether main is green.
  const busy = onMain.filter((r) => r.status !== "completed");
  const ci = onMain.filter((r) => r.event === "push");
  if (busy.length) refuse("c", `a ci run is in progress on main (${busy.map((r) => r.id).join(", ")})`);
  const latest = ci.sort((x, y) => String(y.created_at).localeCompare(String(x.created_at)))[0];
  if (!latest) refuse("c", "main has no ci push run to read");
  if (latest.head_sha !== mainSha) refuse("c", `main's latest ci run is on ${short(latest.head_sha)}, not main's tip ${short(mainSha)}`);
  if (latest.conclusion !== "success") refuse("c", `main's latest ci run ${latest.id} is ${latest.conclusion}`);
  const pub = runs.filter((r) => PUBLISH_WORKFLOWS.test(String(r.path ?? "").replace(/^\.github\/workflows\//, "").replace(/\.ya?ml$/, "")) && r.status !== "completed");
  if (pub.length) refuse("e", `a qualifying or publishing run is in progress (${pub.map((r) => `${r.name} ${r.id}`).join(", ")})`);
  return latest;
}

// After the merge: the qualifying run on main's new tip. A push run is never it (the cheap rows compile nothing); only a
// gate-dispatched ci.yml run whose head_sha is the new tip counts. Returns the newest such run, or null while there is none:
// the merge itself starts a push run on the tip, so a push-only tip means the dispatch has not come yet, and the caller keeps
// waiting (see pushOnlyEvents for the timeout message).
export function selectMainGateRun(runs, newMain) {
  const onTip = runs.filter((r) => isCi(r) && r.head_sha === newMain);
  return onTip.filter((r) => r.event === "workflow_dispatch")
    .sort((x, y) => String(y.created_at).localeCompare(String(x.created_at)))[0] ?? null;
}

// The events of the non-dispatch ci runs on the tip, for the timeout message when only those appeared.
export function pushOnlyEvents(runs, newMain) {
  return [...new Set(runs.filter((r) => isCi(r) && r.head_sha === newMain && r.event !== "workflow_dispatch").map((r) => r.event))];
}

// The run and jobs part of the check, shared with publication admission (scripts/ci/publish-admission.mjs): a gate-dispatched ci
// run on exactly `newMain`, completed and successful, every job success or skipped. The hygiene log is not read here.
export function checkGateRunJobs({ run, jobs }, { newMain }) {
  if (!run) refuse("after", `no gate-dispatched ci run on main's tip ${short(newMain)}`);
  if (run.event !== "workflow_dispatch") refuse("after", `ci run ${run.id} is a ${run.event} run, not the gate's dispatch (a push run compiles nothing)`);
  if (run.head_sha !== newMain) refuse("after", `ci run ${run.id} is on ${short(run.head_sha ?? "unknown")}, not main's tip ${short(newMain)}`);
  if (run.status !== "completed" || run.conclusion !== "success") refuse("after", `the gate-dispatched ci run ${run.id} is ${run.status} ${run.conclusion ?? ""}`.trim());
  const bad = jobs.filter((j) => j.conclusion !== "success" && j.conclusion !== "skipped");
  if (bad.length) refuse("after", `ci run ${run.id} has jobs that did not succeed (${bad.map((j) => `${j.name}: ${j.conclusion}`).join(", ")})`);
  return run;
}

export function checkMainGateRun({ run, jobs, hygieneLog }, { newMain }) {
  checkGateRunJobs({ run, jobs }, { newMain });
  const text = String(hygieneLog);
  const pass = text.split("\n").find((l) => GATE_PASS.test(l));
  if (!pass) refuse("after", "the hygiene log does not show the gate's Class A passing, so the exempt scans are not shown passing on this tree");
  const quotes = [pass.trim()];
  for (const [tool, patterns] of Object.entries(TOOL_EVIDENCE)) {
    for (const p of patterns) {
      const line = text.split("\n").find((l) => p.test(l));
      if (!line) refuse("after", `the hygiene log does not show ${tool} installed at CI's pin (45a, condition 5)`);
      quotes.push(line.trim());
    }
  }
  return { run, quotes };
}

function sh(cmd, args, opts = {}) {
  const r = spawnSync(cmd, args, { encoding: "utf8", maxBuffer: 1 << 28, ...opts });
  return { status: r.status, output: `${r.stdout ?? ""}${r.stderr ?? ""}`, stdout: r.stdout ?? "" };
}
function api(path, { method = "GET", fields = [] } = {}) {
  const args = ["api", "-X", method, path, ...fields.flatMap(([k, v]) => ["-f", `${k}=${v}`])];
  const r = sh("gh", args);
  if (r.status !== 0) throw new Refusal(`the API answered an error for ${path}: ${r.output.trim().split("\n").pop()}`);
  return JSON.parse(r.stdout);
}
function git(...args) {
  const r = sh("git", args);
  if (r.status !== 0) throw new Refusal(`git ${args.join(" ")} failed: ${r.output.trim()}`);
  return r.stdout.trim();
}
function boardComments() {
  const n = api(`repos/${BOARD.repo}/issues/${BOARD.issue}`).comments;
  const out = [];
  for (let page = 1; page <= Math.ceil(n / 100); page += 1) out.push(...api(`repos/${BOARD.repo}/issues/${BOARD.issue}/comments?per_page=100&page=${page}`));
  return out;
}
// The door runs the gate installed in the RustRight folder and refuses RK_GATE on a local host, so none is passed on.
function localClassA(sha) {
  const env = { ...process.env };
  delete env.RK_GATE;
  return sh(process.execPath, ["packages/release/bin/rightkit-gate.mjs", "--to", "check", "--commit", sha], { env });
}

export async function mergeBatch({ pr, method = "squash", apply = false, waitMain = false, log = console.log }) {
  const prInfo = api(`repos/${REPO}/pulls/${pr}`);
  if (prInfo.state !== "open") refuse("d", `#${pr} is ${prInfo.state}`);
  const head = prInfo.head.sha;
  git("fetch", "-q", "origin", `pull/${pr}/head`);
  if (git("rev-parse", "FETCH_HEAD") !== head) refuse("d", "the fetched head is not the pull request's head");
  git("fetch", "-q", "origin", "main");
  const mainSha = git("rev-parse", "origin/main");
  const containsMain = sh("git", ["merge-base", "--is-ancestor", mainSha, head]).status === 0;
  if (!containsMain) refuse("d", `head ${short(head)} does not contain main's tip ${short(mainSha)}: rebase first`);
  const board = boardComments();
  const verdict = checkApproval(board, head, pr);
  log(`(a) approved in comment ${verdict.id}; limit: one GitHub account posts for every lane, so the author is not proven`);
  const fs = await import("node:fs");
  const local = checkLocalClassA(localClassA(head), (p) => fs.readFileSync(p, "utf8"));
  log(`(b) local Class A on ${short(head)}: pass${local.failed.length ? `, except the environment checks ${local.failed.join(", ")} (each its own reason; not a pass)` : ""}`);
  const runs = api(`repos/${REPO}/actions/workflows/ci.yml/runs?branch=main&event=push&per_page=10`).workflow_runs;
  // Waiting states first and in_progress last: a run that moves from queued to in progress between two queries is
  // then seen by the later one, and a run that completes in between no longer matters.
  const active = ["requested", "waiting", "pending", "queued", "in_progress"].flatMap((s) => api(`repos/${REPO}/actions/runs?status=${s}&per_page=100`).workflow_runs);
  const mainRun = checkMain([...runs, ...active.filter((r) => !runs.some((x) => x.id === r.id))], mainSha);
  const hold = checkHold(board, Date.now());
  log(`(c) main ${short(mainSha)} green in ci run ${mainRun.id}; (e) no qualifying or publishing run in progress, no open hold${hold ? ` (the hold in ${hold.expired} expired after ${HOLD_MINUTES} minutes with no end)` : ""}`);
  log(`(d) head ${short(head)} contains main's tip ${short(mainSha)}; no CI run on the head is asked for (a gate-started CI run can only prove main's tip, so the qualifying run is read after the merge)`);
  if (!apply) { log(`dry run: every check holds; --apply merges #${pr} at ${short(head)}`); return { head, mainSha }; }
  api(`repos/${REPO}/pulls/${pr}/merge`, { method: "PUT", fields: [["merge_method", method], ["sha", head]] });
  git("fetch", "-q", "origin", "main");
  const newMain = git("rev-parse", "origin/main");
  const [mainTree, headTree] = [git("rev-parse", `${newMain}^{tree}`), git("rev-parse", `${head}^{tree}`)];
  if (mainTree !== headTree) refuse("after", `main ${short(newMain)} tree ${mainTree} differs from the tested tree ${headTree}: merge nothing more and post it`);
  log(`merged: main ${short(newMain)} tree ${mainTree} equals the head's tree (head ${short(head)}, tree ${headTree})`);
  const after = checkLocalClassA(localClassA(newMain), (p) => fs.readFileSync(p, "utf8"));
  log(`after: local Class A on main ${short(newMain)}: pass${after.failed.length ? ` except the environment checks ${after.failed.join(", ")}` : ""}; the qualifying run is the gate-dispatched ci run on ${short(newMain)} (gate --to ci); nothing publishes and nothing else merges until it is green`);
  if (!waitMain) return { head, mainSha, newMain, mainTree };
  // Bounded: the gate's dispatch must appear within WAIT_APPEAR_MINUTES of the merge and complete within 60, or the script refuses.
  const started = Date.now();
  for (;;) {
    const runs = api(`repos/${REPO}/actions/workflows/ci.yml/runs?branch=main&head_sha=${newMain}&per_page=20`).workflow_runs;
    const run = selectMainGateRun(runs, newMain);
    if (run?.status === "completed") {
      const jobs = api(`repos/${REPO}/actions/runs/${run.id}/jobs?per_page=100`).jobs;
      const hygiene = jobs.find((j) => j.name === "hygiene");
      const hygieneLog = hygiene ? sh("gh", ["api", `repos/${REPO}/actions/jobs/${hygiene.id}/logs`]).stdout : "";
      const { quotes } = checkMainGateRun({ run, jobs, hygieneLog }, { newMain });
      log(`after: gate-dispatched ci run ${run.id} on main's tip ${short(newMain)} is green; hygiene log:\n    ${quotes.join("\n    ")}`);
      return { head, mainSha, newMain, mainTree, mainRun: run.id };
    }
    const waited = (Date.now() - started) / 60_000;
    const only = pushOnlyEvents(runs, newMain);
    if (!run && waited > WAIT_APPEAR_MINUTES) refuse("after", `no gate-dispatched ci run appeared on main ${short(newMain)} within ${WAIT_APPEAR_MINUTES} minutes${only.length ? ` (only a ${only.join(", ")} ci run is there: a push run compiles nothing and does not qualify)` : ""}; start the gate's --to ci on main's tip, or read it by hand`);
    if (waited > WAIT_MAIN_MINUTES) refuse("after", `the gate-dispatched ci run ${run.id} on ${short(newMain)} did not finish within ${WAIT_MAIN_MINUTES} minutes; read it by hand`);
    await new Promise((r) => setTimeout(r, 30_000));
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const argv = process.argv.slice(2);
  const value = (f) => { const i = argv.indexOf(f); return i >= 0 ? argv[i + 1] : undefined; };
  const pr = Number(value("--pr"));
  if (!pr) { console.error("usage: merge-batch.mjs --pr N [--method merge|rebase|squash] [--apply [--wait-main]]"); process.exit(2); }
  mergeBatch({ pr, method: value("--method") ?? "squash", apply: argv.includes("--apply"), waitMain: argv.includes("--wait-main") })
    .then(() => process.exit(0))
    .catch((e) => { console.error(`merge-batch: refused ${e instanceof Refusal ? e.message : `(error) ${e.message}`}`); process.exit(1); });
}
export { Refusal };
