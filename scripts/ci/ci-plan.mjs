#!/usr/bin/env node
// Plans the jobs of .github/workflows/ci.yml (job `plan`). It compiles and tests nothing: it asks
// `gate.mjs --plan` what each runner OS has to verify, then cuts that into the shard jobs of
// scripts/ci/shards.mjs and writes them as GitHub Actions job outputs (JSON matrices).
//
// A gate dispatch admits the exact checkout, then verifies the commit's own diff from
// its parent. There is no automatic event or previous push baseline to resolve.
// `--family shards` (ci.yml) or `--family closure` (ci-closure.yml) names the jobs the evidence plan holds.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { assertSomethingSelected, gateStartBase, gateStartEstimate, assertGateStartFits, gateStartProblem, matrixMaxParallel, planHost, planHygiene, planningWorkflow, requiredShardCommands, resolveDispatchRequest, scanBase, selectionArgs, shardsConfig, SWIFT_TEST_FOLDERS } from "./shards.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const RUNNERS = [
  { key: "windows", host: "windows", label: "windows-2025", native: { platform: "win32", arch: "x64" } },
  { key: "macos", host: "macos", label: "xcode-27", native: { platform: "darwin", arch: "arm64" } },
];
const argOf = (flag) => { const i = process.argv.indexOf(flag); return i > 0 ? process.argv[i + 1] : undefined; };
const git = (...args) => spawnSync("git", args, { cwd: ROOT, encoding: "utf8" });

/** One `gate.mjs --plan` for a host. The gate must echo the host back: an old gate silently ignoring --host would plan the wrong OS. */
function gatePlan(host, extra) {
  const run = spawnSync(process.execPath, [path.join(ROOT, "scripts", "ci", "gate.mjs"), "--plan", "--host", host, ...extra], { cwd: ROOT, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  if (run.status !== 0) throw new Error(`gate --plan --host ${host} failed: ${run.stderr || run.stdout}`);
  const plan = JSON.parse(run.stdout);
  if (plan.host !== host) throw new Error(`gate --plan answered for host ${plan.host}, not ${host}: apply the --host change to scripts/ci/gate.mjs`);
  return plan;
}

/** A gate start carries no proof and no claim: it is admitted on the commit and tree alone, and trusts nothing else it was sent. */
function verifyGateStart(request) {
  if (process.env.GITHUB_REPOSITORY !== "bogusyogi/rightkit") throw new Error("a gate start is for bogusyogi/rightkit only");
  const problem = gateStartProblem({
    head: git("rev-parse", "HEAD").stdout.trim(), headTree: git("rev-parse", "HEAD^{tree}").stdout.trim(),
    githubSha: process.env.GITHUB_SHA, expectedSha: process.env.RK_EXPECTED_SHA, expectedTree: request.tree,
  });
  if (problem) throw new Error(`gate start refused: ${problem}`);
}

/** The only dispatch ci.yml admits is the gate's own start. The decimal fixture route (units, compile proof, claim) is retired: it verified signed broker receipts, which no dispatch carries now. */
function refuseOtherDispatch() {
  throw new Error("CI admission accepts only a gate start (commit and tree); the signed compile-proof fixture route is retired");
}

async function main() {
  const event = process.env.GITHUB_EVENT_NAME;
  if (event !== "workflow_dispatch") throw new Error("CI admission requires a workflow dispatch");
  const request = resolveDispatchRequest({
    units: process.env.RK_UNITS, unitsFile: process.env.RK_UNITS_FILE, exceptionId: process.env.RK_ALL_UNITS_EXCEPTION, expectedTree: process.env.RK_EXPECTED_TREE,
    read: (file) => fs.readFileSync(path.join(ROOT, file), "utf8"),
    isTracked: (file) => git("ls-files", "--error-unmatch", "--", file).status === 0,
  });
  const gateStart = request.kind === "gate";
  if (!gateStart) refuseOtherDispatch();
  verifyGateStart(request);
  if (process.argv.includes("--verify-admission")) return;
  const family = argOf("--family");
  if (process.argv.includes("--family") && family !== "shards" && family !== "closure") throw new Error("--family is shards or closure");
  const forked = git("merge-base", "HEAD", "origin/main");
  // The closure runs on a branch before it merges: it never checks the last commit alone.
  if (family === "closure" && forked.status !== 0) throw new Error("cannot find where the commit left origin/main; refusing to check the last commit alone");
  const parent = gateStartBase({
    head: git("rev-parse", "--verify", "HEAD").stdout.trim(),
    parent: git("rev-parse", "--verify", "HEAD^").stdout.trim(),
    forked: forked.stdout.trim(),
  });
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, "ci/gate.config.json"), "utf8"));
  const shards = shardsConfig(JSON.parse(fs.readFileSync(path.join(ROOT, "ci/shards.json"), "utf8")));

  const everything = gatePlan("linux", ["--universe"]); // the catalogue of every unit; lists, never runs
  const universe = { rust: everything.rust.test, go: everything.go, npm: everything.npm.test };
  const packages = universe.npm.map((dir) => ({ ...JSON.parse(fs.readFileSync(path.join(ROOT, dir, "package.json"), "utf8")), dir }));
  const swiftTests = SWIFT_TEST_FOLDERS.filter((dir) => fs.existsSync(path.join(ROOT, dir, "Tests")));

  // Keep each matrix within one wave of its max-parallel limit.
  const workflow = planningWorkflow(
    parseYaml(fs.readFileSync(path.join(ROOT, ".github/workflows/ci.yml"), "utf8")),
    parseYaml(fs.readFileSync(path.join(ROOT, ".github/workflows/ci-closure.yml"), "utf8")),
  );
  const output = {};
  const selections = [];
  const evidence = [];
  const summary = ["## RightKit CI plan", "", "| Runner | Base | Rust crates | Dependents | Go | npm | Root | Swift | Shard jobs | Closure jobs |", "|---|---|---|---|---|---|---|---|---|---|"];
  for (const runner of RUNNERS) {
    const { args: extra, how } = selectionArgs({ event, request, parent });
    const selection = gatePlan(runner.host, extra);
    if ((selection.all || selection.rust?.all || selection.npm?.all) && request?.kind !== "all") throw new Error(`${runner.label}: the gate selected every unit (${how}); only an all-units exception may`);
    selections.push(selection);
    const limits = matrixMaxParallel(workflow, runner.key);
    const plan = planHost({ host: runner.host, label: runner.label, universe, selection, config, shards, maxJobs: limits });
    // A gate start's job limits assume one wave (G16): each matrix is held to its own max-parallel in ci.yml.
    if (gateStart) assertGateStartFits({ workflow, key: runner.key, plan });
    for (const [step, kind, jobs] of [["test", "shards", plan.shards], ["closure", "closure", plan.closure]]) {
      if (family && family !== kind) continue;
      for (const job of jobs) evidence.push({ artifact: `qa-evidence-${runner.label}-${job.id}`, host: runner.host, tokens: job.tokens, steps: step, commands: requiredShardCommands(job.tokens, { config, packages, swiftTests, nativePublication: runner.native }) });
    }
    output[`${runner.key}_shards`] = JSON.stringify({ include: plan.shards });
    // One writer per host. Every Rust shard can read the same locked downloads.
    output[`${runner.key}_cargo_writer`] = plan.shards.find((job) => job.rust)?.id ?? "";
    // Prefer a full frozen install over a filtered Rust-only store.
    output[`${runner.key}_pnpm_writer`] = (plan.shards.find((job) => job.kind !== "rust") ?? plan.shards[0])?.id ?? "";
    output[`${runner.key}_shard_count`] = String(plan.shards.length);
    output[`${runner.key}_closure`] = JSON.stringify({ include: plan.closure });
    output[`${runner.key}_closure_count`] = String(plan.closure.length);
    output[`${runner.key}_base`] = selection.base ?? "";
    summary.push(`| ${runner.label} | ${how}${selection.base ? ` ${selection.base.slice(0, 10)}` : ""} | ${selection.rust.test.length} | ${selection.rust.check.length} | ${selection.go?.length ?? 0} | ${selection.npm.test.length} | ${selection.root.length} | ${selection.swift.length} | ${plan.shards.length} | ${plan.closure.length} |`);
  }
  assertSomethingSelected(selections);
  const hygiene = planHygiene(selections);
  output.evidence = JSON.stringify(evidence);
  // A run proves a baseline for later diffs only if it verified every unit; a named subset proves just itself.
  // ci.yml compiles no dependent, so a run that leaves dependents to ci-closure.yml proves no baseline either.
  output.proves_baseline = String(request?.kind === "all" && selections.every((s) => s.rust.check.length === 0));
  // The limits of a gate start's jobs hang on this (ci.yml `timeout-minutes`): its critical path ends inside 60 minutes (G16).
  output.gate_start = String(gateStart);
  output.hygiene_tokens = hygiene.tokens;
  output.scan_base = scanBase(selections, (...args) => git(...args));
  output.scan_crates = hygiene.crates.join(" ");
  output.scan_packages = hygiene.packages.join(" ");

  if (gateStart) summary.push("", gateStartEstimate(workflow).text);
  summary.push("", `Hygiene: ${hygiene.crates.length} crate(s) and ${hygiene.packages.length} package(s) for lock, fmt and the secret scan.`);

  const text = `${summary.join("\n")}\n`;
  console.log(text);
  console.log(JSON.stringify(output, null, 1));
  const out = argOf("--out");
  if (out) fs.writeFileSync(out, JSON.stringify(output, null, 2));
  // The evidence plan grows with the units a run touches (132 KB for a run over every unit) and a job output reaches the
  // summary step as one environment string, which Linux caps at 128 KiB ("Argument list too long", run 40034020934). It
  // travels as a file (the ci-plan artifact) instead; every other output stays a job output.
  const evidenceOut = argOf("--evidence-out");
  if (evidenceOut) {
    fs.mkdirSync(path.dirname(evidenceOut), { recursive: true });
    fs.writeFileSync(evidenceOut, output.evidence);
  }
  if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, text);
  if (process.env.GITHUB_OUTPUT) {
    // One line per output; none of these values contains a newline.
    fs.appendFileSync(process.env.GITHUB_OUTPUT, `${Object.entries(output).filter(([k]) => k !== "evidence").map(([k, v]) => `${k}=${v}`).join("\n")}\n`);
  }
}

try { await main(); } catch (error) { console.error(`ci-plan: ${error.message}`); process.exit(1); }
