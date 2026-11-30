// Facts of one gate run and what they must show, for the real-app acceptance (app-acceptance-lines.mjs judges with them, app-acceptance-run.mjs reads
// each run with factsOfRun). This file holds no cases and decides no acceptance: the seven fixture cases and their thirteen lines that lived here
// (GC-A27, 24 to 29 Nov 2026) are removed with the fixture repository. The file keeps its name because the broker installer names it when it checks
// which files judged a gate (rustright trusted_gate.rs APP_JUDGE_FILES).
import fs from "node:fs";
import path from "node:path";
import { cargoVerb, dirKey, isProbe, programName, readRunDir, runFacts, valuesOf } from "./acceptance-lines.mjs";
export const PASS = "pass"; export const FAIL = "fail";
const verdict = (fails, passWhy) => (fails.length ? { verdict: FAIL, why: fails.slice(0, 6).join("; ") + (fails.length > 6 ? `; and ${fails.length - 6} more` : "") } : { verdict: PASS, why: passWhy });
const plain = (p) => dirKey(String(p ?? "").replace(/^\\\\\?\\/, ""));
// ---- reading a run's facts ------------------------------------------------------------------------------------------------------------------------------
/** A Class A row's own program: a tool the gate starts for a row, not a version probe. Rows that run inside the gate start none (limit 1). */
export function isClassAProgram(start) {
  const name = programName(start.program); const args = (start.args ?? []).map(String);
  if (isProbe(args)) return false;
  if (["rustfmt", "actionlint", "shellcheck", "cargo-deny", "cargo-audit", "oxlint", "tsc"].includes(name)) return true;
  const absolute = (a) => /^([a-z]:[\\/]|[\\/])/i.test(a);
  if (name === "node" && args.includes("--check")) return args.filter((a) => !a.startsWith("-")).every((a) => !absolute(a)); // a tracked file, named relative to the snapshot; never a build output
  if (name === "node") return args.some((a) => /[\\/]pnpm\.(c|m)?js$/i.test(a) && args.some((b) => ["audit", "exec"].includes(b)));
  if (name === "pnpm") return args.some((a) => ["audit", "exec"].includes(a));
  if (name === "cargo") return ["deny", "audit"].includes(cargoVerb(args));
  return false;
}
/** The workspace, verb, feature flags and targets of a broker job: what AA03 counts requests by. A command that names no --target builds for the host. */
export function groupOf(job, hostTarget) {
  const args = job.args ?? []; const snap = plain(job.gate?.snapshot); const cwd = plain(job.cwd);
  const workspace = snap && cwd.startsWith(snap) ? cwd.slice(snap.length).replace(/^\//, "") || "." : cwd;
  const named = valuesOf(args, "--target"); const feats = valuesOf(args, "--features", "-F");
  const crates = valuesOf(args, "--package", "-p");
  // An unqualified --features name applies to the selected package only in Cargo semantics: with one -p it names
  // that crate's feature, so two solo rows for different crates are different feature sets, not one split group.
  const scopedFeats = crates.length === 1 ? feats.flatMap((f) => String(f).split(/[,\s]+/).filter(Boolean).map((name) => (name.includes("/") ? name : `${crates[0]}/${name}`))) : feats;
  const features = args.includes("--all-features") ? "--all-features" : scopedFeats.length ? `--features ${scopedFeats.join(",")}` : "";
  return { workspace, verb: job.sub, targets: (named.length ? [...new Set(named)] : [hostTarget]).sort(), features, crates };
}
const jobName = (j) => `broker job ${j.jobId ?? "(no id)"}`;
const firstSubmission = (run) => Math.min(...run.jobs.map((j) => j.submitted).filter(Number.isFinite));

// ---- the checks one run can be given, whatever the case ---------------------------------------------------------------------------------------------------
/** Every run (AA02): each broker receipt verifies, names the selected commit and its tree, and says the snapshot was unchanged. */
/** A job the broker refused before it started (no signed start, not a success) built nothing: a run killed under it leaves one. Skipped only where the caller says so: anywhere else an unstarted refusal may be a job sent before Class A, which AA01 must see. */
export const neverRan = (j) => !Number.isFinite(j.started) && j.status !== "SUCCEEDED";
export function receiptsNameTheCommit(run, { skipNeverRan = false } = {}) {
  const fails = (run.foreignJobs ?? []).filter((x) => !(skipNeverRan && neverRan(x))).map((j) => `${jobName(j)} ran for this repository during the run but not from its snapshot of the selected commit (cwd ${j.cwd})`);
  for (const j of run.jobs.filter((x) => !(skipNeverRan && neverRan(x)))) {
    if (!j.verified) { fails.push(`${jobName(j)}: its receipt does not verify (${(j.problems ?? []).join("; ") || "no reason given"})`); continue; }
    if (j.gate?.commit !== run.commit) fails.push(`${jobName(j)} is signed for commit ${String(j.gate?.commit).slice(0, 12)}, not the selected ${String(run.commit).slice(0, 12)}`);
    if (!run.tree || j.gate?.tree !== run.tree) fails.push(`${jobName(j)} is signed for tree ${String(j.gate?.tree).slice(0, 12)}, not the selected commit's ${String(run.tree).slice(0, 12)}`);
    // In the kill case a job the kill cancelled (owner lost) never reached its post-checks, so the broker cannot sign the snapshot unchanged; its commit and
    // tree are still held above, and its outputs are never admitted. Seen when the kill landed after submission (final run, 2026-11-25).
    const killedUnder = skipNeverRan && j.status === "CANCELLED" && j.postChecksRan === false && j.reaped === true;
    if (j.gate?.snapshotUnchanged !== true && !killedUnder) fails.push(`${jobName(j)}: the broker did not sign that the snapshot was unchanged`);
  }
  return fails;
}
/** A run that reached the broker (AA01): the Class A verdict file the receipts name is older than the first signed submission, and every Class A program ended before it. */
export function classABeforeBroker(run, { skipNeverRan = false } = {}) {
  const fails = []; if (skipNeverRan) { run = { ...run, jobs: run.jobs.filter((x) => !neverRan(x)) }; if (!run.jobs.length) return []; } else if (!run.jobs.length) return ["no broker receipt exists, so the order of Class A and the first submission cannot be shown"];
  const first = firstSubmission(run); if (!Number.isFinite(first)) return ["no broker receipt signs a usable start time and waits, so the first submission time is not known"];
  // Each job against the verdict file its own receipt names: that file, as the launcher lists it after the run, must be older than the job's signed submission.
  // A file written later was not this run's verdict when the job was sent (an older run's file of the same name was what the broker read).
  for (const j of run.jobs) {
    if (!j.gate?.classA) continue; const name = path.basename(plain(j.gate.classA)); const at = run.verdicts?.[name.toLowerCase()];
    if (!Number.isFinite(at)) fails.push(`the Class A verdict file ${name} that ${jobName(j)} names is not in the launcher's listing`);
    else if (!Number.isFinite(j.submitted) || at >= j.submitted) fails.push(`${jobName(j)} (cargo ${j.sub}) was submitted at ${new Date(j.submitted).toISOString()}, before the Class A verdict file it names was written (${name}, ${new Date(at).toISOString()})`);
  }
  if (run.jobs.some((j) => !j.gate?.classA)) fails.push("a broker receipt names no Class A verdict file");
  const late = run.starts.filter(isClassAProgram).filter((s) => s.end === null || s.end > first);
  if (late.length) fails.push(`${late.length} Class A program(s) had not ended at the first submission (first: ${programName(late[0].program)})`);
  if (run.processGaps.length) fails.push(`the process record is incomplete (${run.processGaps[0]})`);
  return fails;
}
/** A run that built tests (AA08): the broker compiled them without running them and signed each program's hash; the gate started exactly those programs, after they were built. */
export function testsBuiltByBrokerRunByGate(run, { notRunHere = () => false } = {}) {
  // `notRunHere(job)`: the test programs of this build belong to a later stage than the one the run stopped at (an end-to-end crate's programs run in
  // qualify, against the built app). In such a run the gate must start none of them; they are still built by the broker and signed.
  const fails = []; const tests = run.jobs.filter((j) => j.sub === "test");
  if (!tests.length) return ["no broker receipt is a test build, so that the broker compiled the tests is not shown"];
  const signed = new Map();
  for (const j of tests) {
    if (!j.verified) { fails.push(`${jobName(j)}: its receipt does not verify`); continue; }
    if (!(j.effectiveArgv ?? j.argv ?? []).includes("--no-run")) fails.push(`${jobName(j)} is a cargo test the broker ran without --no-run: the broker ran the tests`);
    if (!Array.isArray(j.testExecutables)) { fails.push(`${jobName(j)} signs no list of test programs`); continue; }
    for (const exe of j.testExecutables) {
      const file = typeof exe === "string" ? exe : exe?.path; const digest = typeof exe === "object" ? exe?.sha256 : null;
      if (typeof file !== "string" || typeof digest !== "string") { fails.push(`${jobName(j)} lists a test program with no path or no hash`); continue; }
      signed.set(plain(file), { file, digest, ended: j.ended, later: notRunHere(j) === true });
    }
  }
  if (!signed.size && !fails.length) fails.push("the test builds sign no test program at all, so there was nothing for the gate to run");
  for (const [key, s] of signed) {
    const ran = run.starts.filter((p) => plain(p.exe) === key);
    if (s.later) { if (ran.length) fails.push(`${path.basename(s.file)} was started ${ran.length} time(s) in a stage that does not run it`); }
    else if (ran.length !== 1) fails.push(`${path.basename(s.file)} was started ${ran.length} times by the gate, not once`);
    if (ran.some((p) => Number.isFinite(s.ended) && p.at < s.ended)) fails.push(`${path.basename(s.file)} was started before the broker finished building it`);
    const now = run.imageNow?.[key];
    if (now !== s.digest) fails.push(`${path.basename(s.file)} does not have the signed hash after the run (${String(now).slice(0, 12)} against ${s.digest.slice(0, 12)})`);
  }
  // A test program the gate started that no receipt signs was not built by the broker (cargo puts test programs under deps/).
  const unsigned = run.starts.filter((p) => /[\\/]deps[\\/][^\\/]+-[0-9a-f]{16}(\.exe)?$/i.test(String(p.exe)) && !signed.has(plain(p.exe)));
  if (unsigned.length) fails.push(`the gate started ${unsigned.length} test program(s) no receipt signs (first: ${path.basename(unsigned[0].exe)})`);
  if (run.processGaps.length) fails.push(`the process record is incomplete (${run.processGaps[0]})`);
  return fails;
}
// ---- gathering the facts of one run folder ------------------------------------------------------------------------------------------------------------------
/** The facts of a launched run, from its folder (acceptance-launch.mjs) and the broker's receipts. `killed` is the caller's: the launcher knows a kill only as a signal. */
export function factsOfRun(dir, { repo, receiptsDir, verify = null, killed = false, imageNow = null } = {}) {
  const read = readRunDir(dir, { repo, receiptsDir, verify }); const f = runFacts(read); const launch = read.launch ?? {};
  const json = (p) => { try { return JSON.parse(fs.readFileSync(p, "utf8")); } catch { return null; } };
  const sideBefore = json(path.join(dir, "before", "side-folders.json")); const sideAfter = json(path.join(dir, "side-folders-after.json"));
  const verdicts = {}; for (const [name, v] of Object.entries(sideAfter?.verdicts ?? {})) verdicts[String(name).toLowerCase()] = v[1];
  const newDecisions = Object.keys(sideAfter?.decisions ?? {}).filter((n) => !sideBefore?.decisions?.[n]);
  const decisions = newDecisions.map((n) => json(path.join(sideAfter.decisionDir, n))).filter((d) => d && (!d.commit || d.commit === launch.commit));
  let log = ""; try { log = fs.readFileSync(path.join(dir, "gate.log"), "utf8"); } catch { log = ""; }
  const start = Date.parse(launch.startedAt); const end = Date.parse(launch.endedAt);
  const inRun = f.jobs.filter((j) => !Number.isFinite(j.submitted) || ((!Number.isFinite(start) || j.submitted >= start - 1000) && (!Number.isFinite(end) || j.submitted <= end + 1000)));
  // This run's jobs: the ones signed for its commit, or run in its snapshot (another repository's builds share the broker and the receipts folder).
  const logSnap = snapshotIn(log) ? plain(snapshotIn(log)) : null;
  const mine = inRun.filter((j) => j.gate?.commit === launch.commit || (logSnap !== null && (plain(j.gate?.snapshot) === logSnap || plain(j.cwd).startsWith(logSnap))));
  const snapshot = mine.map((j) => j.gate?.snapshot).find(Boolean) ?? snapshotIn(log);
  // Jobs of THIS repository in the run's window that are not this run's: built from the working checkout, or in the snapshot under another commit. They
  // were dropped before the receipts were judged (review 2026-11-25 #7). Other repositories' jobs share the broker under normal load and are not counted (Gemini, 2026-11-25).
  const repoKey = repo ? plain(repo) : null;
  const foreignJobs = inRun.filter((j) => !mine.includes(j) && ((repoKey && plain(j.cwd).startsWith(repoKey)) || (logSnap !== null && (plain(j.gate?.snapshot) === logSnap || plain(j.cwd).startsWith(logSnap)))));
  return {
    foreignJobs,
    dir, startMs: Number.isFinite(start) ? start : NaN, commit: launch.commit ?? null, tree: read.git?.tree ?? null, exit: launch.exit ?? null, signal: launch.signal ?? null, killed: killed || !!launch.signal,
    durationMs: Number.isFinite(start) && Number.isFinite(end) ? end - start : NaN, lanes: launch.lanes ?? null, log,
    jobs: mine, starts: f.starts, rootPid: f.root?.pid ?? null, processGaps: f.gaps, cacheWritten: json(path.join(dir, "cache-written.json")), verdicts, decisions,
    locksAfter: launch.afterRun?.locks ?? [], locksKnown: launch.afterRun?.locksKnown === true, rootAlive: launch.afterRun?.rootAlive === true, snapshot, imageNow,
  };
}
const snapshotIn = (log) => /snapshot (\S+?) is commit [0-9a-f]{40}/.exec(String(log))?.[1] ?? null;

