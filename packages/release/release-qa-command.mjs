#!/usr/bin/env node
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { loadTomlParse, rethrowIfTomlLoadError } from "./toml-parser.mjs";
import { locateManagedGate } from "./gate/go-door.mjs";
import { journeyIdsOf, prepareJourneyInput, verifyBuildCopy } from "./qa-journeys-prebuilt.mjs";
import { criticalJourneyIds } from "./qa-journeys-build.mjs";
import path from "node:path";
import { realHostPaths } from "./managed-roots.mjs";
import { fileURLToPath } from "node:url";
import { performance } from "node:perf_hooks";
import { spawnSync } from "./background-process.mjs";
import { runInMacAquaSession, shouldUseAquaQaRunner } from "./macos-aqua-runner.mjs";
import { desktopSessionRun, overSsh } from "./desktop-session-run.mjs";

// Over SSH there is no Windows desktop session, and GUI QA needs one: the runner goes through a one-off /IT task, as the Mac runner goes through Aqua.
export const shouldUseWindowsDesktopQaRunner = ({ platform = process.platform, env = process.env } = {}) => platform === "win32" && overSsh(env);
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { NO_REPOSITORY_CODE, assertBindsSource, assertInsideSource, assertReleaseSource, gitRootOf, isSnapshotSource, resolveReleaseSource, snapshotSourceIdentity } from "./release-source-identity.mjs";
import { verifySealedRelease } from "./release-state.mjs";
import { auditMain } from "./release-qa-audit.mjs";
import { journeyRequiredItem, QA_RUN_ENV, relativePosix, validateJourneysReceipt } from "./release-qa-hardening.mjs";
import { launchedExecutablesFromEvidence, prepareInstalledArtifacts } from "./release-qa-installed.mjs";
import { parsePayloadCopyConfig } from "./qa-payload-copy.mjs";
import { CLASS_A_ENV } from "./gate-seam.mjs";
import { verdictForCwd } from "./seam-broker.mjs";
import { QA_SOURCE_LISTING_ENV, writeQaSourceListing } from "./qa-source-listing.mjs";
import { main as policyMain } from "./release-qa-policy.mjs";
import { darwinKeyFile, PROTECTED_SECRETS } from "./protected-credentials.mjs";
import {
  buildQaReceipt, currentPolicyBundleDigest, dependencyClosure, ensureQaReceiptKey, evaluateRequiredChecks, loadQaFloor,
  qaReceiptPath, QA_STAGES, sealQaReceipt, sourceIdentity, validateAppQaConfig, writeQaReceipt,
} from "./release-qa-receipt.mjs";
import { platformDirOf } from "./platform-dir.mjs";
import { isRunnerVersion, main as runnerMain, resolveManagedQaRunner } from "./qa-runner.mjs";
import { resolveManagedRoots } from "./managed-roots.mjs";

const sha256File = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

function provisionKeyOnHost(value, platform = process.platform) {
  const spec = PROTECTED_SECRETS["qa-receipt-key"];
  let file;
  if (platform === "darwin") file = darwinKeyFile(process.env, spec);
  else if (platform === "win32") file = path.join(realHostPaths({ env: process.env, platform }).appData, "RightKit", spec.file);
  else throw new Error("no protected credential store on this platform; set RIGHTKIT_QA_RECEIPT_KEY in hosted CI");
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, value, { mode: 0o600, flag: "wx" });
}

function resolveRunner({ qa, appRoot, platform = process.platform, runner = spawnSync }) {
  if (qa.runner) { const file = path.resolve(appRoot, qa.runner); if (!existsSync(file)) throw new Error(`qa.runner does not exist: ${file}`); return realpathSync(file); }
  const found = runner(platform === "win32" ? "where" : "which", ["rightkit-qa"], { encoding: "utf8", windowsHide: true });
  const file = String(found.stdout ?? "").split(/\r?\n/)[0].trim();
  if (found.status !== 0 || !file) throw new Error("rightkit-qa runner not found on PATH; install it (RightKit crates/rightkit-qa) or set qa.runner in the release config");
  return realpathSync(file);
}

const WIN_ABSOLUTE = /^(?:[A-Za-z]:[\\/]|\\\\)/;
const pathParts = (value) => String(value).split(/[\\/]+/).filter(Boolean);
const productDirOk = (name) => name.length <= 255 && ![".", ".."].includes(name) && !/[\u0000-\u001f\u007f;:]/.test(name);

/** File names the app's own Windows executable may carry, best first: where the dev install puts it, the recipe's raw EXE, the app id. */
export function windowsMainExeHints(config) {
  const base = (value) => (typeof value === "string" && value.trim() ? path.win32.basename(value.trim()) : null);
  return [base(config?.development?.targets?.win?.install?.expectedInstalledPath), base(config?.targets?.win?.winPackage?.rawExe), config?.app ? `${config.app}.exe` : null].filter(Boolean);
}

export function installedDirNames(config, env = process.env) {
  const localAppData = Object.entries(env ?? {}).find(([key]) => key.toLowerCase() === "localappdata")?.[1];
  const installed = config?.development?.targets?.win?.install?.expectedInstalledPath;
  if (typeof localAppData !== "string" || !WIN_ABSOLUTE.test(localAppData) || typeof installed !== "string" || !WIN_ABSOLUTE.test(installed)) return [];
  const root = pathParts(localAppData).map((part) => part.toLowerCase());
  const parts = pathParts(installed);
  if (parts.some((part) => part === "." || part === "..")) return [];
  if (parts.length < root.length + 2 || !root.every((part, index) => parts[index].toLowerCase() === part)) return [];
  const name = parts[root.length];
  return name.toLowerCase() === "programs" || !productDirOk(name) ? [] : [name];
}

export function journeysReceiptFromOutput(stdout) {
  const dir = String(stdout ?? "").match(/^run \S+ \((.+)\)\s*$/m)?.[1];
  return dir ? path.join(dir, "receipt.json") : null;
}

export function evidencePathFromOutput(stdout) {
  const line = String(stdout).split(/\r?\n/).reverse().find((item) => item.startsWith("[qa]") && /evidence\s+\S/.test(item));
  return line?.match(/evidence\s+(.+?)\s*$/)?.[1] ?? null;
}

export function assertSnapshotConfigured(qaConfigFile) {
  let table;
  try { table = loadTomlParse()(readFileSync(qaConfigFile, "utf8")); } catch (error) {
    rethrowIfTomlLoadError(error);
    throw new Error(`qa.config ${qaConfigFile} is not readable TOML: ${error.message}`);
  }
  const snapshot = table?.snapshot;
  const named = snapshot && typeof snapshot === "object" && (
    (typeof snapshot.app_name === "string" && snapshot.app_name.trim()) || (Array.isArray(snapshot.extra_paths) && snapshot.extra_paths.length) || snapshot.suite_shared === true || snapshot.android);
  if (!named) throw new Error(`QA journeys run on the real app data under a snapshot and restore (GATE-CONTRACT GC-A10, rightkit#1437): ${qaConfigFile} has no usable [snapshot] table (app_name, extra_paths, suite_shared or android, plus process_names and the [[snapshot.credentials]] items a journey changes). Declare it; no memory backend, test-mode or dummy data stands in for it`);
}

export const SOURCE_QA_REMOVED = "source QA is removed (GATE-CONTRACT GC-A07): QA journeys run after the build against the installed dev copy";

export async function runQa({ stage, platform, releaseIdArg, configPath, deps = {} }) {
  if (stage === "source") throw new Error(SOURCE_QA_REMOVED);
  if (stage !== "installed") throw new Error(`--stage must be installed (${SOURCE_QA_REMOVED})`);
  if ((deps.env ?? process.env)[QA_RUN_ENV]) throw new Error(`refusing to seal a QA receipt inside a QA run (${QA_RUN_ENV} is set): sealing and signing happen outside test execution`);
  const executionStartedAt = new Date();
  const clock = deps.now ?? (() => performance.now());
  const msSince = (start) => Math.round(clock() - start);
  const timingStart = clock();
  const timingsMs = { mount: null, install: null, run: null, journeys: null, total: null };
  const reportTiming = (step, ms) => { timingsMs[step] = ms; if (!deps.quiet) console.error(`[qa] timing step=${step} ms=${ms}`); };
  const gitRunner = deps.gitRunner ?? spawnSync;
  const appRoot = path.dirname(configPath);
  let release;
  try { release = resolveReleaseSource({ cwd: appRoot, env: deps.env ?? process.env, git: gitRunner }); }
  catch (error) { if (error.code === NO_REPOSITORY_CODE) throw new Error("release config must live inside a Git repository"); throw error; }
  const split = isSnapshotSource(release);
  const repoRoot = gitRootOf(release);
  assertReleaseSource(release, { commandId: "right-release qa", env: deps.env ?? process.env, git: gitRunner, skipPrimaryCheckout: Boolean(deps.skipPrimaryCheckout) });
  assertInsideSource(release, configPath, "the release config");
  const source = split ? snapshotSourceIdentity(release, gitRunner) : sourceIdentity(repoRoot, gitRunner);
  const config = await importReleaseConfig(configPath, { query: `qa=${source.commit}` });
  if (!config?.app || !config?.version) throw new Error("release config must expose app and version");
  const { floor, digest: floorDigest } = loadQaFloor(deps.floorDir);
  const problems = validateAppQaConfig(config.qa, floor, stage);
  if (problems.length) throw new Error(`release config QA plan does not meet the protected QA floor:\n- ${problems.join("\n- ")}`);

  let releaseId = releaseIdArg;
  let sealed = null;
  let artifacts = [];
  {
    if (!releaseId) throw new Error("--release <sealed-id> is required for the installed stage");
    sealed = (deps.verifySealedRelease ?? verifySealedRelease)(path.join(repoRoot, ".right-release", "sealed", releaseId, platformDirOf(platform)), { allowTestSeal: true });
    if (split) assertBindsSource(release, sealed.manifest, "the sealed release");
    else if (sealed.manifest.commit !== source.commit) throw new Error("sealed release was built from a different commit than the current checkout");
    artifacts = sealed.manifest.files.map((file) => ({ name: file.name, sha256: file.sha256, sizeBytes: file.sizeBytes }));
  }

  const key = ensureQaReceiptKey({ env: deps.env ?? process.env, credentialStore: deps.credentialStore, provision: deps.provision ?? provisionKeyOnHost });
  const journeysDeclared = config.qa.journeys ?? null;
  assertInsideSource(release, path.resolve(appRoot, config.qa.config), "qa.config");
  if (journeysDeclared) {
    assertInsideSource(release, path.resolve(appRoot, journeysDeclared.manifest ?? "journeys.toml"), "qa.journeys.manifest");
    if (journeysDeclared.receipt) assertInsideSource(release, path.resolve(appRoot, String(journeysDeclared.receipt)), "qa.journeys.receipt");
  }
  if (config.qa.runner && !deps.runnerFile) assertInsideSource(release, path.resolve(appRoot, config.qa.runner), "qa.runner");
  let managedRunner = null;
  let runnerFile = deps.runnerFile;
  if (!runnerFile) {
    if (!config.qa.runner && isRunnerVersion(config.qa.version)) {
      managedRunner = (deps.resolveManagedRunner ?? resolveManagedQaRunner)({ dataRoot: resolveManagedRoots({ env: deps.env ?? process.env }).gateRoot, platform, version: String(config.qa.version) });
      runnerFile = managedRunner.file;
    } else runnerFile = resolveRunner({ qa: config.qa, appRoot });
  }
  const runnerSha = sha256File(runnerFile);
  if (managedRunner && managedRunner.sha256 !== runnerSha) throw new Error(`the managed rightkit-qa ${managedRunner.version} changed between its verification and its digest; refusing to seal`);
  const journeysConfig = config.qa.journeys ?? null;
  const qaConfig = path.resolve(appRoot, config.qa.config);
  if (!existsSync(qaConfig)) throw new Error(`qa.config does not exist: ${qaConfig}`);
  if (journeysConfig) assertSnapshotConfigured(qaConfig);
  let installedQa = null;
  let installedBefore = null;
  let installedAfter = null;
  let installedStep = null, installedMs = 0;
  if (stage === "installed" && config.qa.installed !== false) {
    const payloadCopy = parsePayloadCopyConfig(config.qa.installed);
    const prepareStart = clock();
    installedQa = (deps.prepareInstalled ?? prepareInstalledArtifacts)({
      sealedDir: sealed.sealedDir, manifest: sealed.manifest, platform,
      installDir: typeof config.qa.installed === "object" ? config.qa.installed.installDir ?? null : null,
      mainExe: windowsMainExeHints(config),
      ...(payloadCopy ? { payloadCopy } : {}),
      deps: { log: (event) => { if (!deps.quiet) console.error(`[qa] ${JSON.stringify(event)}`); } },
    });
    installedBefore = typeof installedQa?.hashExecutables === "function" ? installedQa.hashExecutables() : (installedQa?.installed ?? installedQa?.sealed ?? null);
    installedStep = platform === "win" ? "install" : "mount";
    installedMs = msSince(prepareStart);
  }
  let run, journeysRun = null, journeysBuildCopy = null;
  let evidenceFile = null, evidence = null, evidenceSha256 = null;
  try {
    const expand = (value) => String(value).replaceAll("{sealedDir}", sealed?.sealedDir ?? "").replaceAll("{releaseId}", releaseId)
      .replaceAll("{installedApp}", installedQa?.installedApp ?? "").replaceAll("{installedDir}", installedQa?.installedDir ?? "").replaceAll("{qaRoot}", installedQa?.qaRoot ?? "");
    const installedDirs = installedDirNames(config, deps.env ?? process.env);
    const sourceListing = split && journeysConfig && !journeysConfig.receipt
      ? (deps.writeSourceListing ?? writeQaSourceListing)({ source: release, dir: path.join(repoRoot, ".right-release", "qa-source"), git: gitRunner })
      : null;
    const runCwd = appRoot;
    const stageEnv = deps.env ?? process.env;
    const classAForRoot = sourceListing && stageEnv[CLASS_A_ENV] ? (deps.verdictForCwd ?? verdictForCwd)(stageEnv, journeysBuildWorkspace({ manifestFile: path.resolve(appRoot, journeysConfig.manifest ?? "journeys.toml"), appRoot, args: (journeysConfig.args?.[stage] ?? []).map(String) })) : null;
    const baseEnv = { ...process.env };
    if (!split) {
      for (const k of Object.keys(baseEnv)) {
        if (/^(RK_GATE_|RUSTRIGHT_|RIGHTKIT_(BUILD_|CARGO_|CARRIED_|MANAGED_AGENT_))/.test(k)) delete baseEnv[k];
      }
    }
    const runEnv = {
      ...baseEnv, ...(sourceListing ? { [QA_SOURCE_LISTING_ENV]: sourceListing } : {}), ...(classAForRoot ? { [CLASS_A_ENV]: classAForRoot } : {}), RIGHT_RELEASE_QA_STAGE: stage, RIGHT_RELEASE_QA_COMMIT: source.commit, RIGHT_RELEASE_QA_RELEASE_ID: releaseId,
      ...(sealed ? { RIGHT_RELEASE_QA_SEALED_DIR: sealed.sealedDir } : {}), ...(installedDirs.length ? { RIGHTKIT_QA_INSTALLED_DIRS: installedDirs.join(";") } : {}), ...(installedQa?.env ?? {}),
    };
    const args = ["run", "--config", qaConfig, ...((config.qa.args?.[stage] ?? []).map(expand))];
    const installedApp = installedQa?.env?.RIGHT_RELEASE_QA_INSTALLED_APP;
    const envApp = installedQa?.env?.RIGHTKIT_QA_APP_BINARY ?? runEnv.RIGHTKIT_QA_APP_BINARY;
    const binarySource = installedApp ? "installed" : envApp ? "env" : "runner-default";
    const loggedBinary = installedQa?.env?.RIGHTKIT_QA_APP_BINARY ?? installedApp ?? envApp;
    if (!deps.quiet) console.error(`[qa] binary ${loggedBinary ? path.resolve(String(loggedBinary)) : "not set"} source=${binarySource}`);
    const useAqua = (deps.shouldUseAquaQaRunner ?? shouldUseAquaQaRunner)({ platform: deps.hostPlatform ?? process.platform, env: stageEnv });
    const runViaAqua = (cmd, argv, opts) => (deps.runInAqua ?? runInMacAquaSession)({ command: cmd, args: argv, cwd: opts?.cwd, env: opts?.env });
    const useDesktop = !useAqua && (deps.shouldUseWindowsDesktopQaRunner ?? shouldUseWindowsDesktopQaRunner)({ platform: deps.hostPlatform ?? process.platform, env: process.env });
    const runViaDesktop = (cmd, argv, opts) => (deps.desktopSessionRun ?? desktopSessionRun)(cmd, argv, opts);
    const defaultExec = useAqua ? runViaAqua : useDesktop ? runViaDesktop : spawnSync;
    const execRunner = deps.spawnRunner ?? defaultExec;
    const execJourneys = deps.spawnJourneys ?? deps.spawnRunner ?? defaultExec;
    const runStart = clock();
    run = execRunner(runnerFile, args, {
      cwd: runCwd, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024,
      env: runEnv,
    });
    reportTiming("run", msSince(runStart));
    evidenceFile = evidencePathFromOutput(run.stdout);
    if (evidenceFile && existsSync(evidenceFile)) {
      const bytes = readFileSync(evidenceFile);
      evidenceSha256 = createHash("sha256").update(bytes).digest("hex");
      evidence = JSON.parse(bytes.toString("utf8"));
    }
    if (journeysConfig && !journeysConfig.receipt) {
      const journeysStart = clock();
      const journeysArgs = (journeysConfig.args?.[stage] ?? []).map(expand);
      // Journeys run only from the gate's stored build: the gate derives their build step from journeys.toml (the manifest's own
      // `rustright` build has no broker under the Go gate). QA finds the workspace that kept them and compiles nothing.
      {
        const prebuilt = journeysConfig.prebuilt && typeof journeysConfig.prebuilt === "object" ? journeysConfig.prebuilt : {};
        if (journeysArgs.some((arg) => arg === "--from-cargo-json" || arg.startsWith("--from-cargo-json=") || arg === "--prebuilt-attestation" || arg.startsWith("--prebuilt-attestation="))) throw new Error("qa.journeys.args must not carry --from-cargo-json or --prebuilt-attestation: qa.journeys.prebuilt produces them");
        const located = deps.gateBin ? { gate: deps.gateBin } : locateManagedGate({ env: stageEnv });
        if (!located.gate) throw new Error(`qa.journeys needs the gate to read the stored build: ${located.problem ?? "no gate binary was located"}`);
        const gate = located.gate;
        let ids = journeyIdsOf(journeysArgs);
        if (ids.length === 0) {
          ids = criticalJourneyIds(loadTomlParse()(readFileSync(path.resolve(appRoot, journeysConfig.manifest ?? "journeys.toml"), "utf8")), platform);
          for (const id of ids) journeysArgs.push("--id", id);
        }
        const input = (deps.prepareJourneyInput ?? prepareJourneyInput)({
          repoRoot, commit: source.commit, workspace: prebuilt.workspace ? String(prebuilt.workspace) : null, ids, gateBin: gate, appSubpath: path.relative(repoRoot, appRoot).split(path.sep).join("/"), ...(prebuilt.guard ? { guard: journeysConfig.prebuilt.guard } : {}),
          outDir: path.join(repoRoot, ".right-release", "qa-journeys", releaseId, platform),
        });
        journeysArgs.push("--from-cargo-json", input.listing, "--prebuilt-attestation", input.attestation);
        journeysBuildCopy = { listing: readFileSync(input.listing, "utf8"), appSubpath: path.relative(repoRoot, appRoot).split(path.sep).join("/"), guard: prebuilt.guard ? journeysConfig.prebuilt.guard : undefined };
      }
      journeysRun = execJourneys(runnerFile, ["journeys", "run", "--root", runCwd, ...journeysArgs], {
        cwd: runCwd, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024, env: runEnv,
      });
      reportTiming("journeys", msSince(journeysStart));
      // The gate's build copy is read again after the run: a gate build that moved it during the run would leave the journeys reading other files, so nothing is sealed.
      if (journeysBuildCopy) verifyBuildCopy({ listing: journeysBuildCopy.listing, repoRoot, commit: source.commit, appSubpath: journeysBuildCopy.appSubpath, guard: journeysBuildCopy.guard });
    }
    if (installedQa) {
      installedAfter = typeof installedQa.hashExecutables === "function" ? installedQa.hashExecutables() : (installedQa.after ?? installedQa.sealed ?? null);
    }
  } finally {
    const cleanupStart = clock();
    installedQa?.cleanup();
    if (installedStep) reportTiming(installedStep, installedMs + msSince(cleanupStart));
  }
  if (!deps.quiet) { process.stdout.write(String(run.stdout ?? "")); process.stderr.write(String(run.stderr ?? "")); }
  if (sha256File(runnerFile) !== runnerSha) throw new Error("the rightkit-qa runner changed while QA was running; refusing to seal");
  let journeys = null;
  let required = evaluateRequiredChecks({ floor, stage, qa: config.qa, evidence });
  if (journeysConfig && floor.journeys) {
    if (journeysRun && !deps.quiet) { process.stdout.write(String(journeysRun.stdout ?? "")); process.stderr.write(String(journeysRun.stderr ?? "")); }
    const manifestFile = path.resolve(appRoot, journeysConfig.manifest ?? "journeys.toml");
    const receiptFile = journeysConfig.receipt ? path.resolve(appRoot, String(journeysConfig.receipt)) : journeysReceiptFromOutput(journeysRun?.stdout);
    const validation = receiptFile
      ? validateJourneysReceipt({ runnerFile, runnerSha256: runnerSha, receiptFile, manifestFile, manifestRelPath: relativePosix(split ? release.snapshot : repoRoot, manifestFile), platform, spawn: deps.spawnValidator ?? deps.spawnRunner ?? spawnSync })
      : { ok: false, problems: ["rightkit-qa journeys run reported no run directory, so there is no journeys receipt to validate"], block: null };
    if (!deps.quiet) for (const problem of validation.problems) console.error(`[qa] journeys: ${problem}`);
    journeys = validation.block;
    required = required.map((item) => (item.id === floor.journeys.floorId ? journeyRequiredItem({ floorId: item.id, validation }) : item));
  }
  const executionFinishedAt = new Date();
  timingsMs.total = msSince(timingStart);
  if (!deps.quiet) console.error(`[qa] timing total ms=${timingsMs.total}`);
  if (run.status !== 0 && evidence) evidence = { ...evidence, status: "failed" };
  const tested = installedQa ? {
    artifact: installedQa.artifact ?? null,
    artifactSha256: installedQa.artifactSha256 ?? null,
    sealed: installedQa.sealed ?? [],
    installed: installedBefore ?? [],
    after: installedAfter ?? [],
    launched: launchedExecutablesFromEvidence(evidence),
  } : null;
  const receipt = sealQaReceipt(buildQaReceipt({
    stage, app: config.app, platform, releaseId, source, closure: dependencyClosure(repoRoot, source.commit, gitRunner),
    releaseConfigSha256: sha256File(configPath), qa: config.qa, floor, floorDigest,
    policyBundleDigest: deps.policyBundleDigest ?? currentPolicyBundleDigest(deps.floorDir),
    runner: { basename: path.basename(runnerFile).replace(/\.exe$/i, ""), path: runnerFile, sha256: runnerSha, ...(managedRunner ? { version: managedRunner.version, source: "managed" } : {}) },
    evidence, evidenceSha256, required, artifacts, journeys, tested,
    execution: {
      startedAt: executionStartedAt.toISOString(), finishedAt: executionFinishedAt.toISOString(),
      runnerPids: [run.pid, journeysRun?.pid].filter((pid) => Number.isInteger(pid) && pid > 0), sealerPid: process.pid,
      timingsMs: { ...timingsMs },
    },
  }), key);
  const file = qaReceiptPath({ repoRoot, releaseId, platform, stage });
  writeQaReceipt(file, receipt);
  return { receipt, file };
}

function usage(code) {
  console.log("usage: right-release qa --stage installed --platform mac|win [--release <sealed-id>] [--config right-release.config.json] [--qualification-plan <file>]\n       (seals the QA receipt; admission is warn or refuse per app in qa-admission-policy.json; refused inside a QA run)\n       right-release qa audit [--app <dir>] [--json] [--since <YYYY-MM-DD>]\n       right-release qa policy show | set --repo <rightkit checkout> --app <app> --mode warn|refuse --set-by <name> [--stage installed]\n                             | approve-runner --repo <rightkit checkout> --runner <file> --version <v> --platform mac|win --set-by <name> [--note <text>]\n       (policy writes name their checkout with --repo or --dir and are refused inside node_modules or a trusted-gates root)");
  process.exit(code);
}

export function journeysBuildWorkspace({ manifestFile, appRoot, args = [] }) {
  if (!existsSync(manifestFile)) return appRoot;
  const doc = loadTomlParse()(readFileSync(manifestFile, "utf8"));
  const ids = new Set();
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === "--id" && args[index + 1]) ids.add(String(args[index + 1]));
    else if (String(args[index]).startsWith("--id=")) ids.add(String(args[index]).slice("--id=".length));
  }
  const journeys = (Array.isArray(doc.journey) ? doc.journey : []).filter((journey) => ids.size === 0 || ids.has(String(journey.id)));
  const wanted = new Set(journeys.filter((journey) => journey.adapter).map((journey) => String(journey.adapter)));
  const builds = (Array.isArray(doc.adapter) ? doc.adapter : [])
    .filter((adapter) => Array.isArray(adapter.build) && (ids.size === 0 || wanted.has(String(adapter.name))))
    .map((adapter) => ({ name: `adapter ${adapter.name}`, command: adapter.build.map(String) }));
  if (Array.isArray(doc.app_build?.command) && journeys.some((journey) => !journey.adapter)) builds.push({ name: "app_build", command: doc.app_build.command.map(String) });
  const dirOf = (command) => {
    const separator = command.indexOf("--");
    const index = command.findIndex((value, at) => (separator < 0 || at < separator) && (value === "--manifest-path" || value.startsWith("--manifest-path=")));
    if (index < 0) return appRoot;
    const manifest = command[index] === "--manifest-path" ? command[index + 1] : command[index].slice("--manifest-path=".length);
    return manifest ? path.dirname(path.resolve(appRoot, manifest)) : appRoot;
  };
  const dirs = new Map();
  for (const build of builds) { const dir = dirOf(build.command); dirs.set(dir, [...(dirs.get(dir) ?? []), build.name]); }
  if (dirs.size === 0) return appRoot;
  if (dirs.size > 1) {
    throw new Error(`${manifestFile}: the journeys builds of this run select different rustright workspaces (${[...dirs].map(([dir, names]) => `${dir}: ${names.join(", ")}`).join("; ")}); one run carries one Class A verdict, so name one journey set per run with --id`);
  }
  return [...dirs.keys()][0];
}

export async function main(args) {
  if (args[0] === "audit") process.exit(auditMain(args.slice(1)));
  if (args[0] === "policy") process.exit(policyMain(args.slice(1), { program: "right-release qa policy" }));
  if (args[0] === "runner") process.exit(runnerMain(args.slice(1), { program: "right-release qa runner" }));
  let qualificationPlan = null;
  let stage = "installed", platform = process.platform === "win32" ? "win" : "mac", releaseId = "", configName = defaultReleaseConfigFile();
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--stage") stage = args[++index];
    else if (arg === "--platform") platform = args[++index];
    else if (arg === "--release") releaseId = args[++index];
    else if (arg === "--config") configName = args[++index];
    else if (arg === "--qualification-plan") {
      if (qualificationPlan !== null || !args[index + 1] || args[index + 1].startsWith("--")) usage(2);
      qualificationPlan = args[++index];
    }
    else if (arg === "-h" || arg === "--help") usage(0);
    else { console.error(`right-release qa: unknown argument: ${arg}`); process.exit(2); }
  }
  if (stage === "source") { console.error(`right-release qa: ${SOURCE_QA_REMOVED}`); process.exit(2); }
  if (!QA_STAGES.includes(stage)) { console.error("right-release qa: --stage must be installed"); process.exit(2); }
  if (platform !== "win" && platform !== "mac") { console.error("right-release qa: --platform must be win or mac"); process.exit(2); }
  try {
    if (qualificationPlan !== null) {
      const { checkQaPlan } = await import("./gate/qualification-plan.mjs");
      checkQaPlan(qualificationPlan, path.resolve(configName), platform);
    }
    const { receipt, file } = await runQa({ stage, platform, releaseIdArg: releaseId, configPath: path.resolve(configName) });
    console.log(`right-release qa: ${stage} receipt ${receipt.status} ${receipt.digest.slice(0, 16)} -> ${file}`);
    for (const item of receipt.required) console.log(`  ${item.id}: ${item.status}`);
    process.exit(receipt.status === "passed" ? 0 : 1);
  } catch (error) {
    console.error(`right-release qa: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) await main(process.argv.slice(2));
