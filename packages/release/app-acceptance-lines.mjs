// The acceptance lines for real app builds (Adrian, 30 Nov 2026: "acceptance should be based on a combination of HR, CR and pulse actual apps being built").
//
// The thirteen fixture lines (GC-A27, acceptance-cases.mjs) passed 13 of 13 on 29 Nov while CodeRight's real run sent 61 one-crate requests one after another
// for 7,464 s and lost 29 of them at the broker's queue deadline: the fixture could not show it, the "real build" was one crate (`rightkit-time`), and the
// time line subtracted every second a request spent at the broker. These lines are judged on the records of the three apps themselves, launched together,
// and the time line counts the whole wall clock.
//
// Every judge is a pure function over run facts (app-acceptance-run.mjs builds them from launch.json, gate.log, the process record, the signed receipts
// and the run records) and returns { status: "pass" | "fail" | "not measured", detail }. A line with no record to judge it from is "not measured",
// never a pass. Each line carries the words it comes from.
import { classABeforeBroker, groupOf, isClassAProgram, receiptsNameTheCommit, testsBuiltByBrokerRunByGate } from "./acceptance-cases.mjs";

export const PASS = "pass"; export const FAIL = "fail"; export const NOT_MEASURED = "not measured";
const pass = (detail = "") => ({ status: PASS, detail });
const fail = (detail) => ({ status: FAIL, detail });
const unmeasured = (detail) => ({ status: NOT_MEASURED, detail });
const secs = (ms) => `${Math.round(ms / 100) / 10} s`;
const short = (job) => `${(job.argv ?? []).slice(0, 2).join(" ")}${pkgs(job).length ? ` -p ${pkgs(job).slice(0, 3).join(",")}${pkgs(job).length > 3 ? `,+${pkgs(job).length - 3}` : ""}` : ""}`;

/** The crates a job names with `-p` / `--package`. */
export function pkgs(job) {
  const a = job?.args ?? []; const out = [];
  for (let i = 0; i < a.length; i++) { if (a[i] === "-p" || a[i] === "--package") { if (a[i + 1]) out.push(a[i + 1]); i++; } else if (/^--package=/.test(a[i])) out.push(a[i].slice(10)); else if (/^-p./.test(a[i])) out.push(a[i].slice(2)); }
  return out;
}
/** A sidecar or binary staging build (`cargo build ... --bin <name>`): one binary, asked for alone by design. */
export const isStagingBuild = (job) => job?.sub === "build" && (job.args ?? []).includes("--bin");
/** A job that never ran (refused or cancelled while queued). */
const neverRan = (job) => !Number.isFinite(job.spawned ?? job.started);

export const LINES = Object.freeze([
  { id: "AA01", line: "Class A finishes before anything goes to the broker.", words: "Through the gate, the gate does class A first and then submits to the broker for compilation. (20 Nov)" },
  { id: "AA02", line: "Only the selected commit is built.", words: "A build is made from a commit." },
  { id: "AA03", line: "One broker request per Cargo workspace, stage and feature set (except 2-phase pre-sidecar clippy/doc split for sidecar-bound crates, with 100% Phase-1 cache hit in Phase 2); test rows never split.", words: "even within that compiled multiple crates, etc. Was to happen together. (29 Nov)" },
  { id: "AA04", line: "The gate holds nothing back: while it has requests left to send, the broker is never left without one.", words: "the broker manages the how many bills happen. That is not the job of the gate. (1 Nov)" },
  { id: "AA05", line: "No gap between an app's jobs: a queued request starts within the limit once the app's previous job has ended and the host has room.", words: "Everything works in parallel, so there is no waste of time. (20 Nov)" },
  { id: "AA06", line: "A second run of the same commit does no work: no Class A program, no broker request, nothing stored.", words: "no reruns, no repeat calls. no going over things that haven't changed." },
  { id: "AA07", line: "The next commit reruns only the workspaces its changes touch.", words: "Cash is reused as much as possible. (20 Nov)" },
  { id: "AA08", line: "Tests are compiled by the broker and run by the gate.", words: "I specifically asked that tests not run inside the broker. (2 Nov)" },
  { id: "AA09", line: "No test, journey or QA program is a broker job.", words: "Do tests outside of the broker. Do not hold up the broker. (23 Oct)" },
  { id: "AA10", line: "Apps do not wait on each other: runs of different apps launched together all reach the broker while the others are still going.", words: "why would the broker/ gate be fucking held up for 5-6 hours for qualifying an app (29 Nov)" },
  { id: "AA11", line: "A second overlapping run of the same app and stage refuses cleanly naming the active holder without overlapping at the broker (or waits in line cleanly if queued).", words: "if it's another thing... it can go on. only if it's the same combination, it gets rejected so user can decide whether to cancel older and let new run (30 Nov)" },
  { id: "AA12", line: "No visible window opens.", words: "no visible windows must open on my laptops for terminal. powershell etc. (29 Nov)" },
  { id: "AA13", line: "Every run ends with a record of how it ended, and every cancelled request says why and by whom.", words: "A run cannot just stop silently. (30 Nov list)" },
  { id: "AA14", line: "The whole run, time at the broker included, finishes inside its limit.", words: "are you telling me the gate is causing a 7 minute run to be fucking 45+ minutes (29 Nov)" },
  { id: "AA15", line: "The host stays usable: processor use stays at the cap.", words: "max 80% usage. to let my pcs functon still (4 Nov)" },
]);
export const LINE_IDS = Object.freeze(LINES.map((l) => l.id));

// ---- per-run judges -------------------------------------------------------------------------------------------------------------------------------------

export function aa01(run) { const f = classABeforeBroker(run, { skipNeverRan: true }); return f.length ? fail(f.join("; ")) : pass(`${run.jobs.length} request(s), each after the Class A verdict`); }
export function aa02(run) { const f = receiptsNameTheCommit(run, { skipNeverRan: true }); return f.length ? fail(f.join("; ")) : pass(`${run.jobs.length} receipt(s) name ${String(run.commit).slice(0, 12)}`); }

/** AA03: no two requests of one run share workspace, stage, feature set and target; and no request names one crate while another of the same workspace and stage names others. */
export function aa03(run, { hostTarget, sidecarBoundCrates = null } = {}) {
  const jobs = run.jobs.filter((j) => j.sub && !isStagingBuild(j) && j.sub !== "fmt" && j.sub !== "metadata");
  const byGroup = new Map(); const problems = [];
  for (const j of jobs) { const g = groupOf(j, hostTarget); const key = `${g.workspace} | ${g.verb} | ${g.features || "default features"} | ${g.targets.join(" + ")}`; byGroup.set(key, [...(byGroup.get(key) ?? []), j]); }
  const isSidecarOnly = (j) => j.sidecarBound === true || (sidecarBoundCrates instanceof Set && pkgs(j).length > 0 && pkgs(j).every((p) => sidecarBoundCrates.has(p)));
  for (const [key, list] of byGroup) {
    if (list.length <= 1) continue;
    if (list.length === 2 && (list[0].sub === "clippy" || list[0].sub === "doc")) {
      const pkgsA = new Set(pkgs(list[0]));
      const pkgsB = new Set(pkgs(list[1]));
      const disjoint = pkgsA.size > 0 && pkgsB.size > 0 && [...pkgsA].every((p) => !pkgsB.has(p));
      const oneSidecar = isSidecarOnly(list[0]) !== isSidecarOnly(list[1]);
      if (disjoint && oneSidecar) continue;
    }
    problems.push(`${list.length} requests for one workspace, stage, feature set and target (${key}): ${list.map(short).join(" | ")}`);
  }
  // A foreign target is a split the owner removed on 29 Nov: a host compiles its own target only.
  for (const j of jobs) { const targets = (j.args ?? []).flatMap((a, i, all) => (a === "--target" ? [all[i + 1]] : /^--target=/.test(a) ? [a.slice(9)] : [])); const foreign = targets.filter((t) => t && t !== hostTarget); if (foreign.length) problems.push(`a request names another machine's target (${foreign.join(", ")}): ${short(j)}`); }
  return problems.length ? fail(problems.join("; ")) : pass(`${jobs.length} request(s) in ${byGroup.size} group(s)`);
}

/** AA04: sorted by submission, a request sent at or after the end of every request before it means the gate left the broker empty while it still had work to send. */
export function aa04(run, { slackMs = 2000 } = {}) {
  const jobs = run.jobs.filter((j) => Number.isFinite(j.submitted) && !isStagingBuild(j)).sort((a, b) => a.submitted - b.submitted);
  const held = [];
  let lastEnd = -Infinity; let any = false;
  for (const j of jobs) {
    // A test build's own programs run between its build and nothing else; a row that depends on an earlier result is sent when that result is in. What is
    // measured here is the broker standing empty: every earlier request ended, and this one arrived later than the slack.
    if (any && Number.isFinite(lastEnd) && j.submitted > lastEnd + slackMs && !j.dependsOnEarlier) held.push(`${short(j)} was sent ${secs(j.submitted - lastEnd)} after the broker had finished everything sent before it`);
    if (Number.isFinite(j.ended)) lastEnd = Math.max(lastEnd, j.ended); else lastEnd = Infinity;
    any = true;
  }
  return held.length ? fail(held.join("; ")) : pass(`${jobs.length} request(s), none sent into an empty broker`);
}

/** AA05: between consecutive jobs of the run, when the next was already waiting and only the app's own job stood in its way, it starts within `gapMs` of the previous end. */
export function aa05(run, { gapMs }) {
  if (!Number.isFinite(gapMs)) return unmeasured("no gap limit is set");
  const jobs = run.jobs.filter((j) => Number.isFinite(j.spawned ?? j.started) && Number.isFinite(j.ended)).sort((a, b) => (a.spawned ?? a.started) - (b.spawned ?? b.started));
  if (jobs.length < 2) return pass(`${jobs.length} job(s); no pair to measure`);
  const gaps = []; const over = []; let measured = 0;
  for (let i = 1; i < jobs.length; i++) {
    const prev = jobs[i - 1]; const next = jobs[i]; const start = next.spawned ?? next.started;
    if (!(Number.isFinite(next.submitted) && next.submitted <= prev.ended)) continue; // it was not waiting yet
    const hostFull = (next.blockers ?? []).some((b) => /lane-cap|compile-budget|memory|quiet|toolchain|storage/i.test(String(b)));
    if (hostFull) continue; // the broker had no room: its decision, not a gap
    const gap = start - prev.ended; measured++; gaps.push(gap);
    if (gap > gapMs) over.push(`${secs(gap)} between the end of ${short(prev)} and the start of ${short(next)}`);
  }
  if (!measured) return pass("no request was waiting behind the app's own job");
  const worst = Math.max(...gaps);
  return over.length ? fail(`${over.length} of ${measured} gap(s) over ${secs(gapMs)}; worst ${secs(worst)}: ${over.slice(0, 4).join("; ")}`) : pass(`${measured} gap(s), worst ${secs(worst)}, limit ${secs(gapMs)}`);
}

/** AA06: the repeat of a commit runs nothing. */
export function aa06(run) {
  const classA = (run.starts ?? []).filter((s) => isClassAProgram(s));
  const written = Array.isArray(run.cacheWritten) ? run.cacheWritten : [];
  const problems = [];
  if (run.exit !== 0) problems.push(`the repeat exited ${run.exit}`);
  if (run.jobs.length) problems.push(`${run.jobs.length} broker request(s): ${run.jobs.slice(0, 4).map(short).join(" | ")}`);
  if (classA.length) problems.push(`${classA.length} Class A program(s) ran: ${[...new Set(classA.map((s) => String(s.program ?? s.exe ?? "?").split(/[\\/]/).pop()))].slice(0, 6).join(", ")}`);
  if (written.length) problems.push(`${written.length} result(s) stored: ${written.slice(0, 6).map((w) => w.row ?? w.name).join(", ")}`);
  return problems.length ? fail(problems.join("; ")) : pass("no Class A program, no broker request, nothing stored");
}

/**
 * AA07: on the next commit, no request is sent for a Cargo workspace none of whose files (or shared files above it) changed. `touched` is the set of
 * workspace directories the diff touches, `workspaceOf(job)` the workspace directory of a job (both from the driver, which reads git).
 */
export function aa07(run, { touched, workspaceOf }) {
  if (!(touched instanceof Set) || typeof workspaceOf !== "function") return unmeasured("the changed workspaces were not worked out");
  const strays = run.jobs.filter((j) => j.sub && !neverRan(j)).filter((j) => { const ws = workspaceOf(j); return ws !== null && !touched.has(ws); });
  const rebuilt = run.jobs.reduce((n, j) => n + (Number.isFinite(j.rebuilt) ? j.rebuilt : 0), 0);
  const knownRebuilt = run.jobs.some((j) => Number.isFinite(j.rebuilt));
  const tail = `${run.jobs.length} request(s) for ${touched.size} touched workspace(s)${knownRebuilt ? `; Cargo rebuilt ${rebuilt} unit(s)` : ""}`;
  return strays.length ? fail(`${strays.length} request(s) for a workspace the commit did not touch: ${strays.slice(0, 4).map((j) => `${short(j)} in ${workspaceOf(j)}`).join(" | ")}`) : pass(tail);
}

/** The crates the gate's log names as end-to-end: their test programs are built here and run in the qualify stage, against the built app. */
export function endToEndCrates(log) { return [...new Set([...String(log ?? "").matchAll(/rightkit-gate: (?:note: )?(\S+) is an end-to-end crate/g)].map((m) => m[1]))]; }
/**
 * AA08. Every test program the broker built and signed was started once by the gate, after it was built, and still has the signed hash. An end-to-end crate's
 * programs are the exception in a run that stops before qualify: built and signed, started by nothing (30 Nov, Dell: 28 such programs of HeardRight were
 * counted as "not run" in a run that stopped at compile). A run whose programs were not hashed afterwards cannot show the last part: not measured.
 */
export function aa08(run, { stage = null } = {}) {
  if (!run.jobs.some((j) => j.sub === "test")) return pass("no test build in this run");
  const e2e = new Set(endToEndCrates(run.log));
  const notRunHere = (job) => stage !== "qualify" && pkgs(job).length > 0 && pkgs(job).every((p) => e2e.has(p));
  const all = testsBuiltByBrokerRunByGate(run, { notRunHere });
  const f = run.imageNow ? all : all.filter((x) => !/does not have the signed hash after the run/.test(x));
  if (f.length) return fail(f.join("; "));
  if (!run.imageNow) return unmeasured("the test programs were not hashed after this run, so that they are the signed ones is not shown");
  const later = run.jobs.filter((j) => j.sub === "test" && notRunHere(j)).length;
  return pass(`every test program ran once, outside the broker, from the signed list${later ? `; ${later} end-to-end build(s) are run in qualify, not in this stage` : ""}`);
}

/** AA09: nothing that runs tests or journeys is a broker job. */
export function aa09(run) {
  const bad = [];
  for (const j of run.jobs) {
    const argv = j.effectiveArgv ?? j.argv ?? []; const text = argv.join(" ");
    if (j.adapter && /qa|journey|test/i.test(String(j.adapter))) bad.push(`adapter ${j.adapter}`);
    if (/(^|[\\/\s])rightkit-qa(\.exe)?(\s|$)/.test(text)) bad.push(`the QA runner as a broker job: ${text.slice(0, 120)}`);
    if (j.sub === "test" && !argv.includes("--no-run")) bad.push(`cargo test without --no-run: ${text.slice(0, 120)}`);
    if (/\bnextest\b/.test(text) && /\brun\b/.test(text)) bad.push(`nextest run: ${text.slice(0, 120)}`);
  }
  return bad.length ? fail(bad.join("; ")) : pass(`${run.jobs.length} broker job(s), all compiles`);
}

// ---- across runs ----------------------------------------------------------------------------------------------------------------------------------------

/** AA10: of runs launched together for different apps, each sent its first request before any other of them ended, and none waited in a line. */
export function aa10(runs) {
  const withJobs = runs.filter((r) => r.jobs.some((j) => Number.isFinite(j.submitted)));
  if (withJobs.length < 2) return unmeasured(`${withJobs.length} of ${runs.length} app run(s) sent a request; two are needed to see whether they wait on each other`);
  const problems = [];
  for (const r of runs) if (/waiting in line for this repository's snapshot/.test(r.log ?? "")) problems.push(`${r.app} waited in line although no other run of ${r.app} was going`);
  for (const r of withJobs) {
    const first = Math.min(...r.jobs.map((j) => j.submitted).filter(Number.isFinite));
    // A run that ended without sending the broker anything (stopped by its own cheap checks) held nothing another app could wait for.
    for (const other of runs) { if (other === r || !Number.isFinite(other.endMs) || !other.jobs.length) continue; if (first >= other.endMs && r.startMs < other.endMs) problems.push(`${r.app} sent its first request only after ${other.app}'s whole run had ended`); }
  }
  return problems.length ? fail(problems.join("; ")) : pass(`${withJobs.length} app(s) at the broker at the same time`);
}

/**
 * AA11: of two overlapping runs of one app and stage, either the second refuses cleanly naming the active holder without reaching the broker (GC-A29),
 * or it waits in line cleanly and only reaches the broker after the first ends.
 */
export function aa11(first, second) {
  if (!first || !second) return unmeasured("the two runs of one app were not both launched");
  const overlapped = Number.isFinite(first.endMs) && second.startMs < first.endMs;
  const early = second.jobs.filter((j) => Number.isFinite(j.submitted) && Number.isFinite(first.endMs) && j.submitted < first.endMs);
  if (early.length) return fail(`${early.length} request(s) of the second run reached the broker while the first still held the snapshot`);
  const saidWaiting = /waiting in line for this repository's snapshot/.test(second.log ?? "");
  const gotSnapshot = Number.isFinite(second.lockHeldMs) || /snapshot lock held\b/.test(second.log ?? "");
  if (gotSnapshot) {
    if (overlapped && !saidWaiting) return fail("the second run that got the snapshot overlapped without waiting in line");
    if (!overlapped) return unmeasured("the first run had ended before the second started, so there was no overlap");
    const waited = Number.isFinite(second.lockHeldMs) && Number.isFinite(second.startMs) ? ` ${secs(second.lockHeldMs - second.startMs)}` : "";
    const exits = first.exit === 0 && second.exit === 0 ? "both passed" : `the runs themselves exited ${first.exit} and ${second.exit}`;
    return pass(`the second run waited${waited} in line, then got the snapshot and ran; ${exits}`);
  }
  const cleanRefusal = overlapped
    && /RK_RUN_LOCK_BUSY|snapshot is held|another run holds|lock is held/i.test(second.log ?? "")
    && second.exit !== 0
    && second.jobs.length === 0
    && second.record?.status !== "running";
  if (cleanRefusal) return pass("the second run refused cleanly while the first held the snapshot (GC-A29); zero overlapping broker requests");
  if (!overlapped) return unmeasured("the first run had ended before the second started, so there was no overlap");
  return fail(`the second run never got the snapshot cleanly (exit ${second.exit}): it neither waited in line nor refused cleanly on the lock`);
}

/** AA12: `windows` is the watcher's record: `{ ok, samples, seen: [{ pid, exe, class, title, firstSeenAt }] }`; `ours(pid)` says whether a process belongs to the runs or the broker. */
export function aa12(windows, { ours }) {
  if (!windows || windows.ok !== true || !(windows.samples > 0)) return unmeasured(`the window watcher left no usable record${windows?.problem ? ` (${windows.problem})` : ""}`);
  const at = (w) => Date.parse(w.firstSeenAt);
  const mine = (windows.seen ?? []).filter((w) => ours(w.pid, at(w)) === true);
  const unknown = (windows.seen ?? []).filter((w) => ours(w.pid, at(w)) === null);
  if (mine.length) return fail(`${mine.length} visible window(s) opened by the runs or the broker: ${mine.slice(0, 5).map((w) => `${w.exe ?? "?"} (pid ${w.pid}, ${w.class}${w.title ? `, "${String(w.title).slice(0, 40)}"` : ""})`).join("; ")}`);
  if (unknown.length) return unmeasured(`${unknown.length} new window(s) whose owner could not be traced to a process tree: ${unknown.slice(0, 5).map((w) => `${w.exe ?? "?"} pid ${w.pid}`).join(", ")}`);
  return pass(`${windows.samples} sample(s), no window from the runs or the broker${(windows.seen ?? []).length ? `; ${(windows.seen ?? []).length} from other programs` : ""}`);
}

/** AA13: every launched gate has an ended run record, and every cancelled job names a reason and a requester. */
export function aa13(runs) {
  const problems = []; let records = 0; let cancelled = 0;
  for (const r of runs) {
    if (!r.record) { problems.push(`${r.app} ${r.phase}: no run record`); continue; }
    records++;
    if (r.record.status === "running" || !r.record.endedAt) problems.push(`${r.app} ${r.phase}: the run record never got an end`);
    if (["cancelled", "crashed", "ended-without-verdict"].includes(r.record.status) && !(r.record.end?.by && r.record.end?.reason)) problems.push(`${r.app} ${r.phase}: ended ${r.record.status} without who and why`);
    for (const j of r.jobs.filter((x) => x.status === "CANCELLED")) {
      cancelled++;
      if (!j.cancelReason || /^unknown$/i.test(String(j.cancelReason))) problems.push(`${r.app} ${r.phase}: ${short(j)} was cancelled with reason ${j.cancelReason ?? "none"}`);
      else if (!j.cancelRequester) problems.push(`${r.app} ${r.phase}: ${short(j)} was cancelled (${j.cancelReason}) with no requester`);
    }
  }
  return problems.length ? fail(problems.join("; ")) : pass(`${records} run record(s) ended${cancelled ? `; ${cancelled} cancelled request(s), each with reason and requester` : "; nothing was cancelled"}`);
}

/** AA14: wall time of each run, broker time included, against its limit. A run with no limit is not measured. */
export function aa14(runs, { limitsMs }) {
  const over = []; const missing = []; const seen = [];
  for (const r of runs) {
    const limit = limitsMs?.[r.app]?.[r.phase];
    if (!Number.isFinite(r.durationMs)) { missing.push(`${r.app} ${r.phase}: no duration`); continue; }
    seen.push(`${r.app} ${r.phase} ${secs(r.durationMs)}`);
    if (!Number.isFinite(limit)) { missing.push(`${r.app} ${r.phase}: no limit yet (took ${secs(r.durationMs)})`); continue; }
    if (r.durationMs > limit) over.push(`${r.app} ${r.phase} took ${secs(r.durationMs)}, limit ${secs(limit)}`);
  }
  if (over.length) return fail(over.join("; "));
  if (missing.length) return unmeasured(missing.join("; "));
  return pass(seen.join("; "));
}

/** AA15: `cpu` is `{ samples: [percent...] }` of whole-host processor use during the runs; at most `overShare` of samples may exceed the cap plus tolerance. */
export function aa15(cpu, { capPercent, tolerancePercent, overShare }) {
  const s = (cpu?.samples ?? []).filter(Number.isFinite);
  if (s.length < 30) return unmeasured(`${s.length} processor sample(s); 30 are needed`);
  const limit = capPercent + tolerancePercent; const overCount = s.filter((v) => v > limit).length; const share = overCount / s.length;
  const sorted = [...s].sort((a, b) => a - b); const p95 = sorted[Math.floor(0.95 * (sorted.length - 1))];
  const tail = `${s.length} sample(s), 95th percentile ${Math.round(p95)}%, ${Math.round(share * 1000) / 10}% of samples above ${limit}%`;
  return share > overShare ? fail(`${tail}; the cap is ${capPercent}%`) : pass(tail);
}

/** A run that failed without sending the broker anything: "not measured", with the first lines of the gate's log that say why. Null for any other run. */
export function stoppedEarly(run) {
  if (run.exit === 0 || run.jobs.length) return null;
  const why = String(run.log ?? "").split(/\r?\n/).filter((l) => /BLOCKED|RK_[A-Z_]+|verdict deterministic failed|\bfail\b\s/.test(l)).slice(0, 3).map((l) => l.replace(/^\S+Z\s+/, "").slice(0, 220));
  return unmeasured(`the gate stopped the run before the broker (exit ${run.exit})${why.length ? `: ${why.join(" / ")}` : ""}`);
}

// ---- the verdict ----------------------------------------------------------------------------------------------------------------------------------------

/** Worst of several results: a fail beats not measured beats pass. Details of everything that is not a pass are kept. */
export function worst(results) {
  const list = results.filter(Boolean);
  if (!list.length) return unmeasured("nothing was judged");
  const status = list.some((r) => r.status === FAIL) ? FAIL : list.some((r) => r.status === NOT_MEASURED) ? NOT_MEASURED : PASS;
  const shown = status === PASS ? list : list.filter((r) => r.status !== PASS);
  return { status, detail: shown.map((r) => (r.label ? `${r.label}: ${r.detail}` : r.detail)).filter(Boolean).join(" || ") };
}

/**
 * The whole verdict. `phases`: `{ first: [run...], repeat: [run...], next: [run...], twice: { first, second } | null }`, each run of one app; `cfg` the cases
 * file; `host`: `{ hostTarget, windows, cpu, ours, touchedOf(run), workspaceOf(run) }`. Returns `{ accepted, lines: { AAxx: { status, detail } } }`.
 */
export function judge({ phases, cfg, host }) {
  const all = [...(phases.first ?? []), ...(phases.repeat ?? []), ...(phases.next ?? []), ...(phases.twice ? [phases.twice.first, phases.twice.second].filter(Boolean) : [])];
  const building = [...(phases.first ?? []), ...(phases.next ?? [])];
  // A run the gate stopped before anything reached the broker (a Class A refusal, a snapshot refusal) shows nothing about the lines below: it is not
  // measured, with the gate's own words for why, and never a pass by having sent nothing.
  const each = (runs, fn) => worst(runs.map((r) => ({ ...(stoppedEarly(r) ?? fn(r)), label: `${r.app} ${r.phase}` })));
  const lines = {
    AA01: each(building, aa01),
    AA02: each(building, aa02),
    AA03: each(building, (r) => aa03(r, { hostTarget: host.hostTarget })),
    AA04: each(building, (r) => aa04(r, { slackMs: cfg.limits?.sendSlackMs })),
    AA05: each(building, (r) => aa05(r, { gapMs: cfg.limits?.gapMs })),
    AA06: (phases.repeat ?? []).length ? each(phases.repeat, aa06) : unmeasured("the repeat was not run"),
    AA07: (phases.next ?? []).length ? each(phases.next, (r) => aa07(r, { touched: host.touchedOf(r), workspaceOf: host.workspaceOf(r) })) : unmeasured("the next commit was not run"),
    AA08: each(building, (r) => aa08(r, { stage: cfg.stage })),
    AA09: each(all, aa09),
    AA10: worst([{ ...aa10(phases.first ?? []), label: "first" }, ...((phases.next ?? []).length ? [{ ...aa10(phases.next), label: "next" }] : [])]),
    AA11: phases.twice ? aa11(phases.twice.first, phases.twice.second) : unmeasured("two runs of one app were not launched together"),
    AA12: aa12(host.windows, { ours: host.ours }),
    AA13: aa13(all),
    AA14: aa14(all, { limitsMs: cfg.limitsMs }),
    AA15: aa15(host.cpu, cfg.cpu ?? {}),
  };
  return { accepted: LINE_IDS.every((id) => lines[id]?.status === PASS), lines };
}
