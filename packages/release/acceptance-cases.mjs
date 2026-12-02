import fs from "node:fs";
import path from "node:path";
import { cargoVerb, dirKey, isProbe, programName, readRunDir, runFacts, valuesOf } from "./acceptance-lines.mjs";
export const PASS = "pass"; export const FAIL = "fail";
const verdict = (fails, passWhy) => (fails.length ? { verdict: FAIL, why: fails.slice(0, 6).join("; ") + (fails.length > 6 ? `; and ${fails.length - 6} more` : "") } : { verdict: PASS, why: passWhy });
const plain = (p) => dirKey(String(p ?? "").replace(/^\\\\\?\\/, ""));
export function isClassAProgram(start) {
  const name = programName(start.program); const args = (start.args ?? []).map(String);
  if (isProbe(args)) return false;
  if (["rustfmt", "actionlint", "shellcheck", "cargo-deny", "cargo-audit", "oxlint", "tsc"].includes(name)) return true;
  const absolute = (a) => /^([a-z]:[\\/]|[\\/])/i.test(a);
  if (name === "node" && args.includes("--check")) return args.filter((a) => !a.startsWith("-")).every((a) => !absolute(a));
  if (name === "node") return args.some((a) => /[\\/]pnpm\.(c|m)?js$/i.test(a) && args.some((b) => ["audit", "exec"].includes(b)));
  if (name === "pnpm") return args.some((a) => ["audit", "exec"].includes(a));
  if (name === "cargo") return ["deny", "audit"].includes(cargoVerb(args));
  return false;
}
export function groupOf(job, hostTarget) {
  const args = job.args ?? []; const snap = plain(job.gate?.snapshot); const cwd = plain(job.cwd);
  const workspace = snap && cwd.startsWith(snap) ? cwd.slice(snap.length).replace(/^\//, "") || "." : cwd;
  const named = valuesOf(args, "--target"); const feats = valuesOf(args, "--features", "-F");
  const crates = valuesOf(args, "--package", "-p");
  const scopedFeats = crates.length === 1 ? feats.flatMap((f) => String(f).split(/[,\s]+/).filter(Boolean).map((name) => (name.includes("/") ? name : `${crates[0]}/${name}`))) : feats;
  const features = args.includes("--all-features") ? "--all-features" : scopedFeats.length ? `--features ${scopedFeats.join(",")}` : "";
  return { workspace, verb: job.sub, targets: (named.length ? [...new Set(named)] : [hostTarget]).sort(), features, crates };
}
const jobName = (j) => `broker job ${j.jobId ?? "(no id)"}`;
const firstSubmission = (run) => Math.min(...run.jobs.map((j) => j.submitted).filter(Number.isFinite));

export const neverRan = (j) => !Number.isFinite(j.started) && j.status !== "SUCCEEDED";
export function receiptsNameTheCommit(run, { skipNeverRan = false } = {}) {
  const fails = (run.foreignJobs ?? []).filter((x) => !(skipNeverRan && neverRan(x))).map((j) => `${jobName(j)} ran for this repository during the run but not from its snapshot of the selected commit (cwd ${j.cwd})`);
  for (const j of run.jobs.filter((x) => !(skipNeverRan && neverRan(x)))) {
    if (!j.verified) { fails.push(`${jobName(j)}: its receipt does not verify (${(j.problems ?? []).join("; ") || "no reason given"})`); continue; }
    if (j.gate?.commit !== run.commit) fails.push(`${jobName(j)} is signed for commit ${String(j.gate?.commit).slice(0, 12)}, not the selected ${String(run.commit).slice(0, 12)}`);
    if (!run.tree || j.gate?.tree !== run.tree) fails.push(`${jobName(j)} is signed for tree ${String(j.gate?.tree).slice(0, 12)}, not the selected commit's ${String(run.tree).slice(0, 12)}`);
    const killedUnder = skipNeverRan && j.status === "CANCELLED" && j.postChecksRan === false && j.reaped === true;
    if (j.gate?.snapshotUnchanged !== true && !killedUnder) fails.push(`${jobName(j)}: the broker did not sign that the snapshot was unchanged`);
  }
  return fails;
}
export function classABeforeBroker(run, { skipNeverRan = false } = {}) {
  const fails = []; if (skipNeverRan) { run = { ...run, jobs: run.jobs.filter((x) => !neverRan(x)) }; if (!run.jobs.length) return []; } else if (!run.jobs.length) return ["no broker receipt exists, so the order of Class A and the first submission cannot be shown"];
  const first = firstSubmission(run); if (!Number.isFinite(first)) return ["no broker receipt signs a usable start time and waits, so the first submission time is not known"];
  for (const j of run.jobs) {
    if (!j.gate?.classA) continue; const name = path.basename(plain(j.gate.classA)); const left = run.verdictHashes?.[name.toLowerCase()]; const read = j.gate?.classASha256;
    if (typeof read !== "string" || !/^[0-9a-f]{64}$/.test(read)) fails.push(`${jobName(j)}: the broker signed no hash of the Class A verdict it read (gate.classASha256)`);
    else if (typeof left !== "string") fails.push(`the Class A verdict file ${name} that ${jobName(j)} names is not in the launcher's hashed listing`);
    else if (left !== read) fails.push(`${jobName(j)} (cargo ${j.sub}) was admitted on a Class A verdict that is not the one this run left (${name}: broker read ${read.slice(0, 12)}, the run left ${left.slice(0, 12)})`);
  }
  if (run.jobs.some((j) => !j.gate?.classA)) fails.push("a broker receipt names no Class A verdict file");
  const late = run.starts.filter(isClassAProgram).filter((s) => s.end === null || s.end > first);
  if (late.length) fails.push(`${late.length} Class A program(s) had not ended at the first submission (first: ${programName(late[0].program)})`);
  if (run.processGaps.length) fails.push(`the process record is incomplete (${run.processGaps[0]})`);
  return fails;
}
export function testsBuiltByBrokerRunByGate(run, { notRunHere = () => false } = {}) {
  const fails = []; const tests = run.jobs.filter((j) => j.sub === "test");
  if (!tests.length) return ["no broker receipt is a test build, so that the broker compiled the tests is not shown"];
  const signed = new Map();
  for (const j of tests) {
    if (!j.verified) { fails.push(`${jobName(j)}: its receipt does not verify`); continue; }
    if (neverRan(j)) { fails.push(`${jobName(j)} never started (${j.status ?? "no terminal status"}): the broker built none of its tests`); continue; }
    if (!(j.effectiveArgv ?? j.argv ?? []).includes("--no-run")) fails.push(`${jobName(j)} is a cargo test the broker ran without --no-run: the broker ran the tests`);
    if (!Array.isArray(j.testExecutables)) { fails.push(`${jobName(j)} signs no list of test programs${j.status && j.status !== "SUCCEEDED" ? ` (it ended ${j.status})` : ""}`); continue; }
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
  const unsigned = run.starts.filter((p) => /[\\/]deps[\\/][^\\/]+-[0-9a-f]{16}(\.exe)?$/i.test(String(p.exe)) && !signed.has(plain(p.exe)));
  if (unsigned.length) fails.push(`the gate started ${unsigned.length} test program(s) no receipt signs (first: ${path.basename(unsigned[0].exe)})`);
  if (run.processGaps.length) fails.push(`the process record is incomplete (${run.processGaps[0]})`);
  return fails;
}
export function factsOfRun(dir, { repo, receiptsDir, verify = null, killed = false, imageNow = null } = {}) {
  const read = readRunDir(dir, { repo, receiptsDir, verify }); const f = runFacts(read); const launch = read.launch ?? {};
  const json = (p) => { try { return JSON.parse(fs.readFileSync(p, "utf8")); } catch { return null; } };
  const sideBefore = json(path.join(dir, "before", "side-folders.json")); const sideAfter = json(path.join(dir, "side-folders-after.json"));
  const verdicts = {}; for (const [name, v] of Object.entries(sideAfter?.verdicts ?? {})) verdicts[String(name).toLowerCase()] = v[1];
  const verdictHashes = {}; for (const [name, h] of Object.entries(sideAfter?.verdictHashes ?? {})) verdictHashes[String(name).toLowerCase()] = h;
  const newDecisions = Object.keys(sideAfter?.decisions ?? {}).filter((n) => !sideBefore?.decisions?.[n]);
  const decisions = newDecisions.map((n) => json(path.join(sideAfter.decisionDir, n))).filter((d) => d && (!d.commit || d.commit === launch.commit));
  let log = ""; try { log = fs.readFileSync(path.join(dir, "gate.log"), "utf8"); } catch { log = ""; }
  const start = Date.parse(launch.startedAt); const end = Date.parse(launch.endedAt);
  const inRun = f.jobs.filter((j) => !Number.isFinite(j.submitted) || ((!Number.isFinite(start) || j.submitted >= start - 1000) && (!Number.isFinite(end) || j.submitted <= end + 1000)));
  const logSnap = snapshotIn(log) ? plain(snapshotIn(log)) : null;
  const mine = inRun.filter((j) => j.gate?.commit === launch.commit || (logSnap !== null && (plain(j.gate?.snapshot) === logSnap || plain(j.cwd).startsWith(logSnap))));
  const snapshot = mine.map((j) => j.gate?.snapshot).find(Boolean) ?? snapshotIn(log);
  const repoKey = repo ? plain(repo) : null;
  const foreignJobs = inRun.filter((j) => !mine.includes(j) && ((repoKey && plain(j.cwd).startsWith(repoKey)) || (logSnap !== null && (plain(j.gate?.snapshot) === logSnap || plain(j.cwd).startsWith(logSnap)))));
  return {
    foreignJobs,
    dir, startMs: Number.isFinite(start) ? start : NaN, commit: launch.commit ?? null, tree: read.git?.tree ?? null, exit: launch.exit ?? null, signal: launch.signal ?? null, killed: killed || !!launch.signal,
    durationMs: Number.isFinite(start) && Number.isFinite(end) ? end - start : NaN, lanes: launch.lanes ?? null, log,
    jobs: mine, starts: f.starts, rootPid: f.root?.pid ?? null, processGaps: f.gaps, cacheWritten: json(path.join(dir, "cache-written.json")), verdicts, verdictHashes, decisions,
    locksAfter: launch.afterRun?.locks ?? [], locksKnown: launch.afterRun?.locksKnown === true, rootAlive: launch.afterRun?.rootAlive === true, snapshot, imageNow,
  };
}
const snapshotIn = (log) => /snapshot (\S+?) is commit [0-9a-f]{40}/.exec(String(log))?.[1] ?? null;

