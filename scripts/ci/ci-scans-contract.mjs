#!/usr/bin/env node
// The scan contract of .github/workflows/ci.yml (rightkit#888), asserted on the PARSED workflow and proven by mutation.
//   node scripts/ci/ci-scans-contract.mjs .github/workflows/ci.yml
// Rules:
//   1. the scans job installs the pinned cargo-deny, checksum-verified actionlint and checksum- and version-verified
//      ShellCheck, runs each of them and pnpm audit on every run, and the summary needs it;
//   2. only the shard and closure jobs build the pinned RustRight gate and keep its home, for their crates, and no job stores or restores the gate's pass records;
//   3. every job that runs class B (shards, closures) needs hygiene and receives its result as RK_SCANS_JOB_RESULT, so a job
//      that did not run the scans can only proceed on the hygiene job's success.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { planningWorkflow } from "./shards.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

export const SCAN_TOOLS_ACTION = "taiki-e/install-action@062d82859d20a0f57c83c675991076a8024f2d02";
export const SCAN_TOOLS = "cargo-deny@0.20.2";
const SCAN_COMMANDS = [/cargo-deny [^\n]*--config deny\.toml --locked check/, /^pnpm audit$/, /^actionlint$/, /xargs -0 shellcheck /];
export const ACTIONLINT_ENV = { ACTIONLINT_VERSION: "1.7.12", ACTIONLINT_SHA256: "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8" };
export const SHELLCHECK_ENV = { SHELLCHECK_VERSION: "0.11.0", SHELLCHECK_SHA256: "8c3be12b05d5c177a04c29e3c78ce89ac86f1595681cab149b65b97c4e227198" };
const gateHomeText = (s) => `${s.run ?? ""}\n${JSON.stringify(s.with ?? {})}`;
const isGateHomeStep = (s) => /rk-gate-class-a-|gate-home\b|\bGATE_HOME\b|\.rustright-gate|gate-bin\b/.test(gateHomeText(s));
/** Where the gate keeps its pass records. A record from a cache could stand in for a step that never ran in this job. */
export const PASS_RECORDS = "${{ runner.temp }}/gate-home/cache";
/**
 * True when an actions/cache path list archives `file`. The action resolves each pattern without descending, the last matching line
 * decides, and it hands the entries that remain to tar, which takes a folder whole. So `dir` with `!dir/sub` keeps `dir/sub`;
 * `dir/*` with `!dir/sub` leaves it out.
 */
export function cacheArchives(paths, file) {
  const rules = String(paths).split("\n").map((line) => line.trim()).filter((line) => line && !line.startsWith("#"))
    .map((line) => ({ keep: !line.startsWith("!"), segments: line.replace(/^!/, "").replace(/\/$/, "").split("/") }));
  const matches = ({ segments }, parts) => {
    const at = (i, j) => {
      if (i === segments.length) return j === parts.length;
      if (segments[i] === "**") return at(i + 1, j) || (j < parts.length && at(i, j + 1));
      return j < parts.length && new RegExp(`^${segments[i].split("*").map((s) => s.replace(/[.+?^${}()|[\]\\]/g, "\\$&")).join(".*")}$`).test(parts[j]) && at(i + 1, j + 1);
    };
    return at(0, 0);
  };
  const parts = file.split("/");
  return parts.some((_, i) => rules.findLast((rule) => matches(rule, parts.slice(0, i + 1)))?.keep === true);
}
const cachesPassRecords = (s) => (s.uses ?? "").startsWith("actions/cache") && (/rk-gate-class-a-/.test(gateHomeText(s)) || /GATE_HOME|[?[]|!!/.test(String(s.with?.path))
  || cacheArchives(String(s.with?.path ?? "").replace(/\$\{\{\s*runner\.temp\s*\}\}/g, "${{ runner.temp }}"), `${PASS_RECORDS}/ab/record.json`));
export const SCANS_RESULT_ENV = "${{ needs.hygiene.result }}";
export const CLASS_B_JOBS = ["shards-windows", "shards-macos", "closure-windows", "closure-macos"];

const stepsOf = (job) => (Array.isArray(job?.steps) ? job.steps : []);
const needsOf = (job) => (Array.isArray(job?.needs) ? job.needs : job?.needs ? [job.needs] : []);
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** Throws one Error listing every violated property. `doc` is parseYaml output. */
export function assertCiScansDoc(doc, name = "ci.yml") {
  const problems = [];
  const check = (ok, message) => { if (!ok) problems.push(message); };
  const jobs = doc?.jobs ?? {};
  const hygiene = jobs.hygiene;
  const steps = stepsOf(hygiene);
  const scans = stepsOf(jobs.scans);

  const tools = scans.filter((s) => (s.uses ?? "").startsWith("taiki-e/install-action@"));
  check(tools.length === 1 && tools[0].uses.trim() === SCAN_TOOLS_ACTION, `scans must use the SHA-pinned ${SCAN_TOOLS_ACTION}`);
  check(tools.length === 1 && tools[0].with?.tool === SCAN_TOOLS && same(Object.keys(tools[0].with ?? {}), ["tool"]) && tools[0].if === undefined, `scans must install exactly ${SCAN_TOOLS}, unconditionally`);
  const lint = scans.filter((s) => /actionlint/.test(s.run ?? "") && /sha256sum --check --strict/.test(s.run ?? ""));
  check(lint.length === 1 && same(lint[0].env, ACTIONLINT_ENV) && lint[0].if === undefined && /releases\/download\/v\$\{ACTIONLINT_VERSION\}\//.test(lint[0].run), "scans must install the checksum-verified pinned actionlint, unconditionally");
  const sc = scans.filter((s) => /SHELLCHECK_VERSION/.test(s.run ?? ""));
  check(sc.length === 1 && same(sc[0].env, SHELLCHECK_ENV) && sc[0].if === undefined && /releases\/download\/v\$\{SHELLCHECK_VERSION\}\/shellcheck-v\$\{SHELLCHECK_VERSION\}\.linux\.x86_64\.tar\.xz/.test(sc[0].run) && /sha256sum --check --strict/.test(sc[0].run) && /version: \$\{SHELLCHECK_VERSION\}/.test(sc[0].run) && /\$RUNNER_TEMP\/shellcheck-bin.*\$GITHUB_PATH/.test(sc[0].run), "scans must checksum-verify, version-check & expose the pinned ShellCheck, unconditionally");

  for (const command of SCAN_COMMANDS) {
    const found = scans.filter((s) => command.test(String(s.run ?? "").trim()) && !/sha256sum/.test(s.run));
    check(found.length === 1 && (found[0].if === undefined || found[0].if === "${{ !cancelled() }}") && found[0]["continue-on-error"] === undefined, `scans must run ${command} once, whatever the other scans found`);
  }
  check(same(needsOf(jobs.scans), ["plan"]) && jobs.scans?.if === undefined && jobs.scans?.["continue-on-error"] === undefined, "scans must need plan only and run unconditionally");
  check(needsOf(jobs.summary).includes("scans"), "summary must need scans");

  for (const [jobName, job] of Object.entries(jobs)) {
    check(CLASS_B_JOBS.includes(jobName) || !stepsOf(job).some(isGateHomeStep), `${jobName} must not build the RustRight gate or keep a gate home: only the shard and closure jobs do`);
    check(!stepsOf(job).some(cachesPassRecords), `${jobName} must not store or restore the gate's pass records (gate-home/cache): list the entries of gate-home (gate-home/*) and leave cache out`);
  }
  check(!steps.some((s) => /gate\.mjs/.test(s.run ?? "") && /--steps\s+[^\s]*scans/.test(s.run ?? "")), "hygiene must not run the old scan runner (gate.mjs --steps scans)");
  check(same(needsOf(hygiene), ["plan"]) && hygiene?.if === undefined, "hygiene must need plan only and run unconditionally");

  for (const jobName of CLASS_B_JOBS) {
    const job = jobs[jobName];
    check(job !== undefined && needsOf(job).includes("hygiene"), `${jobName} must need hygiene (success)`);
    check(!/(?:always|cancelled|failure)\(\)/.test(String(job?.if ?? "")), `${jobName} must not override the implicit success of its needs (no always(), cancelled() or failure())`);
    const gates = stepsOf(job).filter((s) => /gate\.mjs/.test(s.run ?? ""));
    check(gates.length === 1 && gates[0].env?.RK_SCANS_JOB_RESULT === SCANS_RESULT_ENV, `${jobName} must pass the hygiene result to its gate step as RK_SCANS_JOB_RESULT`);
    check(gates.every((s) => !/--steps\s+[^\s]*scans/.test(s.run ?? "")), `${jobName} must not claim to run the scans step`);
  }
  for (const [jobName, job] of Object.entries(jobs)) {
    if (CLASS_B_JOBS.includes(jobName) || jobName === "hygiene") continue;
    // A gate.mjs step with no --steps runs the default steps, which include test and closure (class B): it counts as class B.
    check(!stepsOf(job).some((s) => /gate\.mjs/.test(s.run ?? "") && (!/--steps\s/.test(s.run ?? "") || /--steps\s+[^\s]*(?:test|closure)/.test(s.run ?? ""))), `${jobName} runs class B gate steps but is not a hygiene-gated shard or closure job`);
  }
  if (problems.length) throw new Error(`${name} scan contract violated:\n- ${problems.join("\n- ")}`);
}

const edit = (fn) => (doc) => { fn(doc.jobs, doc); };
const scn = (j) => j.scans.steps;
export const MUTATIONS = [
  ["cargo-deny is no longer installed", edit((j) => { j.scans.steps = scn(j).filter((s) => !(s.uses ?? "").startsWith("taiki-e/")); })],
  ["the scan tools are unpinned", edit((j) => { scn(j).find((s) => (s.uses ?? "").startsWith("taiki-e/")).with.tool = "cargo-deny"; })],
  ["the scan tool action is not SHA pinned", edit((j) => { scn(j).find((s) => (s.uses ?? "").startsWith("taiki-e/")).uses = "taiki-e/install-action@v2"; })],
  ["actionlint is no longer installed", edit((j) => { j.scans.steps = scn(j).filter((s) => !/actionlint/.test(s.run ?? "")); })],
  ["actionlint loses its checksum", edit((j) => { const s = scn(j).find((x) => /actionlint/.test(x.run ?? "")); s.run = s.run.replace("sha256sum --check --strict", "true"); })],
  ["the actionlint checksum changes", edit((j) => { scn(j).find((x) => /actionlint/.test(x.run ?? "")).env.ACTIONLINT_SHA256 = "0".repeat(64); })],
  ["ShellCheck is no longer installed (the runner image's ShellCheck would judge the scripts)", edit((j) => { j.scans.steps = scn(j).filter((s) => !/SHELLCHECK_VERSION/.test(s.run ?? "")); })],
  ["ShellCheck loses its checksum", edit((j) => { const s = scn(j).find((x) => /SHELLCHECK_VERSION/.test(x.run ?? "")); s.run = s.run.replace("sha256sum --check --strict", "true"); })],
  ["ShellCheck is pinned to another version", edit((j) => { scn(j).find((x) => /SHELLCHECK_VERSION/.test(x.run ?? "")).env.SHELLCHECK_VERSION = "0.10.0"; })],
  ["cargo-deny is installed and never run", edit((j) => { j.scans.steps = scn(j).filter((s) => !/--locked check/.test(s.run ?? "")); })],
  ["the npm advisories are no longer read", edit((j) => { j.scans.steps = scn(j).filter((s) => s.run !== "pnpm audit"); })],
  ["the workflows are no longer linted", edit((j) => { j.scans.steps = scn(j).filter((s) => s.run !== "actionlint"); })],
  ["the shell scripts are no longer read", edit((j) => { j.scans.steps = scn(j).filter((s) => !/xargs -0 shellcheck/.test(s.run ?? "")); })],
  ["a failed scan does not fail the job", edit((j) => { scn(j).find((s) => s.run === "pnpm audit")["continue-on-error"] = "true"; })],
  ["scans becomes conditional", edit((j) => { j.scans.if = "${{ github.event_name == 'push' }}"; })],
  ["summary no longer needs scans", edit((j) => { j.summary.needs = j.summary.needs.filter((n) => n !== "scans"); })],
  ["the gate's Class A cache is restored again", edit((j) => { j.hygiene.steps.push({ uses: "actions/cache/restore@x", with: { path: "${{ runner.temp }}/gate-home/cache", key: "rk-gate-class-a-Linux-x" } }); })],
  ["the RustRight gate is staged on the runner again", edit((j) => { j.hygiene.steps.push({ run: 'cp .rustright-gate/gate "$RUNNER_TEMP/gate-bin/gate"' }); })],
  ["the old scan runner comes back beside the gate", edit((j) => { j.hygiene.steps.push({ run: 'node scripts/ci/gate.mjs --select "$HYGIENE_TOKENS" --steps scans' }); })],
  ["hygiene becomes conditional", edit((j) => { j.hygiene.if = "${{ needs.plan.outputs.hygiene_tokens != '' }}"; })],
  ...CLASS_B_JOBS.flatMap((name) => [
    [`${name} stops needing hygiene`, edit((j) => { j[name].needs = j[name].needs.filter((n) => n !== "hygiene"); })],
    [`${name} runs even when hygiene failed`, edit((j) => { j[name].if = `\${{ always() && ${String(j[name].if).replace(/^\$\{\{\s*|\s*\}\}$/g, "")} }}`; })],
    [`${name} stops receiving the hygiene result`, edit((j) => { const g = j[name].steps.find((s) => /gate\.mjs/.test(s.run ?? "")); delete g.env.RK_SCANS_JOB_RESULT; })],
    [`${name} receives another result`, edit((j) => { const g = j[name].steps.find((s) => /gate\.mjs/.test(s.run ?? "")); g.env.RK_SCANS_JOB_RESULT = "success"; })],
    // Only the test shards keep a build store: the closure jobs have no gate.
    ...(name.startsWith("shards-") ? ["restore", "save"] : []).flatMap((verb) => {
      const path = (change) => edit((j) => { const s = j[name].steps.find((x) => (x.uses ?? "").startsWith(`actions/cache/${verb}@`) && /gate-home/.test(x.with.path)); s.with.path = change(s.with.path); });
      return [
        [`${name} ${verb}s the pass records: no exclusion`, path((p) => p.replace(`!${PASS_RECORDS}\n`, ""))],
        [`${name} ${verb}s the pass records: gate-home listed itself`, path((p) => p.replace("/gate-home/*", "/gate-home"))],
        [`${name} ${verb}s the pass records: a later line takes them in again`, path((p) => `${p}\n${PASS_RECORDS}`)],
      ];
    }),
  ]),
  ["a new job runs class B without hygiene", edit((j) => { j.extra = { needs: ["plan"], "runs-on": "ubuntu-24.04", steps: [{ run: 'node scripts/ci/gate.mjs --select "x" --steps test' }] }; })],
];

/** Returns the names of mutations assertCiScansDoc failed to reject. */
export function proveCiScanMutations(doc) {
  assertCiScansDoc(doc);
  const survivors = [];
  for (const [name, mutate] of MUTATIONS) {
    const copy = structuredClone(doc);
    try { mutate(copy); } catch (error) { throw new Error(`ci scan mutation "${name}" could not be applied: ${error.message}`); }
    try { assertCiScansDoc(copy); survivors.push(name); } catch { /* rejected, as required */ }
  }
  return survivors;
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const file = process.argv[2];
  if (!file) { process.stderr.write("usage: ci-scans-contract.mjs <ci.yml>\n"); process.exit(2); }
  try {
    const read = (at) => parseYaml(fs.readFileSync(at, "utf8"));
    // The closure jobs are ci-closure.yml's, beside ci.yml; the rules hold for both.
    const doc = planningWorkflow(read(file), read(path.join(path.dirname(file), "ci-closure.yml")));
    const survivors = proveCiScanMutations(doc);
    if (survivors.length) throw new Error(`the contract accepts these violations: ${survivors.join("; ")}`);
    process.stdout.write(`${file}: scan contract holds; ${MUTATIONS.length} mutations rejected\n`);
  } catch (error) { process.stderr.write(`${error.message}\n`); process.exit(1); }
}
