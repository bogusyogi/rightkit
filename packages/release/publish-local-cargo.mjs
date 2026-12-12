#!/usr/bin/env node
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { directCargoPath } from "./managed-cargo.mjs";

export const UNIT_REPORT_SCHEMA = "rightkit.unit-gate-report/1";
export const UNIT_LIST_COMPILE_SCHEMA = "rightkit.unit-list-compile/1";

export function unitListCompileProblems(report, { name, commit, tree }) {
  const problems = [];
  const unit = `cargo:${name}`;
  const passed = (status) => status === "pass" || status === "passed";
  const seamReceipt = (e) => e?.seam === true && typeof e.requestId === "string" && e.requestId !== "" && /^[0-9a-f]{64}$/.test(e.receiptSha256 ?? "");
  if (report?.unit !== unit) problems.push(`unit is ${JSON.stringify(report?.unit)}, not ${unit}`);
  if (report?.status !== "passed") problems.push(`unit status is ${JSON.stringify(report?.status)}, not "passed"`);
  if (report?.commit !== commit) problems.push(`commit ${report?.commit} != ${commit}`);
  const commands = Array.isArray(report?.commands) ? report.commands : [];
  if (!commands.length) problems.push("no broker command is recorded for the unit");
  for (const c of commands) {
    if (c?.selector !== unit) problems.push(`command ${c?.id} belongs to ${JSON.stringify(c?.selector)}`);
    if (c?.commit !== commit) problems.push(`command ${c?.id} ran on commit ${c?.commit}`);
    if (c?.tree !== tree) problems.push(`command ${c?.id} ran on tree ${c?.tree}, not ${tree}`);
    const last = Array.isArray(c?.attempts) ? c.attempts.at(-1) : undefined;
    if (!last || !passed(last.status) || !seamReceipt(last.snapshotEvidence)) problems.push(`command ${c?.id} has no passing broker seam receipt as its last attempt`);
  }
  const requirements = Array.isArray(report?.requirements) ? report.requirements : [];
  if (!requirements.length) problems.push("no requirement is recorded for the unit");
  for (const r of requirements) if (r?.selector !== unit || !passed(r?.status)) problems.push(`requirement ${r?.id} (${JSON.stringify(r?.selector)}) is ${JSON.stringify(r?.status)}`);
  const scans = Array.isArray(report?.scans) ? report.scans : [];
  if (!scans.length) problems.push("no scan is recorded for the unit");
  for (const sc of scans) {
    if (!passed(sc?.status)) problems.push(`scan ${sc?.id} is ${JSON.stringify(sc?.status)}`);
    else if (sc.snapshotEvidence !== undefined && !seamReceipt(sc.snapshotEvidence)) problems.push(`scan ${sc?.id} carries evidence that is not a broker seam receipt`);
  }
  return problems;
}

export const CARGO_KEYCHAIN_SERVICE = "cargo-registry:https://github.com/rust-lang/crates.io-index";
const KEYCHAIN_READ_MS = 60_000;
const PUBLISH_CALL_MS = 10 * 60_000;

function fail(message) { throw new Error(message); }

export function parseArgs(argv) {
  const out = { crate: null, commit: null, report: null, repo: process.cwd() };
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--crate") out.crate = argv[++i];
    else if (argv[i] === "--commit") out.commit = argv[++i];
    else if (argv[i] === "--compile-report") out.report = path.resolve(argv[++i]);
    else if (argv[i] === "--repo") out.repo = path.resolve(argv[++i]);
    else fail(`unknown option ${argv[i]}`);
  }
  if (!/^rightkit-[a-z0-9-]+$/.test(out.crate ?? "")) fail("--crate rightkit-<name> is required");
  if (!/^[0-9a-f]{7,40}$/.test(out.commit ?? "")) fail("--commit <sha> is required");
  if (!out.report) fail("--compile-report <file> is required: the unit-gate report of a green compile of that commit (`rightkit-gate --to compile --workspace <id> --commit <sha>`, where a root crate's id is `crate-<name>` (made by the owner step list: `splitRootByCrate` in packages/release/gate/scan-steps.mjs) and any other id is a workspace of the repository's gate.json; the door no longer takes --unit or --receipt-out)");
  return out;
}

export const UNIT_RESULT_SCHEMA = "rightkit.unit-result/1";

export function unitResultProblems(report, { name, commit, tree }) {
  const problems = [];
  const unit = `cargo:${name}`;
  const job = (e) => typeof e?.requestId === "string" && e.requestId !== "" && /^[0-9a-f]{64}$/.test(e.receiptSha256 ?? "");
  if (report?.unit !== unit) problems.push(`unit is ${JSON.stringify(report?.unit)}, not ${unit}`);
  if (report?.result !== "passed") problems.push(`unit result is ${JSON.stringify(report?.result)}, not "passed"`);
  if (report?.commit !== commit) problems.push(`commit ${report?.commit} != ${commit}`);
  if (report?.tree !== tree) problems.push(`tree ${report?.tree} != ${tree}`);
  if (report?.stage !== "compile") problems.push(`stage is ${JSON.stringify(report?.stage)}, not "compile"`);
  for (const stage of ["lint", "test-build", "tests"]) if (report?.stages?.[stage]?.result !== "passed") problems.push(`stage ${stage} is ${JSON.stringify(report?.stages?.[stage]?.result)}, not "passed"`);
  if (report?.stages?.docs !== undefined && report.stages.docs.result !== "passed") problems.push(`stage docs is ${JSON.stringify(report.stages.docs.result)}, not "passed"`);
  const calls = Array.isArray(report?.calls) ? report.calls : [];
  if (!calls.length) problems.push("no call is recorded for the unit");
  for (const c of calls) {
    if (c?.result !== "passed") problems.push(`call ${c?.id} is ${JSON.stringify(c?.result)}`);
    else if (!job(c.evidence)) problems.push(`call ${c?.id} carries no broker job as evidence`);
  }
  for (const stage of ["lint", "test-build"]) if (!calls.some((c) => c?.stage === stage)) problems.push(`no ${stage} call is recorded for the unit`);
  return problems;
}

export function compileReportProblems(report, { name, version, commit, tree }) {
  if (report?.schema === UNIT_RESULT_SCHEMA) return unitResultProblems(report, { name, commit, tree });
  if (report?.schema === UNIT_LIST_COMPILE_SCHEMA) return unitListCompileProblems(report, { name, commit, tree });
  const problems = [];
  if (report?.schema !== UNIT_REPORT_SCHEMA) problems.push(`schema is ${JSON.stringify(report?.schema)}, not ${UNIT_REPORT_SCHEMA}`);
  if (report?.unit?.kind !== "cargo" || report?.unit?.name !== name) problems.push(`unit is ${JSON.stringify(report?.unit)}, not cargo:${name}`);
  if (report?.unit?.version !== version) problems.push(`unit version ${report?.unit?.version} != ${version}`);
  if (report?.executor !== "broker") problems.push(`executor is ${JSON.stringify(report?.executor)}, not a broker host's compile`);
  if (report?.commit !== commit) problems.push(`commit ${report?.commit} != ${commit}`);
  if (report?.tree !== tree) problems.push(`tree ${report?.tree} != ${tree}`);
  for (const stage of ["check", "compile"]) if (report?.stages?.[stage]?.ok !== true) problems.push(`stage ${stage} is not ok`);
  return problems;
}

export function indexPath(name) {
  const n = name.toLowerCase();
  if (n.length <= 2) return `${n.length}/${n}`;
  if (n.length === 3) return `3/${n[0]}/${n}`;
  return `${n.slice(0, 2)}/${n.slice(2, 4)}/${n}`;
}

async function indexEntry(name, version, fetchImpl = fetch) {
  const res = await fetchImpl(`https://index.crates.io/${indexPath(name)}`, { headers: { "cache-control": "no-cache" } });
  if (res.status === 404) return null;
  if (!res.ok) fail(`crates.io index answered ${res.status} for ${name}`);
  for (const line of (await res.text()).split("\n")) {
    if (!line.trim()) continue;
    const entry = JSON.parse(line);
    if (entry.vers === version) return entry;
  }
  return null;
}

export async function publishLocalCargo(argv, { run = (cmd, args, opts) => spawnSync(cmd, args, { ...opts, windowsHide: true }), log = console.log, fetchImpl = fetch, sleep = (ms) => new Promise((r) => setTimeout(r, ms)), env = process.env, platform = process.platform } = {}) {
  const o = parseArgs(argv);
  const git = (args) => {
    const r = run("git", args, { cwd: o.repo, encoding: "utf8", maxBuffer: 1 << 26 });
    if (r.status !== 0) fail(`git ${args.join(" ")} failed: ${String(r.stderr ?? "").trim()}`);
    return String(r.stdout ?? "").trim();
  };
  const commit = git(["rev-parse", "--verify", `${o.commit}^{commit}`]);
  git(["fetch", "-q", "origin", "main"]);
  if (run("git", ["merge-base", "--is-ancestor", commit, "origin/main"], { cwd: o.repo }).status !== 0) fail(`${commit} is not on origin/main: push it first ([skip ci])`);
  const dir = `crates/${o.crate}`;
  const manifest = git(["show", `${commit}:${dir}/Cargo.toml`]);
  const name = /^name\s*=\s*"([^"]+)"/m.exec(manifest)?.[1];
  const version = /^version\s*=\s*"([^"]+)"/m.exec(manifest)?.[1];
  if (name !== o.crate || !version) fail(`${dir}/Cargo.toml at ${commit} does not declare package ${o.crate} with a version`);
  if (await indexEntry(name, version, fetchImpl)) fail(`${name} ${version} is already on crates.io; bump the version`);

  const tree = git(["rev-parse", `${commit}^{tree}`]);
  let report;
  try { report = JSON.parse(fs.readFileSync(o.report, "utf8")); } catch (e) { fail(`cannot read the compile report ${o.report}: ${e.message}`); }
  const problems = compileReportProblems(report, { name, version, commit, tree });
  if (problems.length) fail(`the compile report does not prove cargo:${name} ${version} at ${commit}: ${problems.join("; ")}`);
  log(`publish-local: compile report ok for cargo:${name} ${version} at ${commit.slice(0, 12)} (executor ${report.executor ?? (report.schema === UNIT_LIST_COMPILE_SCHEMA ? `broker seam, unit-list run ${report.runId}` : report.schema === UNIT_RESULT_SCHEMA ? "broker seam, together compile" : "unknown")})`);
  const unitTests = report?.stages?.compile?.tests;
  if (unitTests && Number.isInteger(unitTests.executed)) log(`publish-local: tests of cargo:${name}: ${unitTests.executed} passed, ${unitTests.skipped ?? 0} skipped${(unitTests.skipped ?? 0) > 0 ? " (a skipped test returned early and did not exercise what it needs)" : ""}, ${unitTests.ignored ?? 0} ignored`);
  const pathKey = platform === "win32" ? (Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const direct = directCargoPath({ env: { ...env, PATH: env[pathKey] }, platform, gateWrappers: true });
  const cargoEnv = { ...env, [pathKey]: direct.path };

  const work = fs.mkdtempSync(path.join(os.tmpdir(), "rk-publish-local-cargo-"));
  try {
    const archive = run("git", ["archive", "--format=tar", commit, "crates"], { cwd: o.repo, maxBuffer: 1 << 30 });
    if (archive.status !== 0) fail(`git archive ${commit} crates failed`);
    if (run("tar", ["-x", "-C", work], { input: archive.stdout }).status !== 0) fail("unpacking the commit's crate folder failed");
    const manifestPath = path.join(work, dir, "Cargo.toml");
    const targetDir = path.join(work, "package-target");
    const pkg = run("cargo", ["package", "--no-verify", "--locked", "--manifest-path", manifestPath, "--target-dir", targetDir], { encoding: "utf8", env: cargoEnv });
    if (pkg.status !== 0) fail(`cargo package failed: ${String(pkg.stderr ?? "").trim().split(/\r?\n/).slice(-3).join(" | ")}`);
    const crateFile = path.join(targetDir, "package", `${name}-${version}.crate`);
    const sha256 = crypto.createHash("sha256").update(fs.readFileSync(crateFile)).digest("hex");
    log(`publish-local: packaged ${name}-${version}.crate sha256 ${sha256}`);

    const publishEnv = { ...cargoEnv };
    if (platform === "darwin") {
      const read = run("/usr/bin/security", ["find-generic-password", "-s", CARGO_KEYCHAIN_SERVICE, "-w"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: KEYCHAIN_READ_MS });
      const token = read.status === 0 ? String(read.stdout ?? "").trim() : "";
      if (!token) fail(`the crates.io token could not be read from the Keychain item ${CARGO_KEYCHAIN_SERVICE} within ${KEYCHAIN_READ_MS / 1000} s (${read.error?.code === "ETIMEDOUT" ? "waiting for an access approval: allow /usr/bin/security on that item once in Keychain Access" : "missing or refused"})`);
      Object.assign(publishEnv, { CARGO_REGISTRY_TOKEN: token, CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS: "cargo:token" });
    }
    const pub = run("cargo", ["publish", "--no-verify", "--locked", "--manifest-path", manifestPath, "--target-dir", targetDir], { encoding: "utf8", env: publishEnv, timeout: PUBLISH_CALL_MS });
    if (pub.status !== 0) fail(`cargo publish failed${pub.error?.code === "ETIMEDOUT" ? ` (no answer within ${PUBLISH_CALL_MS / 60000} min)` : ""}: ${String(pub.stderr ?? "").trim().split(/\r?\n/).slice(-4).join(" | ")}`);

    let entry = null;
    for (let i = 0; i < 20 && !entry; i += 1) { entry = await indexEntry(name, version, fetchImpl); if (!entry) await sleep(15000); }
    if (!entry) fail(`${name} ${version} is not in the crates.io index after 5 minutes`);
    if (entry.cksum !== sha256) fail(`crates.io index checksum ${entry.cksum} != packaged ${sha256} for ${name} ${version}`);
    log(`publish-local: ${name} ${version} published from ${commit.slice(0, 12)}; crates.io checksum ${entry.cksum} matches`);
    return { name, version, commit, sha256 };
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  publishLocalCargo(process.argv.slice(2)).catch((e) => { console.error(`right-release publish-local cargo: ${e.message}`); process.exit(1); });
}
