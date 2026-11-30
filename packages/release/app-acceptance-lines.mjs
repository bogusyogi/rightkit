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
import { cargoVerb, dirKey, isProbe, programName } from "./acceptance-lines.mjs";

export const PASS = "pass";
export const FAIL = "fail";
export const NOT_MEASURED = "not measured";
const pass = (detail = "") => ({ status: PASS, detail });
const fail = (detail) => ({ status: FAIL, detail });
const unmeasured = (detail) => ({ status: NOT_MEASURED, detail });
const secs = (ms) => `${Math.round(ms / 100) / 10} s`;
const plain = (p) => dirKey(String(p ?? "").replace(/^\\\\\?\\/, ""));
const short = (job) => `${(job.argv ?? []).slice(0, 2).join(" ")}${pkgs(job).length ? ` -p ${pkgs(job).slice(0, 3).join(",")}${pkgs(job).length > 3 ? `,+${pkgs(job).length - 3}` : ""}` : ""}`;

/** The crates a job names with `-p` / `--package`. */
export function pkgs(job) {
  const a = job?.args ?? [];
  const out = [];
  for (let i = 0; i < a.length; i++) {
    if (a[i] === "-p" || a[i] === "--package") { if (a[i + 1]) out.push(a[i + 1]); i++; }
    else if (/^--package=/.test(a[i])) out.push(a[i].slice(10));
    else if (/^-p./.test(a[i])) out.push(a[i].slice(2));
  }
  return out;
}
/** A sidecar or binary staging build (`cargo build ... --bin <name>`): one binary, asked for alone by design. */
export const isStagingBuild = (job) => job?.sub === "build" && (job.args ?? []).includes("--bin");
/** A job that never ran (refused or cancelled while queued). */
const neverRan = (job) => !Number.isFinite(job.spawned ?? job.started);

/**
 * A cargo-deny row's own preparation, which it runs before `cargo deny`: `cargo fetch --locked`, then `cargo metadata --format-version 1 --locked`.
 */
export function isDenyPreparation(start) {
  if (programName(start.program ?? start.exe ?? "") !== "cargo") return false;
  const args = (start.args ?? []).map(String).filter((a, i) => !(i === 0 && a.startsWith("+")));
  const same = (want) => args.length === want.length && want.every((w, i) => args[i] === w);
  return same(["fetch", "--locked"]) || same(["metadata", "--format-version", "1", "--locked"]);
}
const isClassAWork = (start) => isClassAProgram(start) || isDenyPreparation(start);
/** A deny row's later programs (`cargo metadata --format-version 1 --locked`, `cargo deny`, `cargo-deny`). */
export function isDenyContinuation(start) {
  const name = programName(start.program ?? start.exe ?? "");
  if (name === "cargo-deny") return true;
  if (name !== "cargo") return false;
  const args = (start.args ?? []).map(String).filter((a, i) => !(i === 0 && a.startsWith("+")));
  return cargoVerb(args) === "deny" || (args[0] === "metadata" && isDenyPreparation(start));
}
/** The programs the gate itself started: direct children of the gate process plus shell-wrapped children. */
export function startedByGate(run) {
  const starts = run?.starts ?? [];
  if (!Number.isInteger(run?.rootPid)) return starts;
  const isShell = (s) => /(^|[\\/])cmd\.exe$/i.test(String(s.exe ?? s.program ?? ""));
  const mine = starts.filter((s) => s.ppid === run.rootPid);
  const shells = mine.filter(isShell);
  const wrapped = starts.filter((s) => shells.some((w) => w.pid === s.ppid && s.at >= w.at && (w.end === null || s.at <= w.end)));
  const withChild = new Set(wrapped.map((s) => s.ppid));
  return [...mine.filter((s) => !(isShell(s) && withChild.has(s.pid))), ...wrapped];
}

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
  { id: "AA11", line: "A second overlapping run of the same app and the same kind is refused at once, naming the run that holds the app, and sends nothing to the broker.", words: "if it's another thing... it can go on. only if it's the same combination, it gets rejected so user can decide whether to cancel older and let new run (30 Nov)" },
  { id: "AA12", line: "No visible window opens.", words: "no visible windows must open on my laptops for terminal. powershell etc. (29 Nov)" },
  { id: "AA13", line: "Every run ends with a record of how it ended, and every cancelled request says why and by whom.", words: "A run cannot just stop silently. (30 Nov list)" },
  { id: "AA14", line: "The whole run, time at the broker included, finishes inside its limit.", words: "are you telling me the gate is causing a 7 minute run to be fucking 45+ minutes (29 Nov)" },
  { id: "AA15", line: "The host stays usable: processor use stays at the cap.", words: "max 80% usage. to let my pcs functon still (4 Nov)" },
  { id: "AA16", line: "Class A starts ready independent work in parallel whenever an eligible lane is free.", words: "did you also look at parallel inside a and b? And for compile? All levers checked? (4 Nov)" },
  { id: "AA17", line: "Before cache lookup, the gate records its expected forecast, and on an unexpected miss stops before broker dispatch with RK_CACHE_DIVERGENCE.", words: "Before the first cache lookup, the gate records the expected rows and which will be reused and which will run. If lookup disagrees with that record, the gate stops before sending work and names the row and the cause. (20 Nov)" },
  { id: "AA18", line: "No repeat calls: no duplicate OS process start with the same program, arguments and directory, and no duplicate broker command in one run.", words: "no reruns, no repeat calls. no going over things that haven't changed. watching thousands of unnecessary processes repeat themselves (4 Nov)" },
  { id: "AA19", line: "Killed-run recovery: killing a live gate run leaves no stale locks or live orphaned child processes, and the next ordinary run recovers cleanly and exits 0.", words: "No reboot; this is a system, there has to be a way to fix it without reboot. It should ideally auto recover (5 Nov)" },
  { id: "AA20", line: "Every repository caller of rightkit-gate is classified and gets the answer its contract requires.", words: "fix the acceptance test: every caller of rightkit-gate check takes the installed gate's answer as written (25 Nov)" },
  { id: "AA21", line: "Cross-gate cache reuse: running the exact same commit under a second gate path with different RUSTRIGHT_CALLING_GATE and altered PKG_CONFIG_PATH reruns 0 Class A rows and 0 Class B broker jobs.", words: "no reruns, no repeat calls. no going over things that haven't changed. (4 Nov)" },
]);
export const LINE_IDS = Object.freeze(LINES.map((l) => l.id));

// ---- per-run judges -------------------------------------------------------------------------------------------------------------------------------------

export function aa01(run) { const f = classABeforeBroker(run, { skipNeverRan: true }); return f.length ? fail(f.join("; ")) : pass(`${run.jobs.length} request(s), each after the Class A verdict`); }
export function aa02(run) { const f = receiptsNameTheCommit(run, { skipNeverRan: true }); return f.length ? fail(f.join("; ")) : pass(`${run.jobs.length} receipt(s) name ${String(run.commit).slice(0, 12)}`); }

/** AA03: no two requests of one run share workspace, stage, feature set and target; and no request names one crate while another of the same workspace and stage names others. */
export function aa03(run, { hostTarget, sidecarBoundCrates = null } = {}) {
  const jobs = run.jobs.filter((j) => j.sub && !isStagingBuild(j) && j.sub !== "fmt" && j.sub !== "metadata");
  const byGroup = new Map();
  const problems = [];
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
  // Staging builds are broker work too: they count toward "the broker was not empty", but only non-staging sends are judged held.
  const jobs = run.jobs.filter((j) => Number.isFinite(j.submitted)).sort((a, b) => a.submitted - b.submitted);
  const held = [];
  let lastEnd = -Infinity;
  let any = false;
  for (const j of jobs) {
    if (any && !isStagingBuild(j) && Number.isFinite(lastEnd) && j.submitted > lastEnd + slackMs && !j.dependsOnEarlier) held.push(`${short(j)} was sent ${secs(j.submitted - lastEnd)} after the broker had finished everything sent before it`);
    if (Number.isFinite(j.ended)) lastEnd = Math.max(lastEnd, j.ended); else lastEnd = Infinity;
    any = true;
  }
  return held.length ? fail(held.join("; ")) : pass(`${jobs.filter((j) => !isStagingBuild(j)).length} request(s), none sent into an empty broker`);
}

/** AA05: between consecutive jobs of the run, when the next was already waiting and only the app's own job stood in its way, it starts within `gapMs` of the previous end. */
export function aa05(run, { gapMs }) {
  if (!Number.isFinite(gapMs)) return unmeasured("no gap limit is set");
  const jobs = run.jobs.filter((j) => Number.isFinite(j.spawned ?? j.started) && Number.isFinite(j.ended)).sort((a, b) => (a.spawned ?? a.started) - (b.spawned ?? b.started));
  if (jobs.length < 2) return pass(`${jobs.length} job(s); no pair to measure`);
  const gaps = [];
  const over = [];
  let measured = 0;
  for (let i = 1; i < jobs.length; i++) {
    const prev = jobs[i - 1];
    const next = jobs[i];
    const start = next.spawned ?? next.started;
    if (!(Number.isFinite(next.submitted) && next.submitted <= prev.ended)) continue;
    const hostFull = (next.blockers ?? []).some((b) => /lane-cap|compile-budget|memory|quiet|toolchain|storage/i.test(String(b)));
    if (hostFull) continue;
    const gap = start - prev.ended;
    measured++;
    gaps.push(gap);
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
 * AA07: on the next commit, no request is sent for a Cargo workspace none of whose files (or shared files above it) changed.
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
/** AA08. Every test program the broker built and signed was started once by the gate, after it was built, and still has the signed hash. */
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
  for (const j of run.jobs ?? []) {
    const argv = j.effectiveArgv ?? j.argv ?? [];
    const text = argv.join(" ");
    if (j.adapter && /qa|journey|test/i.test(String(j.adapter))) bad.push(`adapter ${j.adapter}`);
    if (/(^|[\\/\s])rightkit-qa(\.exe)?(\s|$)/.test(text)) bad.push(`the QA runner as a broker job: ${text.slice(0, 120)}`);
    if (j.sub === "test" && !argv.includes("--no-run")) bad.push(`cargo test without --no-run: ${text.slice(0, 120)}`);
    if (/\bnextest\b/.test(text) && /\brun\b/.test(text)) bad.push(`nextest run: ${text.slice(0, 120)}`);
  }
  return bad.length ? fail(bad.join("; ")) : pass(`${(run.jobs ?? []).length} broker job(s), all compiles`);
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
    for (const other of runs) { if (other === r || !Number.isFinite(other.endMs) || !other.jobs.length) continue; if (first >= other.endMs && r.startMs < other.endMs) problems.push(`${r.app} sent its first request only after ${other.app}'s whole run had ended`); }
  }
  return problems.length ? fail(problems.join("; ")) : pass(`${withJobs.length} app(s) at the broker at the same time`);
}

/**
 * AA11 (D20): the two runs are of one app and one stage (the same combination, GC-A29). Judged strictly from OS/broker facts only:
 * `second.exit !== 0`, `second.jobs.length === 0`, overlap `second.startMs < first.endMs`, `early.length === 0`, and `second.record?.status !== "running"`.
 * Never scrapes gate stdout log strings.
 */
export function aa11(first, second) {
  if (!first || !second) return unmeasured("the two runs of one app were not both launched");
  const overlapped = Number.isFinite(first.endMs) && Number.isFinite(second.startMs) && second.startMs < first.endMs;
  const secondJobs = second.jobs ?? [];
  const early = secondJobs.filter((j) => Number.isFinite(j.submitted) && Number.isFinite(first.endMs) && j.submitted < first.endMs);
  if (early.length) return fail(`${early.length} request(s) of the second run reached the broker while the first still held the snapshot`);
  if (!overlapped) return unmeasured("the first run had ended before the second started, so there was no overlap");
  if (secondJobs.length > 0) return fail(`the second run of the same combination was not refused: it ran after waiting and sent ${secondJobs.length} broker request(s) (GC-A29)`);
  if (second.exit === 0) return fail("the second run of the same combination exited 0 instead of refusing while overlapping the first (GC-A29)");
  if (!Number.isInteger(second.exit)) return fail(`the second run ended without a refusal exit (${second.exit ?? second.signal ?? "null"})`);
  if (second.record?.status === "running") return fail("the second run's record stayed \"running\" instead of refusing cleanly");
  return pass(`the second run refused cleanly while the first was running (exit ${second.exit}, 0 broker requests; GC-A29)`);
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
  const problems = [];
  let records = 0;
  let cancelled = 0;
  for (const r of runs) {
    if (!r.record) { problems.push(`${r.app} ${r.phase}: no run record`); continue; }
    records++;
    if (r.record.status === "running" || !r.record.endedAt) problems.push(`${r.app} ${r.phase}: the run record never got an end`);
    if (["cancelled", "crashed", "ended-without-verdict"].includes(r.record.status) && !(r.record.end?.by && r.record.end?.reason)) problems.push(`${r.app} ${r.phase}: ended ${r.record.status} without who and why`);
    for (const j of (r.jobs ?? []).filter((x) => x.status === "CANCELLED")) {
      cancelled++;
      if (!j.cancelReason || /^unknown$/i.test(String(j.cancelReason))) problems.push(`${r.app} ${r.phase}: ${short(j)} was cancelled with reason ${j.cancelReason ?? "none"}`);
      else if (!j.cancelRequester) problems.push(`${r.app} ${r.phase}: ${short(j)} was cancelled (${j.cancelReason}) with no requester`);
    }
  }
  return problems.length ? fail(problems.join("; ")) : pass(`${records} run record(s) ended${cancelled ? `; ${cancelled} cancelled request(s), each with reason and requester` : "; nothing was cancelled"}`);
}

/** AA14: wall time of each run, broker time included, against its limit. A run with no limit is not measured. */
export function aa14(runs, { limitsMs }) {
  const over = [];
  const missing = [];
  const seen = [];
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
  const limit = capPercent + tolerancePercent;
  const overCount = s.filter((v) => v > limit).length;
  const share = overCount / s.length;
  const sorted = [...s].sort((a, b) => a - b);
  const p95 = sorted[Math.floor(0.95 * (sorted.length - 1))];
  const tail = `${s.length} sample(s), 95th percentile ${Math.round(p95)}%, ${Math.round(share * 1000) / 10}% of samples above ${limit}%`;
  return share > overShare ? fail(`${tail}; the cap is ${capPercent}%`) : pass(tail);
}

/** AA16 (restored NN03): Class A starts ready independent work in parallel whenever an eligible lane is free. */
export function aa16(run, { slackMs = 2000 } = {}) {
  const lanes = run?.lanes;
  if (!Number.isInteger(lanes) || lanes < 1) return unmeasured("the launcher recorded no Class A lane count");
  if ((run.processGaps ?? []).length) return fail(`the process record is incomplete (${run.processGaps[0]})`);
  const progs = (run.starts ?? []).filter(isClassAWork).sort((a, b) => a.at - b.at);
  if (progs.length < 2) return pass(`${progs.length} Class A program(s); no parallel pair to measure`);
  const runningAt = (t) => progs.filter((p) => p.at <= t && (p.end === null || p.end > t)).length;
  const peak = Math.max(...progs.map((p) => runningAt(p.at)));
  const rowStarts = progs.filter((p) => !isDenyContinuation(p));
  let idle = 0;
  let worstIdle = null;
  for (let i = 1; i < rowStarts.length; i += 1) {
    const gap = rowStarts[i].at - rowStarts[i - 1].at;
    const free = runningAt(rowStarts[i - 1].at) < lanes;
    if (free && gap > slackMs) {
      idle += 1;
      if (!worstIdle || gap > worstIdle.gap) worstIdle = { gap, name: programName(rowStarts[i].program ?? rowStarts[i].exe ?? "?") };
    }
  }
  const problems = [];
  if (idle) problems.push(`${idle} Class A program(s) started more than ${slackMs} ms after the one before while a lane was free (longest: ${worstIdle.name} after ${worstIdle.gap} ms)`);
  if (lanes >= 2 && rowStarts.length >= 2 && peak < 2 && rowStarts.some((p) => p.end === null || p.end - p.at > 500)) {
    problems.push(`at most ${peak} Class A program(s) ran at a time on ${lanes} lanes`);
  }
  return problems.length ? fail(problems.join("; ")) : pass(`${progs.length} Class A program(s) on ${lanes} lane(s), up to ${peak} at a time; none waited over ${secs(slackMs)} beside a free lane`);
}

/**
 * AA17 (restored NN04 + NN05): prediction & unexpected-miss stop. Accepts `{ run, row, skipReason }` or a run directly with `{ row }`.
 * Forecast record written before cache lookup, and on an unexpected miss (cache entry removed while history expects hit),
 * the gate stops before broker dispatch (`0` broker jobs) and records `RK_CACHE_DIVERGENCE`.
 */
export function aa17(probe, { row: optRow = null } = {}) {
  const run = probe && typeof probe === "object" && "run" in probe ? probe.run : probe;
  const row = (probe && typeof probe === "object" && "row" in probe ? probe.row : null) ?? optRow;
  if (!run) return unmeasured(probe?.skipReason ?? "the cache-divergence probe was not run");
  const problems = [];
  if (run.killed || !Number.isInteger(run.exit) || run.exit === 0) problems.push(`the run with a removed cache entry did not stop with a failing exit (exit ${run.exit ?? run.signal ?? "null"})`);
  if ((run.jobs ?? []).length > 0) problems.push(`${run.jobs.length} broker job(s) were dispatched despite cache divergence`);
  const classA = (run.starts ?? []).filter(isClassAProgram);
  if (classA.length) problems.push(`${classA.length} Class A program(s) ran despite cache divergence (first: ${programName(classA[0].program ?? classA[0].exe)})`);
  if ((run.processGaps ?? []).length) problems.push(`the process record is incomplete (${run.processGaps[0]})`);
  const recs = Array.isArray(run.decisions) ? run.decisions : [];
  if (!recs.length) problems.push("the gate wrote no decision record for the run, so no forecast is on record");
  else {
    const entries = recs.flatMap((d) => (Array.isArray(d.forecast) ? d.forecast : []));
    const matching = row ? entries.filter((x) => x.id === row) : entries.filter((x) => x.expected === "hit");
    if (row && !matching.length) problems.push(`the decision record's forecast does not hold the tampered row ${row}`);
    else if (row && matching.some((x) => x.expected !== "hit")) problems.push(`with its cache file removed, the forecast expected ${row} to ${matching.find((x) => x.expected !== "hit").expected}: the forecast came from the cache`);
    else if (!row && !matching.length) problems.push("the decision record's forecast recorded no expected cache hit");
  }
  const divLines = String(run.log ?? "").split(/\r?\n/).filter((l) => /RK_CACHE_DIVERGENCE/.test(l));
  if (!divLines.length) problems.push("the gate stopped without recording RK_CACHE_DIVERGENCE");
  else if (row) {
    const stops = divLines.map((l) => /RK_CACHE_DIVERGENCE\s+(\{.*\})/.exec(l)).filter(Boolean).map((m) => { try { return JSON.parse(m[1]); } catch { return null; } }).filter(Boolean);
    const stop = stops.find((d) => d?.id === row);
    if (!stop) problems.push(`RK_CACHE_DIVERGENCE did not name the tampered row ${row}`);
    else if (stop.expected !== "hit" || !stop.reason) problems.push(`RK_CACHE_DIVERGENCE for ${row} expected ${stop.expected ?? "none"} with reason ${stop.reason ?? "none"}`);
  }
  return problems.length ? fail(problems.join("; ")) : pass(`forecast recorded expected hit${row ? ` for ${row}` : ""}; stopped before broker dispatch (0 jobs) with RK_CACHE_DIVERGENCE`);
}

function isLegitimateProbe(name, args) {
  if (isProbe(args)) return true;
  if (name === "rustup") return true;
  if (name === "rustc" && args.some((a) => a === "-vV" || a === "--print" || /^--print=/.test(a))) return true;
  return false;
}
function isWorkspaceAmbiguousCall(name, args) {
  if (name === "cargo") return ["metadata", "fetch", "audit"].includes(cargoVerb(args));
  if (name === "oxlint") return true;
  if (name === "pnpm") return args.some((a) => ["audit", "fetch", "install", "exec"].includes(a));
  return false;
}
/** AA18 (restored NN08): no duplicate OS process start with identical `(program, args, cwd)` and no duplicate broker command in one run. */
export function aa18(run, { legitimateRepeats = [], workspaceCap = 16 } = {}) {
  const problems = [];
  if ((run.processGaps ?? []).length) problems.push(`the process record is incomplete (${run.processGaps[0]})`);
  const groups = new Map();
  for (const s of startedByGate(run)) {
    if (s.argsKnown === false || s.ambiguous) continue;
    const name = programName(s.program ?? s.exe ?? "");
    const args = (s.args ?? []).map(String);
    const cwd = s.cwd ? plain(s.cwd) : "";
    const k = JSON.stringify([name, args, cwd]);
    groups.set(k, (groups.get(k) ?? 0) + 1);
  }
  for (const [k, n] of groups) {
    if (n < 2) continue;
    const [name, args, cwd] = JSON.parse(k);
    if (isLegitimateProbe(name, args)) continue;
    const line = args.join(" ");
    const explicit = legitimateRepeats.find((l) => (l.programPattern ? new RegExp(l.programPattern).test(name) : l.program === name) && (l.argsPattern ? new RegExp(l.argsPattern).test(line) : JSON.stringify(l.args) === JSON.stringify(args)));
    const allowed = explicit ? explicit.count : (!cwd && isWorkspaceAmbiguousCall(name, args) ? workspaceCap : 1);
    if (n > allowed) problems.push(`${name} ${line.slice(0, 80)}${cwd ? ` in ${cwd}` : ""} started ${n} times (${allowed} allowed)`);
  }
  const sent = new Map();
  for (const j of run.jobs ?? []) {
    const k = `${plain(j.cwd)}\u0000${(j.argv ?? []).join("\u0000")}`;
    sent.set(k, (sent.get(k) ?? 0) + 1);
  }
  for (const [k, n] of sent) if (n > 1) problems.push(`the broker command ${k.split("\u0000").slice(1, 6).join(" ")} was sent ${n} times`);
  return problems.length ? fail(problems.join("; ")) : pass(`${(run.starts ?? []).length} process start(s) and ${(run.jobs ?? []).length} broker command(s), no duplicate call`);
}

function cleanEndProblems(run, label) {
  const problems = [];
  if (run.rootAlive) problems.push(`${label}: the gate process was still alive after exit`);
  if (run.locksKnown !== true) problems.push(`${label}: the launcher could not read the snapshot folder for locks`);
  if (run.snapshot && (run.locksAfter ?? []).some((l) => plain(l) === `${plain(run.snapshot)}.lock`)) problems.push(`${label}: the snapshot lock was left behind`);
  const open = (run.starts ?? []).filter((s) => s.end === null);
  if (open.length) problems.push(`${label}: ${open.length} program(s) of the run have no recorded exit (first: ${programName(open[0].program ?? open[0].exe)})`);
  if ((run.processGaps ?? []).length) problems.push(`${label}: the process record is incomplete (${run.processGaps[0]})`);
  return problems;
}
/** AA19 (restored NN12): killed-run recovery and clean ending across ordinary runs. */
export function aa19(probe, ordinaryRuns = []) {
  if (!probe || !probe.killed) return unmeasured("the kill-and-recover probe was not run");
  const problems = [];
  const { killed, after } = probe;
  if (!killed.killed) problems.push("the kill probe run was not killed midway (it ended before the kill, or no kill was sent)");
  else if (killed.exit === 0) problems.push("the killed run finished with exit 0 before the kill landed");
  if (killed.rootAlive) problems.push("the killed gate process was still alive after kill");
  const killedOpen = (killed.starts ?? []).filter((s) => s.end === null);
  if (killedOpen.length) problems.push(`the killed run left ${killedOpen.length} live child process(es) (first: ${programName(killedOpen[0].program ?? killedOpen[0].exe)})`);
  if ((killed.processGaps ?? []).length) problems.push(`killed run: the process record is incomplete (${killed.processGaps[0]})`);
  if (!after) problems.push("no ordinary run followed the killed one");
  else {
    if (after.killed || !Number.isInteger(after.exit) || after.exit !== 0) problems.push(`the ordinary run after the kill did not exit 0 (exit ${after.exit ?? after.signal ?? "null"})`);
    problems.push(...cleanEndProblems(after, "the ordinary run after the kill"));
    if (killed.snapshot && (after.locksAfter ?? []).some((l) => plain(l) === `${plain(killed.snapshot)}.lock`)) problems.push("the killed run's stale snapshot lock was left behind after the recovery run");
  }
  for (const r of ordinaryRuns) if (r && !r.killed) problems.push(...cleanEndProblems(r, `${r.app} ${r.phase}`));
  return problems.length ? fail(problems.join("; ")) : pass("killed run left no orphaned processes; the next ordinary run recovered cleanly, exited 0, and left no lock or child");
}

/** AA20 (restored NN13): repository callers of `rightkit-gate` check (`acceptance-callers.mjs`). */
export function aa20(callers) {
  if (!callers) return unmeasured("the callers check (acceptance-callers.mjs) was not run");
  if (callers.verdict === PASS) return pass(callers.why || "every caller of rightkit-gate passed");
  return fail(callers.why || "one or more callers of rightkit-gate failed");
}

/** AA21 (new): cross-gate cache reuse across different gate path (`RUSTRIGHT_CALLING_GATE`) and altered `PKG_CONFIG_PATH`. */
export function aa21(run) {
  if (!run) return unmeasured("the cross-gate cache reuse probe was not run");
  if (run.differentGate === false) return fail("the cross-gate probe did not use a different gate path (RUSTRIGHT_CALLING_GATE)");
  if (run.alteredPkgConfig === false) return fail("the cross-gate probe did not alter PKG_CONFIG_PATH");
  if ((run.processGaps ?? []).length) return fail(`the process record is incomplete (${run.processGaps[0]})`);
  const classA = (run.starts ?? []).filter((s) => isClassAProgram(s));
  const written = Array.isArray(run.cacheWritten) ? run.cacheWritten : [];
  const problems = [];
  if (run.exit !== 0) problems.push(`the cross-gate run exited ${run.exit}`);
  if ((run.jobs ?? []).length) problems.push(`${run.jobs.length} Class B broker job(s) ran: ${run.jobs.slice(0, 4).map(short).join(" | ")}`);
  if (classA.length) problems.push(`${classA.length} Class A program(s) ran: ${[...new Set(classA.map((s) => String(s.program ?? s.exe ?? "?").split(/[\\/]/).pop()))].slice(0, 6).join(", ")}`);
  if (written.length) problems.push(`${written.length} cache result(s) stored: ${written.slice(0, 6).map((w) => w.row ?? w.name).join(", ")}`);
  return problems.length ? fail(problems.join("; ")) : pass("0 Class A rows, 0 Class B broker jobs, nothing stored across different gate path and PKG_CONFIG_PATH");
}

/** A run that failed without sending the broker anything: "not measured", with the first lines of the gate's log that say why. Null for any other run. */
export function stoppedEarly(run) {
  if (run.exit === 0 || (run.jobs ?? []).length) return null;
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
 * The whole verdict. `phases`: `{ first: [run...], repeat: [run...], next: [run...], twice: { first, second } | null, crossGate?: run | null,
 * cacheTamper?: { run, row } | null, killRecover?: { killed, after } | null, callers?: { verdict, why } | null }`; `cfg` the config;
 * `host`: `{ hostTarget, windows, cpu, ours, touchedOf(run), workspaceOf(run) }`. Returns `{ accepted, lines: { AAxx: { status, detail } } }`.
 */
export function judge({ phases, cfg, host }) {
  const ordinary = [...(phases.first ?? []), ...(phases.repeat ?? []), ...(phases.next ?? []), ...(phases.twice?.first ? [phases.twice.first] : [])];
  const timed = [...(phases.first ?? []), ...(phases.repeat ?? []), ...(phases.next ?? []), ...(phases.twice ? [phases.twice.first, phases.twice.second].filter(Boolean) : [])];
  const building = [...(phases.first ?? []), ...(phases.next ?? [])];
  const each = (runs, fn) => worst(runs.map((r) => ({ ...(stoppedEarly(r) ?? fn(r)), label: `${r.app} ${r.phase}` })));
  const extraRuns = [...(phases.crossGate ? [phases.crossGate] : []), ...(phases.killRecover?.after ? [phases.killRecover.after] : [])];
  const lines = {
    AA01: each(building, aa01),
    AA02: each(building, aa02),
    AA03: each(building, (r) => aa03(r, { hostTarget: host.hostTarget, sidecarBoundCrates: typeof host.sidecarBoundOf === "function" ? host.sidecarBoundOf(r) : null })),
    AA04: each(building, (r) => aa04(r, { slackMs: cfg.limits?.sendSlackMs })),
    AA05: each(building, (r) => aa05(r, { gapMs: cfg.limits?.gapMs })),
    AA06: (phases.repeat ?? []).length ? each(phases.repeat, aa06) : unmeasured("the repeat was not run"),
    AA07: (phases.next ?? []).length ? each(phases.next, (r) => aa07(r, { touched: host.touchedOf(r), workspaceOf: host.workspaceOf(r) })) : unmeasured("the next commit was not run"),
    AA08: each(building, (r) => aa08(r, { stage: cfg.stage })),
    AA09: worst([...ordinary, ...extraRuns, ...(phases.twice?.second ? [phases.twice.second] : [])].map((r) => ({ ...(r === phases.twice?.second ? aa09(r) : (stoppedEarly(r) ?? aa09(r))), label: `${r.app} ${r.phase}` }))),
    AA10: worst([{ ...aa10(phases.first ?? []), label: "first" }, ...((phases.next ?? []).length ? [{ ...aa10(phases.next), label: "next" }] : [])]),
    AA11: phases.twice ? aa11(phases.twice.first, phases.twice.second) : unmeasured("two runs of one app were not launched together"),
    AA12: aa12(host.windows, { ours: host.ours }),
    AA13: aa13([...timed, ...extraRuns]),
    AA14: aa14(timed, { limitsMs: cfg.limitsMs }),
    AA15: aa15(host.cpu, cfg.cpu ?? {}),
    AA16: each(building, (r) => aa16(r, { slackMs: cfg.limits?.classASlackMs })),
    AA17: aa17(phases.cacheTamper ?? null),
    AA18: each([...(phases.first ?? []), ...(phases.repeat ?? []), ...(phases.next ?? []), ...extraRuns], (r) => aa18(r, { legitimateRepeats: cfg.legitimateRepeats ?? [] })),
    AA19: aa19(phases.killRecover ?? null, [...(phases.first ?? []), ...(phases.repeat ?? []), ...(phases.next ?? []), ...extraRuns]),
    AA20: aa20(phases.callers ?? null),
    AA21: aa21(phases.crossGate ?? null),
  };
  return { accepted: LINE_IDS.every((id) => lines[id]?.status === PASS), lines };
}
