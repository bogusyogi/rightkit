#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { enforcePublicationGate, defaultEvidencePath, provenGateSteps, ranTestsOrNone, singleHostOfPolicy, batchClippyMissingForHost } from "./publication-gate.mjs";
import { runCargoSync } from "./managed-cargo.mjs";
import { assertPublishCapability, refuseHostUpload } from "./host-upload-refusal.mjs";
import { spawnSync } from "./background-process.mjs";
import { readVerifiedArtifact, assertArtifactUnchanged } from "./publication-artifacts.mjs";
import { verifyCargoRegistry } from "./cargo-registry-readback.mjs";
import { recordPublished, workspaceFeedOptions } from "./rightkit-sync.mjs";
import { readCargoPackage } from "./crate-graph.mjs";
import { runtimeBudgetCheck, RUNTIME_BUDGET_CODE } from "./runtime-budgets.mjs";
import { formatPreflight, PREFLIGHT_FAIL } from "./preflight.mjs";
import { FORBIDDEN_PACKAGE_PATH, PEM_PRIVATE_KEY, SECRET_PATTERNS, SECRET_SCAN_RECORDS_FILE, packageFileViolations, parseSecretScanRecords, scanCrateForSecrets } from "./secret-scan.mjs";
export { PEM_PRIVATE_KEY, SECRET_PATTERNS, SECRET_SCAN_RECORDS_FILE, packageFileViolations, parseSecretScanRecords, scanCrateForSecrets };

export function parseCargoPublishArgs(argv, cwd = process.cwd()) {
  const crate = valueAfter(argv, "--crate");
  if (!crate) throw new Error("publish cargo requires --crate <name>");
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(crate)) throw new Error(`invalid crate name: ${crate}`);
  const allowed = new Set(["--crate", "--workspace", "--dry-run", "--allow-dirty", "--evidence", "--from-evidence"]);
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (!arg.startsWith("--")) continue;
    if (!allowed.has(arg)) throw new Error(`unknown publish cargo option: ${arg}`);
    if (arg !== "--dry-run" && arg !== "--allow-dirty") index += 1;
  }
  const dryRun = argv.includes("--dry-run");
  const allowDirty = argv.includes("--allow-dirty");
  if (allowDirty && !dryRun) throw new Error("--allow-dirty is only valid with --dry-run");
  const fromEvidence = valueAfter(argv, "--from-evidence");
  if (argv.includes("--from-evidence") && (!fromEvidence || fromEvidence.startsWith("--"))) throw new Error("--from-evidence requires a gate evidence file");
  if (fromEvidence && (dryRun || allowDirty || argv.includes("--evidence"))) throw new Error("--from-evidence cannot be combined with --dry-run, --allow-dirty or --evidence");
  return {
    crate,
    dryRun,
    allowDirty,
    workspaceRoot: path.resolve(valueAfter(argv, "--workspace") ?? cwd),
    evidence: fromEvidence ?? valueAfter(argv, "--evidence"),
    ...(fromEvidence ? { fromEvidence: true } : {}),
  };
}

const OFFLINE_CACHE_MISS = /(?:attempting to make an HTTP request, but --offline was specified|as a reminder, you're using offline mode(?: \(--offline\))?)/i;
const OFFLINE_READ_ONLY_COMMANDS = new Set(["metadata", "package"]);

export async function runCargoReadOnly(args, settings, execute, onOfflineFailure = () => {}) {
  const subcommand = args[0];
  if (!OFFLINE_READ_ONLY_COMMANDS.has(subcommand) || !args.includes("--offline")) {
    return execute("cargo", args, settings);
  }
  const first = await execute("cargo", args, settings);
  if (!first.error && first.status === 0) return first;
  const diagnostic = `${first.stdout ?? ""}\n${first.stderr ?? ""}`;
  if (!OFFLINE_CACHE_MISS.test(diagnostic)) return first;
  onOfflineFailure(first);
  const retryArgs = args.filter((arg) => arg !== "--offline");
  const retry = await execute("cargo", retryArgs, settings);
  if (!retry.error && retry.status === 0) return { ...retry, usedOfflineFallback: true };
  const labeled = (result) => String(result ?? "");
  const stdout = `[offline attempt]\n${labeled(first.stdout)}\n[online retry]\n${labeled(retry.stdout)}`;
  const stderr = `[offline attempt]\n${labeled(first.stderr)}\n[online retry]\n${labeled(retry.stderr)}`;
  return {
    ...retry,
    stdout,
    stderr,
    ...(retry.error ? { error: new Error(`${retry.error.message}\n${stdout}\n${stderr}`) } : {}),
    offlineFallbackFailed: true,
  };
}

export function runtimeBudgetDeferral(crateDir, crate) {
  const file = path.join(crateDir, "..", "..", "ci", "runtime-budget-deferred.json");
  let data;
  try { data = JSON.parse(fs.readFileSync(file, "utf8")); } catch { return null; }
  if (!data?.crates?.includes?.(crate) || !data.approvedBy || !data.approved || !data.reason) return null;
  return `${data.reason} (${data.approvedBy}, ${data.approved}; ci/runtime-budget-deferred.json)`;
}

const PROVEN_STEP = Object.freeze({ "secret scan": "secretScan", format: "fmt", tests: "tests", clippy: "clippy" });

export function buildCargoPublishPlan({ crate, crateDir, dryRun, allowDirty = false, proven = {}, verifyOnPublish = false, packageVerified = false, offlineReadOnly = false }) {
  const offline = offlineReadOnly ? ["--offline"] : [];
  const dryRunArgs = ["publish", "--dry-run", "-p", crate];
  const packageArgs = ["package", "--list", ...offline, "-p", crate];
  if (allowDirty) dryRunArgs.push("--allow-dirty");
  if (allowDirty) packageArgs.push("--allow-dirty");
  const verifyHere = verifyOnPublish && !dryRun;
  const plan = [
    { label: "secret scan", internal: "secret-scan", crateDir },
    { label: "runtime budget", internal: "runtime-budget", crate, crateDir },
    { label: "format", command: "cargo", args: ["fmt", "-p", crate, "--check"] },
    { label: "tests", command: "cargo", args: ["test", "-p", crate, "--", "--test-threads=1"] },
    { label: "clippy", command: "cargo", args: ["clippy", "-p", crate, "--all-targets", "--", "-D", "warnings"] },
    { label: "package contents", command: "cargo", args: packageArgs, capture: true },
    ...((verifyHere || packageVerified) ? [] : [{ label: "registry dry-run", command: "cargo", args: dryRunArgs }]),
  ].filter((step) => !(PROVEN_STEP[step.label] && proven[PROVEN_STEP[step.label]] === true));
  if (!dryRun) plan.push(
    { label: "package archive", command: "cargo", args: ["package", "--locked", "--no-verify", "-p", crate, ...(allowDirty ? ["--allow-dirty"] : [])] },
    { label: "package location", command: "cargo", args: ["metadata", ...offline, "--format-version", "1", "--no-deps"], capture: true },
    { label: "archive hash check", internal: "verify-archive" },
    { label: "registry publish", command: "cargo", args: verifyHere ? ["publish", "--locked", "-p", crate] : ["publish", ...(packageVerified ? ["--locked"] : []), "--no-verify", "-p", crate] },
    { label: "registry readback", internal: "registry-readback" },
  );
  return plan;
}

export async function runCargoPublish(options, execute = (_command, args, settings) => runCargoSync(args, settings), deps = {}) {
  if (!options.dryRun) assertPublishCapability(options.capability, { what: "runCargoPublish", registry: "crates", name: options.crate });
  const crateDir = path.join(options.workspaceRoot, "crates", options.crate);
  const manifest = path.join(crateDir, "Cargo.toml");
  if (!fs.existsSync(manifest)) throw new Error(`crate manifest not found: ${manifest}`);
  const pkg = readCargoPackage(crateDir);
  if (pkg.name !== options.crate) throw new Error(`Cargo.toml [package].name ${JSON.stringify(pkg.name)} differs from --crate ${options.crate}`);
  const cargoVersion = pkg.version ?? undefined;
  const gateOptions = {
    kind: "cargo", name: options.crate, version: cargoVersion, packagePath: crateDir,
    evidencePath: path.resolve(options.evidence ?? defaultEvidencePath(options.workspaceRoot, "cargo", options.crate)),
  };
  const gate = (deps.enforceGate ?? enforcePublicationGate)(gateOptions, { dryRun: options.dryRun });
  const expectedSha256 = gate.evidence?.artifactSha256;
  const reuseEvidence = options.fromEvidence === true;
  if (reuseEvidence && (options.dryRun || options.allowDirty || !options.evidence)) throw new Error("--from-evidence requires a real publish, clean source and explicit evidence");
  let batchConfig;
  if ((reuseEvidence || options.trustEvidenceSteps === true) && !options.dryRun && gate.evidence?.runs?.some((run) => run?.batch)) {
    const status = (deps.workspaceStatus ?? ((root) => spawnSync("git", ["status", "--porcelain", "--", "ci/gate.config.json"], { cwd: root, encoding: "utf8", windowsHide: true })))(options.workspaceRoot);
    if (status.error || status.status !== 0 || String(status.stdout ?? "").trim()) throw new Error("batch evidence reuse requires clean ci/gate.config.json");
    try { batchConfig = JSON.parse(fs.readFileSync(path.join(options.workspaceRoot, "ci", "gate.config.json"), "utf8")); }
    catch { throw new Error("batch evidence reuse cannot read ci/gate.config.json"); }
    const proofHost = singleHostOfPolicy(gate.evidence) ?? "darwin";
    for (const run of gate.evidence.runs.filter((item) => item?.host?.os === proofHost && item.batch)) {
      const entry = batchConfig?.rust?.[options.crate] ?? {};
      const missing = batchClippyMissingForHost(run.batch, gate.evidence, entry, run.host.os, gate.workspace);
      if (missing.length) throw new Error(`batch clippy missing configured feature/target coverage: ${missing.map(({ features, target }) => `${features.join(" ") || "default"} @ ${target ?? "native"}`).join("; ")}`);
    }
  }
  const proven = (reuseEvidence || options.trustEvidenceSteps === true) && !options.dryRun ? provenGateSteps(gate.evidence, gate.workspace, batchConfig) : {};
  if (reuseEvidence && (proven.tests !== true || proven.clippy !== true)) throw new Error("--from-evidence requires gate-proven tests and clippy for this crate and commit");
  if (reuseEvidence) {
    const status = (deps.workspaceStatus ?? ((workspaceRoot) => spawnSync("git", ["status", "--porcelain", "--", `crates/${options.crate}/Cargo.toml`, `crates/${options.crate}/Cargo.lock`, "ci/gate.config.json", "ci/asset-gated.json"], { cwd: workspaceRoot, encoding: "utf8", windowsHide: true })))(options.workspaceRoot);
    if (status.error || status.status !== 0 || String(status.stdout ?? "").trim()) throw new Error("--from-evidence requires clean crate Cargo.toml, Cargo.lock and ci gate config (ci/gate.config.json, ci/asset-gated.json)");
    const proofHost = singleHostOfPolicy(gate.evidence) ?? "darwin";
    const runs = gate.evidence.runs.filter((run) => run?.host?.os === proofHost);
    const { cargoPackageArgs, localTestPlan } = await import("./local-publish.mjs");
    let config;
    try { config = JSON.parse(fs.readFileSync(path.join(options.workspaceRoot, "ci", "gate.config.json"), "utf8")); }
    catch { throw new Error("--from-evidence cannot read current ci/gate.config.json"); }
    const command = `cargo ${cargoPackageArgs(options.crate, true, config?.rust?.[options.crate], proofHost).join(" ")}`;
    if (!runs.length || !runs.every((run) => run.steps?.some((step) => step.ok === true && step.command === command))) {
      throw new Error("--from-evidence requires a verified cargo package --locked receipt for this artifact");
    }
    for (const run of runs) {
      if (!Array.isArray(run.steps) || run.steps.some((step) => step?.ok !== true || (step.failed ?? 0) !== 0)) {
        throw new Error("--from-evidence refuses an unsuccessful qualification step");
      }
      const expected = localTestPlan({ kind: "cargo", unit: options.crate, dir: `crates/${options.crate}`, config, batch: Boolean(run.batch), platform: proofHost });
      for (const step of expected.steps) {
        const text = `${step.command} ${step.args.join(" ")}`;
        if (!run.steps.some((row) => row.command === text && row.ok === true && (!step.test || (ranTestsOrNone(row.executed, row) && row.failed === 0)))) {
          throw new Error(`--from-evidence missing configured qualification step: ${text}`);
        }
      }
      if (run.batch) {
        const entry = config?.rust?.[options.crate] ?? {};
        const missing = batchClippyMissingForHost(run.batch, gate.evidence, entry, run.host.os, gate.workspace);
        if (missing.length) throw new Error(`--from-evidence missing batch clippy feature/target coverage: ${missing.map(({ features, target }) => `${features.join(" ") || "default"} @ ${target ?? "native"}`).join("; ")}`);
      }
    }
  }
  const plan = buildCargoPublishPlan({ ...options, crateDir, proven,
    verifyOnPublish: !reuseEvidence && options.verifyOnPublish === true, packageVerified: reuseEvidence, offlineReadOnly: options.offlineReadOnly === true });
  for (const [label, key] of Object.entries(PROVEN_STEP)) {
    if (proven[key] === true) process.stdout.write(`[right-release] cargo ${label}: proven by the gate evidence for this commit, not repeated\n`);
  }

  let targetDir;
  let artifact;
  let publication;
  for (const step of plan) {
    process.stdout.write(`[right-release] cargo ${step.label}\n`);
    if (step.internal === "secret-scan") {
      const violations = scanCrateForSecrets(crateDir);
      if (violations.length) throw new Error(`secret scan rejected: ${violations.join(", ")}`);
      continue;
    }
    if (step.internal === "runtime-budget") {
      const check = runtimeBudgetCheck({ crate: options.crate, crateDir, version: cargoVersion, evidence: gate.evidence ?? undefined });
      if (check) process.stdout.write(`${formatPreflight([check])}\n`);
      const deferral = check?.status === PREFLIGHT_FAIL ? runtimeBudgetDeferral(crateDir, options.crate) : null;
      if (deferral) {
        process.stdout.write(`[right-release] runtime budget DEFERRED for ${options.crate}: ${deferral}\n`);
        continue;
      }
      if (check?.status === PREFLIGHT_FAIL && !options.dryRun) {
        const error = new Error(`runtime budget refused: ${check.detail}. Fix: ${check.fix}`);
        error.code = RUNTIME_BUDGET_CODE;
        throw error;
      }
      continue;
    }
    if (step.internal === "verify-archive") {
      const current = (deps.enforceGate ?? enforcePublicationGate)(gateOptions);
      if (current.evidence?.artifactSha256 !== expectedSha256) throw new Error("publication evidence changed during packaging");
      artifact = readVerifiedArtifact(path.join(targetDir, "package", `${options.crate}-${cargoVersion}.crate`),
        { sha256: current.evidence?.artifactSha256 });
      continue;
    }
    if (step.internal === "registry-readback") {
      publication = await verifyCargoRegistry({ name: options.crate, version: cargoVersion, sha256: artifact.sha256 }, deps);
      continue;
    }
    if (step.label === "registry publish") {
      assertArtifactUnchanged(artifact);
      assertPublishCapability(options.capability, { what: "runCargoPublish", registry: "crates", name: options.crate, version: cargoVersion, sha256: artifact.sha256 });
    }
    const isReadOnlyInspection = ["package contents", "package location"].includes(step.label);
    const settings = {
      cwd: crateDir,
      encoding: "utf8",
      windowsHide: true,
      stdio: step.capture || (options.offlineReadOnly === true && isReadOnlyInspection) ? "pipe" : "inherit",
    };
    const result = options.offlineReadOnly === true && isReadOnlyInspection
      ? await runCargoReadOnly(step.args, settings, execute, (failed) => {
        process.stderr.write(`[right-release] offline Cargo inspection missed cache; retrying online once\n${failed.stdout ?? ""}${failed.stderr ? `\n${failed.stderr}` : ""}`);
      })
      : await execute(step.command, step.args, settings);
    if (result.error) {
      if (result.offlineFallbackFailed) throw new Error(`${step.label} failed: ${result.error.message}`);
      throw result.error;
    }
    if (result.status !== 0) {
      if (result.offlineFallbackFailed || step.label === "package archive") {
        if (result.stdout) process.stdout.write(result.stdout);
        if (result.stderr) process.stderr.write(result.stderr);
      } else if (step.capture && result.stderr) process.stderr.write(result.stderr);
      const fallback = result.offlineFallbackFailed ? `\n${result.stdout ?? ""}\n${result.stderr ?? ""}` : "";
      throw new Error(`${step.label} failed with exit code ${result.status}${fallback}`);
    }
    if (step.label === "package location") {
      if (result.stderr) process.stderr.write(result.stderr);
      const metadata = JSON.parse(result.stdout);
      if (typeof metadata.target_directory !== "string" || !path.isAbsolute(metadata.target_directory)) throw new Error("invalid Cargo package target directory");
      targetDir = metadata.target_directory;
    } else if (step.label === "package archive") {
      if (result.stdout) process.stdout.write(result.stdout);
      if (result.stderr) process.stderr.write(result.stderr);
    } else if (step.capture) {
      if (result.stderr) process.stderr.write(result.stderr);
      const files = String(result.stdout ?? "").split(/\r?\n/).filter(Boolean);
      const violations = packageFileViolations(files);
      if (violations.length) throw new Error(`package contents rejected: ${violations.join(", ")}`);
      process.stdout.write(`${files.join("\n")}\n`);
    }
  }
  return publication ?? { name: options.crate, version: cargoVersion, dryRun: true };
}

function valueAfter(argv, flag) {
  const index = argv.indexOf(flag);
  return index >= 0 ? argv[index + 1] : undefined;
}

async function main() {
  const options = parseCargoPublishArgs(process.argv.slice(2));
  if (!options.dryRun) refuseHostUpload("right-release publish cargo");
  const result = await runCargoPublish(options);
  process.stdout.write(`[right-release] ${options.dryRun ? "validated" : "published"} ${options.crate}\n`);
  if (!options.dryRun) {
    recordPublished({ registry: "cargo", name: result.name, version: result.version }, workspaceFeedOptions(options.workspaceRoot));
  }
}

const realOrSelf = (file) => { try { return fs.realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  main().catch((error) => {
    process.stderr.write(`right-release publish cargo: ${error.code ? `[${error.code}] ` : ""}${error.message}\n`);
    process.exitCode = 1;
  });
}
