#!/usr/bin/env node
// The class A scan contract of .github/workflows/ci.yml (rightkit#888), asserted on the PARSED workflow and proven by mutation.
//   node scripts/ci/ci-scans-contract.mjs .github/workflows/ci.yml
// Rules:
//   1. the hygiene job installs the pinned cargo-deny, cargo-audit, checksum-verified actionlint and checksum- and
//      version-verified ShellCheck (the version class A accepts: PINNED_SCAN_TOOLS) before it scans;
//   2. no hosted job runs Class A (orthic G17): Class A runs in the gate's own local run before dispatch, so no job of the
//      workflow runs the gate's check door. Only shard and closure jobs stage the verified RustRight Gate release and allocate fresh proof homes.
//      No hosted cache stores or restores a Gate proof home; compiler outputs may be reused but are not pass records;
//   3. every job that runs class B (shards, closures) needs hygiene and receives its result as RK_SCANS_JOB_RESULT, so a job
//      that did not run the scans can only proceed on the hygiene job's success.
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";

export const SCAN_TOOLS_ACTION = "taiki-e/install-action@8cca0918f8471c33515202b73f56ab27f2bed283";
export const SCAN_TOOLS = "cargo-deny@0.20.2,cargo-audit@0.22.2";
export const ACTIONLINT_ENV = { ACTIONLINT_VERSION: "1.7.12", ACTIONLINT_SHA256: "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8" };
// The ShellCheck class A accepts (packages/release/deterministic-scans.mjs PINNED_SCAN_TOOLS; scan-receipt.test.mjs proves they agree).
export const SHELLCHECK_ENV = { SHELLCHECK_VERSION: "0.11.0", SHELLCHECK_SHA256: "8c3be12b05d5c177a04c29e3c78ce89ac86f1595681cab149b65b97c4e227198" };
const isClassAStep = (s) => /rightkit-gate/.test(s.run ?? "") && /--to(?:\s+|=)(?:check|preflight|ci-only|ci)\b/.test(s.run ?? "");
const gateHomeText = (s) => `${s.run ?? ""}\n${JSON.stringify(s.with ?? {})}`;
const isGateHomeStep = (s) => /rk-gate-class-a-|gate-home\b|\bGATE_HOME\b|\.rustright-gate|gate-bin\b|gate-release-bootstrap\.py\b/.test(gateHomeText(s));
/** Legacy pass-record path, retained as a check alongside the randomized proof-home contract. */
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
const RUNNER_TEMP = "${{ runner.temp }}";
const TEMP_LITERAL = /\$\{\{\s*(?:runner\.temp|env\.RUNNER_TEMP)\s*\}\}|\$\{RUNNER_TEMP\}|\$env:RUNNER_TEMP\b|\$RUNNER_TEMP\b|%RUNNER_TEMP%/gi;
const TEMP_CACHE_ONLY = new Set(["gate-bin", "gate-bin/gate", "gate-bin/gate.exe", "gate-cache/cargo-build",
  "gate-cache/cargo-unfinished", "gate-cache/cargo-compiling"].map((path) => RUNNER_TEMP + "/" + path));
const normalizeCachePaths = (paths) => String(paths ?? "").replace(TEMP_LITERAL, RUNNER_TEMP).replaceAll("\\", "/");
/** Randomized Gate homes cannot be modeled by one concrete zip path. Fail closed on any positive temporary-root cache
 * other than exact executable/compiler entries; globbing or later exclusions are not evidence that a proof home is absent. */
export function cachesProofHome(paths) {
  const cleaned = normalizeCachePaths(paths);
  const includesUnsafePath = cleaned.split("\n").map((line) => line.trim().replace(/\/+$/, "")).filter(Boolean)
    .filter((line) => !line.startsWith("!") && !line.startsWith("#"))
    .some((line) => {
      if (line.includes(RUNNER_TEMP) || /runner\s*\.\s*temp|RUNNER_TEMP/i.test(line)) return !TEMP_CACHE_ONLY.has(line);
      return /(?:^|\/)gate-home(?=[\-*/]|$)/i.test(line);
    });
  return includesUnsafePath || cacheArchives(cleaned, PASS_RECORDS + "/ab/record.json");
}
const cachesPassRecords = (s) => (s.uses ?? "").startsWith("actions/cache") && (/rk-gate-class-a-/.test(gateHomeText(s))
  || /GATE_HOME|[?[]|!!/.test(String(s.with?.path)) || cachesProofHome(s.with?.path));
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

  const tools = steps.filter((s) => (s.uses ?? "").startsWith("taiki-e/install-action@"));
  check(tools.length === 1 && tools[0].uses.trim() === SCAN_TOOLS_ACTION, `hygiene must use the SHA-pinned ${SCAN_TOOLS_ACTION}`);
  check(tools.length === 1 && tools[0].with?.tool === SCAN_TOOLS && same(Object.keys(tools[0].with ?? {}), ["tool"]) && tools[0].if === undefined, `hygiene must install exactly ${SCAN_TOOLS}, unconditionally`);
  const lint = steps.filter((s) => /actionlint/.test(s.run ?? "") && /sha256sum --check --strict/.test(s.run ?? ""));
  check(lint.length === 1 && same(lint[0].env, ACTIONLINT_ENV) && lint[0].if === undefined && /releases\/download\/v\$\{ACTIONLINT_VERSION\}\//.test(lint[0].run), "hygiene must install the checksum-verified pinned actionlint, unconditionally");
  const sc = steps.filter((s) => /SHELLCHECK_VERSION/.test(s.run ?? ""));
  check(sc.length === 1 && same(sc[0].env, SHELLCHECK_ENV) && sc[0].if === undefined && /releases\/download\/v\$\{SHELLCHECK_VERSION\}\/shellcheck-v\$\{SHELLCHECK_VERSION\}\.linux\.x86_64\.tar\.xz/.test(sc[0].run) && /sha256sum --check --strict/.test(sc[0].run) && /version: \$\{SHELLCHECK_VERSION\}/.test(sc[0].run) && /\$RUNNER_TEMP\/shellcheck-bin.*\$GITHUB_PATH/.test(sc[0].run), "hygiene must checksum-verify, version-check & expose the pinned ShellCheck, unconditionally");

  for (const [jobName, job] of Object.entries(jobs)) {
    check(!stepsOf(job).some(isClassAStep), `${jobName} must not run the gate's check door (--to check): Class A runs in the gate's local run before dispatch (G17)`);
    check(CLASS_B_JOBS.includes(jobName) || !stepsOf(job).some(isGateHomeStep), `${jobName} must not stage RustRight Gate or allocate a proof home: only shard and closure jobs do`);
    check(!stepsOf(job).some(cachesPassRecords), `${jobName} must not store or restore a Gate proof home or broad runner temporary paths: cache only exact executable/compiler paths`);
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
const hyg = (j) => j.hygiene.steps;
const classAStep = { name: "Class A through the gate", run: 'node packages/release/bin/rightkit-gate.mjs --to check --commit "${{ github.sha }}"' };
// Locate the real Gate cache actions even though the current workflow correctly has no gate-home entry.
const gateCache = (jobs, name, verb) => jobs[name].steps.find((step) =>
  (step.uses ?? "").startsWith("actions/cache/" + verb + "@") && normalizeCachePaths(step.with?.path).includes(RUNNER_TEMP + "/gate-bin"));
const withGatePath = (name, verb, change) => edit((jobs) => {
  const step = gateCache(jobs, name, verb);
  if (!step) throw new Error("missing " + name + " Gate cache " + verb + " step");
  step.with.path = change(step.with.path);
});
export const MUTATIONS = [
  ["cargo-deny and cargo-audit are no longer installed", edit((j) => { j.hygiene.steps = hyg(j).filter((s) => !(s.uses ?? "").startsWith("taiki-e/")); })],
  ["the scan tools are unpinned", edit((j) => { hyg(j).find((s) => (s.uses ?? "").startsWith("taiki-e/")).with.tool = "cargo-deny,cargo-audit"; })],
  ["the scan tool action is not SHA pinned", edit((j) => { hyg(j).find((s) => (s.uses ?? "").startsWith("taiki-e/")).uses = "taiki-e/install-action@v2"; })],
  ["actionlint is no longer installed", edit((j) => { j.hygiene.steps = hyg(j).filter((s) => !/actionlint/.test(s.run ?? "")); })],
  ["actionlint loses its checksum", edit((j) => { const s = hyg(j).find((x) => /actionlint/.test(x.run ?? "")); s.run = s.run.replace("sha256sum --check --strict", "true"); })],
  ["the actionlint checksum changes", edit((j) => { hyg(j).find((x) => /actionlint/.test(x.run ?? "")).env.ACTIONLINT_SHA256 = "0".repeat(64); })],
  ["ShellCheck is no longer installed (the runner image's ShellCheck would judge the scripts)", edit((j) => { j.hygiene.steps = hyg(j).filter((s) => !/SHELLCHECK_VERSION/.test(s.run ?? "")); })],
  ["ShellCheck loses its checksum", edit((j) => { const s = hyg(j).find((x) => /SHELLCHECK_VERSION/.test(x.run ?? "")); s.run = s.run.replace("sha256sum --check --strict", "true"); })],
  ["ShellCheck is pinned to another version", edit((j) => { hyg(j).find((x) => /SHELLCHECK_VERSION/.test(x.run ?? "")).env.SHELLCHECK_VERSION = "0.10.0"; })],
  ["hosted preflight repeats the local check", edit((j) => { j.hygiene.steps.push({run: "rightkit-gate --to preflight"}); })],
  ["hosted preflight tries to dispatch recursively", edit((j) => { j.hygiene.steps.push({run: "rightkit-gate --to=ci-only"}); })],
  ["hosted Class A comes back in hygiene", edit((j) => { j.hygiene.steps.push(structuredClone(classAStep)); })],
  ["hosted Class A comes back in another job", edit((j) => { j.summary.steps = [...stepsOf(j.summary), structuredClone(classAStep)]; })],
  ["hosted Class A comes back on a push only", edit((j) => { j.hygiene.steps.push({ ...structuredClone(classAStep), if: "${{ github.event_name == 'push' }}" }); })],
  ["the gate's Class A cache is restored again", edit((j) => { j.hygiene.steps.push({ uses: "actions/cache/restore@x", with: { path: "${{ runner.temp }}/gate-home/cache", key: "rk-gate-class-a-Linux-x" } }); })],
  ["the RustRight gate is staged on the runner again", edit((j) => { j.hygiene.steps.push({ run: 'cp .rustright-gate/gate "$RUNNER_TEMP/gate-bin/gate"' }); })],
  ["hygiene stages the release bootstrap helper", edit((j) => { j.hygiene.steps.push({ run: "python3 -I scripts/ci/gate-release-bootstrap.py" }); })],
  ["the old scan runner comes back beside the gate", edit((j) => { j.hygiene.steps.push({ run: 'node scripts/ci/gate.mjs --select "$HYGIENE_TOKENS" --steps scans' }); })],
  ["hygiene becomes conditional", edit((j) => { j.hygiene.if = "${{ needs.plan.outputs.hygiene_tokens != '' }}"; })],
  ...CLASS_B_JOBS.flatMap((name) => [
    [`${name} stops needing hygiene`, edit((j) => { j[name].needs = j[name].needs.filter((n) => n !== "hygiene"); })],
    [`${name} runs even when hygiene failed`, edit((j) => { j[name].if = `\${{ always() && ${String(j[name].if).replace(/^\$\{\{\s*|\s*\}\}$/g, "")} }}`; })],
    [`${name} stops receiving the hygiene result`, edit((j) => { const g = j[name].steps.find((s) => /gate\.mjs/.test(s.run ?? "")); delete g.env.RK_SCANS_JOB_RESULT; })],
    [`${name} receives another result`, edit((j) => { const g = j[name].steps.find((s) => /gate\.mjs/.test(s.run ?? "")); g.env.RK_SCANS_JOB_RESULT = "success"; })],
    ...["restore", "save"].flatMap((verb) => [
      ["legacy proof cache restored explicitly", PASS_RECORDS],
      ["current randomized proof homes archived whole", RUNNER_TEMP + "/gate-home-v0.6.37-*"],
      ["one literal randomized proof home result", RUNNER_TEMP + "/gate-home-v0.6.37-8f6d0a/results/receipt.json"],
      ["the temporary root itself with a misleading proof-home exclusion", RUNNER_TEMP + "\n!" + RUNNER_TEMP + "/gate-home-*"],
      ["a broad temporary-root glob", RUNNER_TEMP + "/**/*"],
      ["an expression-composed temporary path", "${{ format(\x27{0}/gate-home-v0.6.37-*\x27, runner.temp) }}"],
      ["a Windows path to one randomized proof home", RUNNER_TEMP + "\\gate-home-v0.6.37-a79\\jobs"],
      ["a later line restores an explicitly excluded proof home", "!" + RUNNER_TEMP + "/gate-home-v0.6.37-*\n" + RUNNER_TEMP + "/gate-home-v0.6.37-*"],
    ].map(([label, path]) => [name + " " + verb + ": " + label, withGatePath(name, verb, (p) => p + "\n" + path)])),
    [`${name} runs Class A through the gate`, edit((j) => { j[name].steps.push(structuredClone(classAStep)); })],
  ]),
  ["a new job runs class B without hygiene", edit((j) => { j.extra = { needs: ["plan"], "runs-on": "ubuntu-24.04", steps: [{ run: 'node scripts/ci/gate.mjs --select "x" --steps test' }] }; })],
];

/** Returns the names of mutations assertCiScansDoc failed to reject. */
export function proveCiScanMutations(doc) {
  assertCiScansDoc(doc);
  // Explicit compiler entries stay legal both in known cache roots and under a literal runner temporary prefix.
  const compilerOnly = structuredClone(doc);
  for (const name of CLASS_B_JOBS) for (const verb of ["restore", "save"]) {
    withGatePath(name, verb, (p) => p + "\n" + RUNNER_TEMP + "/gate-cache/cargo-build/\n" +
      RUNNER_TEMP + "/gate-cache/cargo-compiling\n~/.cache/RustRight/cargo-build/\nD:/RustRightGate/cache/cargo-unfinished\n" +
      "~/.cargo/registry/cache/")(compilerOnly);
  }
  assertCiScansDoc(compilerOnly, "compiler-only plus released binary positive control");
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
    const doc = parseYaml(fs.readFileSync(file, "utf8"));
    const survivors = proveCiScanMutations(doc);
    if (survivors.length) throw new Error(`the contract accepts these violations: ${survivors.join("; ")}`);
    process.stdout.write(`${file}: scan contract holds; ${MUTATIONS.length} mutations rejected\n`);
  } catch (error) { process.stderr.write(`${error.message}\n`); process.exit(1); }
}
