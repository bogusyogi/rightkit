#!/usr/bin/env node
import { recordLockChild } from "./snapshot.mjs";
import { createHash } from "node:crypto";
import {
  chmodSync,
  closeSync,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statfsSync,
  statSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { awaitStartBarrier, startBarrierOf } from "./start-barrier.mjs";
import { preflightOwnershipScope } from "./ownership-scope.mjs";
import { spawn, spawnSync } from "./background-process.mjs";
import { RightKitRegistryError, SNAPSHOT_ENV, SNAPSHOT_FILE, assertManifestRegistryEvidence, loadAdmittedSnapshot, prepareRightKitResolution, registryManifestFields, rightKitLockInventory, writeAdmissionRecord, writeSnapshot } from "./rightkit-registry-resolver.mjs";
import { formatAdmission, formatNotRun, runAdmission } from "./admission.mjs";
import { HOST_ROWS, sccacheRefusal } from "./admission-host.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { fileURLToPath } from "node:url";
import { dirtyBuildInputs, resolveReleaseBuildInputs } from "./release-invocation.mjs";
import { assertInsideSource, assertReleaseSource, gitRootOf, isSnapshotSource, resolveReleaseSource, sourceRootOf } from "./release-source-identity.mjs";
import { resolveNativeCargoLayout } from "./native-cargo-layout.mjs";
import { ArtifactPathError, assertSplitCommandPaths, boundTargetsEvidence, releaseCommandSteps, resolveArtifactPath as resolveSplitArtifactPath, splitArtifactContext } from "./release-artifact-path.mjs";
import { devtoolsEvidence, resolveDevtoolsAllowance } from "./devtools-policy.mjs";
import { commandOutputPortable, releaseEnvironment, resolveReleaseLayout, runBuildStateMachine, verifySealedRelease, watchProgress } from "./release-state.mjs";
import { acquireCacheLease, acquireSuiteBuildSlot, applyCachePrune, assertWriteVolumeFloors, inspectCache, inspectWriteVolumes, markCacheEntrySuccessful, planCachePrune, readCachePolicy, resolveCacheLayout, resolveSharedCacheIdentity, resolveSharedCacheRoot } from "./cache-policy.mjs";
import { createTargetBridge } from "./target-bridge.mjs";
import { signingReceiptPath } from "./signing-receipts.mjs";
import { MEDIA_SIDECAR_RECEIPT_NAME, validateMediaSidecarConfig, validateMediaSidecarReceipt, windowsSidecarSigningProblems } from "./media-sidecar.mjs";
import { validateNotarizationReceipt } from "./macos-notarization.mjs";
import { brokerManagedHost } from "./cargo-contract.mjs";
import { sccacheRequired, settleBuildEnvironment, underGateStep } from "./gate-step-env.mjs";
import { ensureLegacyTargetLink, resolveReleaseCacheMode } from "./release-cache-mode.mjs";
import { resolveTargetRoot } from "./cargo-target.mjs";
import { assertNsisInPlaceUpgradeContract } from "./nsis-upgrade-contract.mjs";
import { collectSwiftToolVersions, planSwiftBuild } from "./swift-build-context.mjs";
import { planIosNativeBuild, planNativeBuild, resolveIosBuildContext } from "./ios-build-context.mjs";
import { packageCommandOptional, requiredBuildExecutables, resolveProjectType, targetUsesMsix } from "./project-type.mjs";
import { buildPathPrefix, collectPreflight, formatPreflight, preflightFailures } from "./preflight.mjs";
import { acquireRunHeavySlot, heavyCommandEnvironment, summarizePreBrokerWaits, terminateProcessTree, withLocalHeavySlot } from "./heavy-command.mjs";
import { processGroupCpuSeconds } from "./process-liveness.mjs";
import { cancelAndReapManagedRequest, firstManagedRequestId, progressClock, releaseProgressLimits } from "./progress-control.mjs";
import { beginArtifactLease, completeArtifactLease, managedArtifactCandidate, markerPath, materializeArtifacts, readArtifactMarker, retainArtifacts, resolveArtifactDir, resolveManagedRoot } from "./artifact-storage.mjs";
import { gateAdmissionRecord, producerFilesOf, readGateStored } from "./gate-release-admission.mjs";
import { macosCodesignEnvironment } from "./codesign-environment.mjs";
import { ANDROID_RECEIPT_NAME, androidSealEntry, validateAndroidTarget, verifyAndroidReceipt } from "./android-release.mjs";
import { IOS_RECEIPT_NAME, iosSealEntry, verifyIosReceipt } from "./ios-package-recipe.mjs";
import { expandIosPackageTarget } from "./package-recipe-targets.mjs";
import { assertUpdaterKeyId, assertUpdaterSignature, isSuiteUpdaterApp, resolveUpdaterTrust } from "./github-updater-release.mjs";
import { platformDirOf } from "./platform-dir.mjs";
import { tripwireEnvironment, tripwireForRun } from "./compiler-tripwire.mjs";
import { acquireStoredApp } from "./stored-app-input.mjs";
import { assertBuildAppInGateStep, assertPackageOutsideGate, assertReusableSeal, isSplitTarget, writeStoredAppReceipt, RESUME_REFUSED, SPLIT_PLATFORMS, STORED_APP_ENV } from "./sign-half.mjs";

// The gate's rebuild of a commit (RK_GATE_IGNORE_SEALED=1) must not reuse an earlier seal of the same release id.
const ignoreSealed = process.env.RK_GATE_IGNORE_SEALED === "1";

const IOS_PIPELINE_FINGERPRINT = createHash("sha256")
  .update(["ios-package-recipe.mjs", "ios-host.mjs"].map((file) => `${file}:${createHash("sha256").update(readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), file))).digest("hex")}`).join("\n"))
  .digest("hex")
  .slice(0, 16);

const SHARED_PIPELINE_FINGERPRINT_SOURCES = ["signing-receipts.mjs", "tauri-bundle-marker.mjs", "media-sidecar.mjs", "media-sidecar-catalog.mjs"];
const WIN_PIPELINE_FINGERPRINT_SOURCES = [...SHARED_PIPELINE_FINGERPRINT_SOURCES, "sign-windows.mjs", "signing-env.mjs", "signing-identity.mjs", "nsis-payload.mjs", "msix-build.mjs", "msix-plan.mjs"];
const MAC_PIPELINE_FINGERPRINT_SOURCES = [...SHARED_PIPELINE_FINGERPRINT_SOURCES, "sign-macos.mjs", "macos-signing-session.mjs", "codesign-environment.mjs", "codesign-shim.mjs", "codesign-argv.mjs", "osascript-guard.mjs", "dmg-build.mjs", "dmg-layout.mjs", "dmg-spec.mjs", "swift-mac-dmg.mjs", "mac-bundle-signing.mjs", "mac-signing-matrix.mjs", "mac-sign-core.mjs", "macos-file-evidence.mjs", "swift-mac-app.mjs", "rightkit-signing-agent.mjs", "notarize-macos.mjs", "macos-notarization.mjs"];
const digestPipelineSources = (sources, extra = "") => {
  const h = createHash("sha256");
  h.update(sources.map((file) => `${file}:${createHash("sha256").update(readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), file))).digest("hex")}`).join("\n"));
  if (extra) h.update(extra);
  return h.digest("hex").slice(0, 16);
};
const WIN_PIPELINE_FINGERPRINT = digestPipelineSources(WIN_PIPELINE_FINGERPRINT_SOURCES);
const MAC_PIPELINE_FINGERPRINT = digestPipelineSources(MAC_PIPELINE_FINGERPRINT_SOURCES);
const ANDROID_PIPELINE_FINGERPRINT = digestPipelineSources(["android-release.mjs", "android-aab-scan.mjs", "android-ndk.mjs", ...SHARED_PIPELINE_FINGERPRINT_SOURCES]);

function buildPreflight({ config, configPath, appRoot, repoRoot, platform, nativeLayout, target, pinnedCargoLocks = [], releaseSource = null, sourceRoot = repoRoot, artifactPaths = null }) {
  let version;
  try {
    version = JSON.parse(readFileSync(path.join(appRoot, "package.json"), "utf8")).version;
  } catch {
    version = undefined;
  }
  const ownershipScope = preflightOwnershipScope({ repoRoot: sourceRoot, appRoot, platform, target, nativeAssembly: config?.nativeAssembly });
  return collectPreflight({
    platform,
    ownershipScope,
    appRoot,
    repoRoot,
    releaseSource,
    splitTargets: artifactPaths,
    app: config.app,
    configPath,
    version: undefined,
    cargoLockPaths: [...(nativeLayout?.lockCandidates ?? []), ...pinnedCargoLocks],
    projectType: resolveProjectType({ appRoot, config, target }),
    rust: Boolean(nativeLayout) || pinnedCargoLocks.length > 0,
    bridge: Boolean(nativeLayout),
    msix: targetUsesMsix(target),
  });
}

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
const WORKER = path.join(TOOL_ROOT, "release.mjs");
const RELEASE_TOOL_VERSION = JSON.parse(readFileSync(path.join(TOOL_ROOT, "package.json"), "utf8")).version;
const args = process.argv.slice(2);
let configName = defaultReleaseConfigFile();
let platform = process.platform === "win32" ? "win" : process.platform === "darwin" ? "mac" : process.platform;
let dryRun = false;
let skipChecks = false;
let resumeFrom = null;
let registryAdmissionOut = null;
// `build-app` is the build half (a gate step, the one command that compiles). Every other command here on a split target is the
// sign half: it takes the unsigned app out of the gate's store, signs and seals it, and starts no compiler (sign-half.mjs, compiler-tripwire.mjs).
let buildApp = false;
let signOnly = false;
let storedApp = null;
const runTripwire = tripwireForRun();
const CARGO_NAMES = ["CARGO_TARGET_DIR", "CARGO_HOME", "RUSTC_WRAPPER", "RUSTC", "CARGO", "SCCACHE_DIR", "SCCACHE_CACHE_SIZE", "SCCACHE_BASEDIRS", "SCCACHE_IGNORE_SERVER_IO_ERROR", "RIGHT_RELEASE_CACHE_OWNER"];

for (let i = 0; i < args.length; i += 1) {
  const arg = args[i];
  if (arg === "--config") configName = args[++i];
  else if (arg === "--platform") platform = args[++i];
  else if (arg === "--dry-run") dryRun = true;
  else if (arg === "--build-app") buildApp = true;
  else if (arg === "--skip-checks") skipChecks = true;
  else if (arg === "--resume-from") resumeFrom = args[++i];
  else if (arg === "--registry-admission-out") registryAdmissionOut = args[++i];
  else if (arg === "--tier" || arg.startsWith("--tier=")) fail("build is tier-neutral; select patch or update only during upload");
  else if (arg === "-h" || arg === "--help") usage(0);
  else fail(`unknown argument: ${arg}`);
}
if (platform !== "win" && platform !== "mac" && platform !== "android" && platform !== "ios") fail("--platform must be win, mac, android or ios");
if (buildApp) { try { assertBuildAppInGateStep(process.env); } catch (error) { fail(error.message); } }
if (resumeFrom && !["prepackage", "sign", "package", "post-sign", "harden"].includes(resumeFrom)) fail("--resume-from must be prepackage, sign, package, post-sign, or harden");

const nativeReal = (file) => { try { return realpathSync.native(file); } catch { return file; } };
const configPath = nativeReal(path.resolve(configName));
const invocationRoot = path.dirname(configPath);
let releaseSource;
try { releaseSource = resolveReleaseSource({ cwd: process.env.RK_GATE_CHECKOUT ? process.cwd() : invocationRoot }); }
catch (error) { fail(error.code === "RK_SOURCE_NO_REPOSITORY" ? `git rev-parse --show-toplevel failed: ${error.message}` : `${error.code ?? "RK_SOURCE_IDENTITY"}: ${error.message}`); }
const splitSource = isSnapshotSource(releaseSource);
const repoRoot = gitRootOf(releaseSource);
const sourceRoot = sourceRootOf(releaseSource);
try { assertReleaseSource(releaseSource, { commandId: "right-release build", skipCleanCheck: true }); } catch (error) { fail(error.message); }
try { assertInsideSource(releaseSource, configPath, "the release config"); } catch (error) { fail(error.message); }
const relativeConfig = path.relative(nativeReal(sourceRoot), nativeReal(configPath)).replaceAll("\\", "/");
if (relativeConfig.startsWith("../")) fail(splitSource ? "release config must live inside the snapshot" : "release config must live inside the Git repository");
const sourceProblems = (inputs, commitId) => (splitSource ? [] : dirtyBuildInputs(repoRoot, inputs, commitId));
const appRoot = path.dirname(configPath);
const layout = resolveReleaseLayout({ repoRoot, configPath });
const vaultRoot = layout.vaultRoot;
let lock;
let child = null;
let suiteSlot;
let cacheLease;
let heavySlot;
let heavyDecisionOfRun = null;
let interrupted;
let requestActiveRunStop = null;

const DOOR_REGISTRY_ADMISSION_SCHEMA = "rightkit.door-registry-admission/1";

if (registryAdmissionOut) await registryAdmissionOnly();
const admitted = await admit();

if (dryRun) {
  console.log(`right-release build dry-run: ${admitted.config.app} ${admitted.config.version} ${platform}`);
  console.log(`config: ${configPath}`);
  console.log(`commit: ${admitted.commit}`);
  for (const line of formatAdmission(admitted.result)) console.log(line);
  process.exit(0);
}

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.once(signal, () => {
    interrupted = new Error(`release interrupted by ${signal}`);
    process.exitCode = signal === "SIGINT" ? 130 : 143;
    if (requestActiveRunStop) void requestActiveRunStop(interrupted.message);
    else if (child?.pid) killTree(child.pid);
  });
}

try {
  throwIfInterrupted();
  const commit = releaseSource.commit;
  try { assertReleaseSource(releaseSource, { commandId: "right-release build", skipPrimaryCheckout: true, skipCleanCheck: Boolean(resumeFrom) }); } catch (error) { fail(error.message); }
  mkdirSync(path.join(vaultRoot, "locks"), { recursive: true });
  lock = acquireLock(path.join(vaultRoot, "locks", `${platform}.lock.json`));
  const shortCommit = commit.slice(0, 8);
  const dirtyConfig = sourceProblems({ include: [relativeConfig], required: [relativeConfig] }, commit);
  if (dirtyConfig.length > 0) fail(`dirty release config cannot be executed:\n${dirtyConfig.map((file) => `- ${file}`).join("\n")}`);
  const config = await loadReleaseConfig(commit);
  if (!config?.app || !config?.version) fail("release config must expose app and version");
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(config.app) || !/^[A-Za-z0-9][A-Za-z0-9._+-]*$/.test(config.version)) {
    fail("app and version must be safe release-id components");
  }
  const target = config.targets?.[platform];
  if (platform !== "android" && platform !== "ios" && !target?.package && !packageCommandOptional(target, resolveProjectType({ appRoot, config, target }))) fail(`${config.app} has no ${platform} package command`);
  let iosSpec = null;
  if (platform === "ios") {
    try { iosSpec = expandIosPackageTarget(target, { appRoot }).recipe?.spec ?? null; } catch (error) { fail(`${config.app} ios ${error.message}`); }
    if (!iosSpec) fail(`${config.app} ios must declare targets.ios.iosPackage`);
  }
  let androidTarget = null;
  if (platform === "android") {
    try { androidTarget = validateAndroidTarget(target, { root: appRoot }); } catch (error) { fail(`${config.app} android ${error.message}`); }
  }
  const projectType = resolveProjectType({ appRoot, config, target });
  const isSwiftBuild = projectType === "swiftpm";
  const isGoBuild = projectType === "go";
  const iosContext = iosSpec !== null
    ? resolveIosBuildContext({ appRoot, config, target, iosSpec, exec: (cmd, runArgs) => commandOutputAt(cmd, runArgs, appRoot), assertExecutables })
    : null;
  const nativeIos = iosContext?.nativeIos ?? false;
  const nativeLayout = isGoBuild ? null : iosContext ? iosContext.nativeLayout : resolveNativeCargoLayout({ appRoot, config });
  let artifactPaths = null;
  // A split's Cargo target is the one the gate's compile stage proved (the carrier map's output directories); a build the
  // gate started early resolves it once the barrier opens, and its preflight meanwhile skips the bound-target check.
  const resolveSplitArtifacts = () => {
    try {
      assertSplitCommandPaths(releaseCommandSteps({ target, config, root: appRoot }), splitArtifactContext({ cwd: appRoot, env: process.env, nativeLayout, config, target, snapshotRoot: sourceRoot, resolve: false }));
      return splitArtifactContext({
        cwd: appRoot, nativeLayout, config, target, snapshotRoot: sourceRoot,
        env: { ...process.env, RIGHT_RELEASE_ARTIFACT_DIR: resolveArtifactDir({ app: config.app, version: config.version, managedRoot: resolveManagedRoot({ env: process.env }) }) },
      });
    } catch (error) { if (error instanceof ArtifactPathError) fail(error.message); throw error; }
  };
  const splitDeferred = Boolean(splitSource && startBarrierOf(process.env));
  if (splitSource && !splitDeferred) artifactPaths = resolveSplitArtifacts();
  if (platform === "win" && target.signingContract === "windows-raw-exe-authenticode-before-nsis-v1") {
    assertNsisInPlaceUpgradeContract(appRoot, target.nsisUpgradeContract);
  }
  const { requiredInputs, buildInputs, cargoLockPaths: pinnedCargoLocks } = resolveReleaseBuildInputs({ repoRoot: sourceRoot, appRoot, configPath, config, target });
  for (const file of requiredInputs) try { assertInsideSource(releaseSource, file, "a release build input"); } catch (error) { fail(error.message); }
  const dirtyInputs = sourceProblems(buildInputs, commit);
  if (dirtyInputs.length > 0) fail(`dirty files can change the packaged app; resolve them before release:\n${dirtyInputs.map((file) => `- ${file}`).join("\n")}`);
  const hasPackageJson = existsSync(path.join(appRoot, "package.json"));
  const releaseId = `${config.app}-${config.version}-${shortCommit}`;
  const platformDir = platformDirOf(platform);
  const stateRoot = path.join(vaultRoot, "state", releaseId, platformDir);
  if (signOnly) {
    // The one input: the unsigned app the gate stored for this commit, copied out and checked against the gate's reply before any signing.
    try {
      storedApp = acquireStoredApp({ commit, repo: repoRoot, workDir: path.join(stateRoot, "stored-app"), expect: { platform, app: config.app, version: config.version } });
    } catch (error) { fail(error.message); }
    console.error(`[right-release] stored unsigned app verified: ${storedApp.selected.workspace}/${storedApp.selected.step}, ${Object.keys(storedApp.expected).length} file(s) match the gate's SHA-256 map`);
  }
  // The sign half records the tools the build half recorded; it asks no cargo or rustc for a version.
  const recordedTools = () => {
    const tools = { ...storedApp.document.tools, packageNode: process.version };
    if (!/^host:\s*\S+/m.test(String(tools.rustc ?? ""))) tools.rustc = `${tools.rustc ?? "rustc (not recorded by the build half)"}\nhost: ${storedApp.document.triples[0]}`;
    tools.rustHost = /^host:\s*(\S+)/m.exec(tools.rustc)?.[1];
    return tools;
  };
  const toolVersions = signOnly ? recordedTools()
    : isSwiftBuild ? collectSwiftToolVersions({ packageManager: config.packageManager, exec: commandOutput })
    : iosContext ? iosContext.toolVersions
    : collectToolVersions(config.packageManager ?? "pnpm", appRoot, projectType);
  const inputHashes = hashInputs(requiredInputs);
  const signingIdentity = platform === "win" ? {
    contract: target.signingContract ?? "<missing>",
    pipeline: WIN_PIPELINE_FINGERPRINT,
    configSha256: hashFile(configPath),
    receiptInputs: ["raw-exe", "installer", "embedding"].map((phase) => signingReceiptPath({ appRoot, target, platform, phase, stateRoot })),
  } : platform === "mac" ? {
    contract: target.signingContract ?? "<missing>",
    pipeline: MAC_PIPELINE_FINGERPRINT,
    configSha256: hashFile(configPath),
    receiptInputs: ["signing", "notarization"].map((phase) => signingReceiptPath({ appRoot, target, platform, phase, stateRoot })),
  } : platform === "android" ? {
    contract: target.signingContract ?? "<missing>",
    pipeline: ANDROID_PIPELINE_FINGERPRINT,
    configSha256: hashFile(configPath),
    uploadCertSha256: androidTarget.signing.expectedCertSha256,
    receiptInputs: [path.resolve(stateRoot, ANDROID_RECEIPT_NAME)],
  } : platform === "ios" ? {
    contract: "ios-xcodebuild-archive-automatic-v1",
    pipeline: IOS_PIPELINE_FINGERPRINT,
    configSha256: hashFile(configPath),
    teamId: iosSpec.teamId,
    bundleId: iosSpec.bundleId,
    receiptInputs: [path.resolve(stateRoot, IOS_RECEIPT_NAME)],
  } : null;
  if (signingIdentity) inputHashes[".right-release/signing-identity.json"] = hashFileText(JSON.stringify(signingIdentity));
  const cargoLock = nativeLayout?.lockPath;
  const cargoToml = nativeLayout?.manifestPath;
  const swiftPlan = isSwiftBuild ? planSwiftBuild({ appRoot, vaultRoot, platform, target, toolVersions })
    : nativeIos ? planIosNativeBuild({ appRoot, vaultRoot, platform, toolVersions })
    : isGoBuild ? planNativeBuild({ appRoot, vaultRoot, platform, payload: {
      projectType, go: toolVersions.go, architecture: target.architecture ?? process.arch, profile: target.profile ?? "release",
      module: inputHashes[path.join(path.basename(appRoot), "go.mod")], sums: inputHashes[path.join(path.basename(appRoot), "go.sum")],
    } }) : null;
  // A build the gate started early learns the broker's Cargo target only when its barrier opens: the carrier map then
  // names the output directory the compile stage proved. Until then nothing is resolved or created for it.
  const targetDeferred = splitDeferred && !swiftPlan && brokerManagedHost(process.env);
  // The sign half has no Cargo target and asks cargo nothing (not even `cargo metadata`): the stored app is put at its declared paths.
  let managedCargoTarget = signOnly ? null : swiftPlan ? swiftPlan.managedCargoTarget : brokerManagedHost(process.env) && !targetDeferred ? resolveTargetRoot(cargoToml) : null;
  const brokerTarget = Boolean(managedCargoTarget) || targetDeferred;
  const cacheIdentity = swiftPlan ? swiftPlan.identity : resolveSharedCacheIdentity({ cargoLockPath: cargoLock, cargoTomlPath: cargoToml, rustcVerbose: toolVersions.rustc, targetTriple: target.cargoTarget ?? target.targetTriple ?? target.rustTarget ?? toolVersions.rustHost, profile: target.profile ?? "release" });
  const cacheKey = hashFileText(JSON.stringify({ cache: cacheIdentity.fingerprint, signingIdentity })).slice(0, 16);
  const cacheModeRequested = swiftPlan ? swiftPlan.cacheMode : resolveReleaseCacheMode({ requested: process.env.RIGHT_RELEASE_CACHE_MODE, platform, env: process.env });
  const cacheMode = brokerTarget ? "broker" : cacheModeRequested;
  if (brokerTarget && cacheModeRequested === "shared") {
    console.error("[right-release] broker-managed host: the build broker owns CARGO_TARGET_DIR; Cache V2 shared-cache lease/prune/floor checks skipped");
  }
  const sharedCacheRoot = cacheMode === "shared" ? resolveSharedCacheRoot({ platform, env: process.env }) : undefined;
  const sharedLayout = cacheMode === "shared"
    ? resolveCacheLayout({ cacheRoot: sharedCacheRoot, platform, architecture: cacheIdentity.architecture, app: config.app, fingerprint: cacheKey, kind: "release" })
    : undefined;
  // A gate step compiles behind the gate's own stand-in, so it asks for no sccache (item 140).
  if (sccacheRequired(cacheMode, process.env)) assertSccacheVersion(toolVersions.sccache);

  const preflight = buildPreflight({ config, configPath, appRoot, repoRoot: layout.repoRoot, platform, nativeLayout, target, pinnedCargoLocks, releaseSource, sourceRoot, artifactPaths: splitDeferred ? { mode: "split", boundTargets: [] } : artifactPaths });
  const preflightBlockers = preflightFailures(preflight);
  if (preflightBlockers.length > 0) {
    fail(`preflight found ${preflightBlockers.length} blocking problem(s):\n${formatPreflight(preflightBlockers)}`);
  }
  const ownershipEvidence = preflight.find((check) => check.name === "ownership")?.evidence;
  if (!ownershipEvidence) fail("ownership evidence was not produced by release preflight");
  if (ownershipEvidence.commit !== commit) {
    fail(`ownership scan commit ${ownershipEvidence.commit ?? "(missing)"} differs from release commit ${commit}; regenerate with right-release ownership at release commit ${commit}`);
  }
  for (const check of preflight) {
    if (check.status !== "ok") console.error(`[right-release] preflight ${check.name}: ${check.detail}`);
  }
  const pathPrefix = buildPathPrefix({ platform });
  const baseEnv = macosCodesignEnvironment({
    ...heavyCommandEnvironment(process.env),
    ...releaseEnvironment({ root: vaultRoot, cacheRoot: sharedCacheRoot, platform, architecture: cacheIdentity.architecture, app: config.app, cacheKey, kind: "release", appRoot, mode: cacheMode }),
    ...(pathPrefix ? { PATH: `${pathPrefix}${path.delimiter}${process.env.PATH ?? ""}` } : {}),
    RIGHT_RELEASE_REPO_ROOT: layout.repoRoot,
    ...(splitSource ? { RIGHT_RELEASE_SOURCE_ROOT: sourceRoot } : {}),
    RIGHT_RELEASE_APP_ROOT: layout.appRoot,
    RIGHTKIT_MANAGED_ROOT: resolveManagedRoot({ env: process.env }),
    RIGHT_RELEASE_ARTIFACT_DIR: resolveArtifactDir({ app: config.app, version: config.version, managedRoot: resolveManagedRoot({ env: process.env }) }),
  });
  // Under a gate step the gate's RUSTC_WRAPPER, CARGO_TARGET_DIR and CARGO_HOME stand, in every cache mode and for the Swift
  // and iOS plans, and no SCCACHE_* name is set (orthic#36 item 140; gate-step-env.mjs). Outside one the rule is unchanged.
  const env = settleBuildEnvironment(swiftPlan ? swiftPlan.sanitizeEnv(baseEnv) : baseEnv, { hostEnv: process.env, brokerTarget, splitSource, cacheMode, sccacheInstalled: () => (signOnly ? false : commandExists("sccache")), isAbsolute: path.isAbsolute });
  if (signOnly) {
    for (const name of CARGO_NAMES) delete env[name];
    Object.assign(env, tripwireEnvironment(process.env), { RIGHT_RELEASE_CACHE_MODE: "legacy" });
  }
  if (cacheMode === "shared" && env.RIGHT_RELEASE_CACHE_OWNER !== "rightkit-v2") fail("shared cache ownership token was not configured");
  const { decision: heavyDecision, slot: runSlot } = acquireRunHeavySlot({ env: process.env, brokerHost: brokerManagedHost(process.env) });
  heavyDecisionOfRun = heavyDecision;
  if (runSlot) heavySlot = runSlot;
  else if (heavyDecision.skipReason) {
    delete env.RIGHTSUITE_HEAVY_WORK_OWNER;
    console.error(`[right-release] heavy-work slot not held for the run (${heavyDecision.skipReason})`);
  }
  if (cacheMode === "shared") {
    suiteSlot = acquireSuiteBuildSlot({ layout: sharedLayout, pid: process.pid, argv: process.argv, waitMs: Number(process.env.BUILD_GUARD_WAIT_SECS ?? 900) * 1000 });
    cacheLease = acquireCacheLease({ layout: sharedLayout, pid: process.pid, argv: process.argv });
  }
  const preBrokerWaits = summarizePreBrokerWaits({ heavySlot, suiteSlot, heavyOwnerInherited: heavyDecision.inherited, heavySkipped: heavyDecision.skipReason });
  console.error(`[right-release] pre-broker waits: ${preBrokerWaits.summary}`);
  throwIfInterrupted();
  const managedRoot = resolveManagedRoot({ env: process.env });
  const managedArtifactDir = resolveArtifactDir({ app: config.app, version: config.version, managedRoot });
  beginArtifactLease({ app: config.app, version: config.version, managedRoot, keepCreatedAt: Boolean(resumeFrom) });
  env.RIGHTKIT_MANAGED_ROOT = managedRoot;
  env.RIGHT_RELEASE_ARTIFACT_DIR = managedArtifactDir;
  const buildRoot = brokerTarget ? null : path.join(vaultRoot, "build", config.app, config.version, shortCommit, platformDir);
  env.RIGHT_RELEASE_STATE_ROOT = stateRoot;
  mkdirSync(stateRoot, { recursive: true });
  const rightKitSnapshotFile = path.join(stateRoot, SNAPSHOT_FILE);
  const admissionIdentity = { releaseId, commit, platform };
  const sealedManifestPath = path.join(repoRoot, ".right-release", "sealed", releaseId, platformDir, "release-manifest.json");
  const sealedExists = !ignoreSealed && existsSync(sealedManifestPath);
  const rightKitReuse = Boolean(resumeFrom) || sealedExists;
  let boundSnapshot = null;
  let legacySealed = false;
  try {
    if (sealedExists) {
      const sealedManifest = JSON.parse(readFileSync(sealedManifestPath, "utf8"));
      // The sign half reuses only a seal it made itself: one bound to the unsigned files the gate stored.
      if (signOnly) { try { assertReusableSeal(sealedManifest, path.dirname(sealedManifestPath)); } catch (error) { fail(error.message); } }
      legacySealed = assertManifestRegistryEvidence(sealedManifest).legacy;
      boundSnapshot = legacySealed ? null : sealedManifest.rightkitRegistry.snapshot;
    } else if (resumeFrom) {
      boundSnapshot = loadAdmittedSnapshot(stateRoot, { ...admissionIdentity, inPreflight: true });
    }
  } catch (error) {
    fail(`${error instanceof RightKitRegistryError && error.recoverable ? "RECOVERABLE " : ""}${error.message}`);
  }
  let rightKitResolution = null;
  if (!legacySealed) {
    try {
      rightKitResolution = (!rightKitReuse && admitted.registry) || await prepareRightKitResolution({
        root: appRoot,
        extraLocks: rightKitLockInventory({ requiredInputs, cargoLockPaths: pinnedCargoLocks, nativeLayout, config, root: appRoot }),
        versions: JSON.parse(readFileSync(path.join(TOOL_ROOT, "rightkit-versions.json"), "utf8")),
        ownership: JSON.parse(readFileSync(path.join(TOOL_ROOT, "rightkit-ownership.json"), "utf8")),
        releaseVersion: RELEASE_TOOL_VERSION,
        snapshotFile: rightKitSnapshotFile,
        boundSnapshot,
        reuse: rightKitReuse,
        admission: !rightKitReuse,
        write: true,
      });
    } catch (error) {
      if (!(error instanceof RightKitRegistryError)) throw error;
      fail(`${error.recoverable ? "RECOVERABLE " : ""}${error.message}`);
    }
    if (rightKitResolution === admitted.registry) writeSnapshot(rightKitSnapshotFile, rightKitResolution.snapshot);
    for (const line of rightKitResolution.freshness.tasks) console.error(`[right-release] LANE TASK ${line}`);
    for (const line of rightKitResolution.freshness.warnings) console.error(`[right-release] WARNING ${line}`);
    console.error(`[right-release] rightkit-registry: ${rightKitResolution.summary}`);
    if (rightKitReuse) console.error("[right-release] resume reuses the recorded admission snapshot: it is checked for consistency with this release and the current locks only; the registry is not asked again and the record is not authenticated");
    env[SNAPSHOT_ENV] = rightKitSnapshotFile;
  }
  env.RIGHT_RELEASE_VAULT_STATE_ROOT = path.join(vaultRoot, "state");
  env.RIGHT_RELEASE_RELEASE_ID = releaseId;
  const lockPayload = {
    schema: 1,
    releaseId,
    app: config.app,
    version: config.version,
    commit,
    platform,
    cacheKey,
    inputs: inputHashes,
    signingIdentity,
    tools: toolVersions,
    createdAt: new Date().toISOString(),
  };
  const targetLink = nativeLayout?.targetLink;
  // A split never bridges its target (prepare below); a deferred one has no target to name yet.
  const targetBridge = swiftPlan ? swiftPlan.targetBridge : targetDeferred || signOnly ? { run: (operation) => operation() } : createTargetBridge({
    link: targetLink,
    target: managedCargoTarget ?? env.CARGO_TARGET_DIR,
    ownedRoot: path.dirname(managedCargoTarget ?? env.CARGO_TARGET_DIR),
    brokerManaged: Boolean(managedCargoTarget),
  });

  const result = await targetBridge.run(async () => runBuildStateMachine({
    ignoreSealed,
    root: repoRoot,
    app: config.app,
    version: config.version,
    commit,
    platform,
    requiredInputs,
    inputHashes,
    cacheKey,
    ops: {
      preflight: async () => {
        throwIfInterrupted();
        if (cacheMode === "shared") {
          const policy = readCachePolicy(process.env);
          const snapshot = inspectCache({ cacheRoot: sharedCacheRoot });
          const plan = planCachePrune({ snapshot, policy, protectedEntryIds: new Set([sharedLayout.id]) });
          applyCachePrune({ plan, cacheRoot: sharedCacheRoot, dryRun: false });
          const volumes = inspectWriteVolumes({ repoRoot, vaultRoot, cacheRoot: sharedCacheRoot });
          assertWriteVolumeFloors({ volumes, policy, configuredRepoMinimumBytes: Math.max(Number(target.preflight?.minFreeGb ?? 25), 25) * 1024 ** 3 });
        } else assertDiskSpace(repoRoot, target.preflight?.minFreeGb ?? 20);
        assertExecutables([...requiredBuildExecutables({ projectType, packageManager: config.packageManager ?? "pnpm", usesPackageManager: nativeIos ? hasPackageJson : Boolean(config.packageManager) || hasPackageJson, usesCargo: !nativeIos && !isGoBuild && !signOnly }), ...(iosContext?.prepareExecutables ?? []), ...(target.preflight?.executables ?? [])]);
        for (const name of target.preflight?.env ?? []) if (!process.env[name]) fail(`missing required environment variable: ${name}`);
        for (const command of target.preflight?.commands ?? []) runChecked(command.cmd, command.args ?? [], path.resolve(appRoot, command.cwd ?? "."), env);
        if (buildRoot) mkdirSync(buildRoot, { recursive: true });
        mkdirSync(stateRoot, { recursive: true });
        writeJson(path.join(stateRoot, "release-waits.json"), { schema: 1, recordedAt: new Date().toISOString(), ...preBrokerWaits });
        if (buildRoot) writeJson(path.join(buildRoot, "release-inputs.lock.json"), lockPayload);
        writeJson(path.join(stateRoot, "release-inputs.lock.json"), lockPayload);
        if (rightKitResolution) writeAdmissionRecord(stateRoot, { ...admissionIdentity, snapshot: rightKitResolution.snapshot });
        checkpoint(stateRoot, "preflight_complete");
      },
      prepare: async () => {
        throwIfInterrupted();
        const cacheTarget = signOnly ? stateRoot : swiftPlan ? swiftPlan.buildDir : managedCargoTarget ?? env.CARGO_TARGET_DIR;
        if (!targetDeferred) mkdirSync(cacheTarget, { recursive: true });
        if (swiftPlan || signOnly) {  }
        else if (splitSource) {  }
        else if (cacheMode === "shared" || managedCargoTarget) targetBridge.ensure();
        else {
          const linked = ensureLegacyTargetLink({ targetLink, cacheTarget, fs: { existsSync, realpathSync, renameSync, symlinkSync } });
          if (linked.action === "refused") fail(linked.reason);
          if (linked.action === "moved-aside") console.error(`[right-release] hosted CI: moved existing ${targetLink} aside to ${linked.aside}`);
        }
        const needsNodeInstall = nativeIos ? hasPackageJson : resolveProjectType({ appRoot, config, target }) !== "swiftpm" || config.packageManager;
        if (needsNodeInstall && splitSource && startBarrierOf(process.env)) {
          // Started early by the gate: its compile stage installs node_modules while this build is parked, so the worker checks them when released.
          env.RIGHT_RELEASE_NODE_MODULES_OWED = appRoot;
        } else if (needsNodeInstall && splitSource) {
          if (!existsSync(path.join(appRoot, "node_modules"))) fail(`the gate's snapshot at ${appRoot} has no node_modules: the gate installs them before the package stage; nothing is installed here (rightkit#1443)`);
          console.error(`[right-release] node_modules already installed by the gate in the snapshot; no second install (rightkit#1443)`);
        } else if (needsNodeInstall) await runLocalStep(() => runProgress(config.packageManager ?? "pnpm", ["install", "--frozen-lockfile"], appRoot, heavyDecisionOfRun?.localSteps ? { ...env, RIGHTSUITE_HEAVY_WORK_OWNER: "1" } : env, cacheTarget, path.join(stateRoot, "stall-install.log")));
      },
      build: async () => {
        throwIfInterrupted();
        // The worker parks at the same barrier; once it opens, this process takes the compile stage's environment and
        // binds the split's target before the worker's first Cargo call can name it, stopping the worker if it cannot.
        let workerSettled = false;
        const late = splitDeferred ? awaitStartBarrier({ env: process.env, log: () => {}, cancelled: () => workerSettled }).then((answer) => {
          if (!answer.go) return null;
          Object.assign(process.env, answer.env);
          try {
            if (targetDeferred) {
              managedCargoTarget = resolveTargetRoot(cargoToml);
              mkdirSync(managedCargoTarget, { recursive: true });
            }
            artifactPaths = resolveSplitArtifacts();
            const planted = artifactPaths.boundTargets.map((bound) => path.join(appRoot, bound.prefix)).filter((dir) => { try { lstatSync(dir); return true; } catch { return false; } });
            if (planted.length) throw new Error(`RK_SPLIT_TARGET_PATH: ${planted.join(", ")} exists in the snapshot; a split binds its target outside it and nothing may sit there`);
            return null;
          } catch (error) {
            if (requestActiveRunStop) void requestActiveRunStop(error.message);
            return error;
          }
        }) : null;
        // The worker is told where the verified copy of the stored app is by a receipt in the state folder; it has no other way to find an app to sign.
        if (signOnly) env[STORED_APP_ENV] = writeStoredAppReceipt({ stateRoot, commit, selected: storedApp.selected, expected: storedApp.expected, workDir: storedApp.workDir });
        const worker = runProgress(
          process.execPath,
          [WORKER, "--config", configPath, "--platform", platform, "--no-upload", "--resume", ...(buildApp ? ["--build-app"] : []), ...(resumeFrom ? ["--resume-from", resumeFrom] : []), ...(skipChecks ? ["--skip-checks"] : [])],
          appRoot,
          env,
          swiftPlan ? swiftPlan.watchDirs : signOnly ? [stateRoot] : [managedCargoTarget ?? env.CARGO_TARGET_DIR, path.join(appRoot, ".cache")].filter(Boolean),
          path.join(stateRoot, "stall-build.log"),
          { livenessOwnerTimeoutMs: target.package?.livenessOwnerTimeoutMs ?? null },
        );
        const workerFailure = await worker.then(() => null, (error) => error);
        workerSettled = true;
        const lateFailure = late ? await late : null;
        if (lateFailure) fail(lateFailure.message);
        if (workerFailure) throw workerFailure;
        checkpoint(stateRoot, "build_complete");
        if (buildApp) return;
        checkpoint(stateRoot, "signed");
        if (hardeningScanTargets(target).length > 0) checkpoint(stateRoot, "hardened");
      },
      preSeal: async ({ sealedDir }) => {
        if (buildApp || !target.preSeal || platform === "mac") return;
        await runConfiguredReleaseCheck(target.preSeal, {
          root: appRoot,
          env: {
            RIGHT_RELEASE_SEALED_DIR: sealedDir,
            RIGHT_RELEASE_RELEASE_ID: releaseId,
            RIGHT_RELEASE_PLATFORM: platform,
          },
        });
      },
      seal: async ({ sealedDir }) => {
        // The build half seals nothing: the gate stores what it wrote, and the sign half seals what it signs.
        if (buildApp) return;
        if (ignoreSealed && existsSync(sealedDir)) {
          const aside = path.join(repoRoot, ".right-release", "superseded", releaseId, `${platformDir}-${Date.now()}`);
          mkdirSync(path.dirname(aside), { recursive: true });
          renameSync(sealedDir, aside);
        }
        // What the gate stored for this commit, when it can say: the upload gate (github-upload-gate.mjs) asks again and compares. A seal made where the gate has
        // nothing stored yet (inside the gate's own package step) carries none, and its upload is refused for want of it.
        // The sign half binds the seal to the very reply it took the app from: producer.files are the stored unsigned files, with the gate's own SHA-256.
        const gateAdmission = signOnly
          ? gateAdmissionRecord({ commit, stored: storedApp.stored, to: "compile", allowEmptyOutputs: true })
          : gateAdmissionRecord({ commit, stored: readGateStored({ commit, repo: repoRoot }) });
        if (signOnly && gateAdmission?.binding !== "producer") fail("the stored unsigned app produced no producer admission record; nothing was sealed");
        sealRelease({ gateAdmission, repoRoot, configRoot: appRoot, managedCargoTarget, artifactPaths, androidTarget, iosSpec, nativeLayout, sealedDir, releaseId, config, target, platform, commit, inputHashes, toolVersions, cacheKey, signingIdentity, ownershipEvidence, managedRoot, stateRoot, rightkitRegistryFields: rightKitResolution ? registryManifestFields(rightKitResolution.snapshot, RELEASE_TOOL_VERSION) : undefined, splitSealSource: splitSource ? { commit: releaseSource.commit, tree: releaseSource.tree, snapshotAppRoot: appRoot, checkoutAppRoot: releaseSource.checkoutAppRoot } : null });
        verifySealedRelease(sealedDir, { allowTestSeal: true });
        if (cacheMode === "shared") markCacheEntrySuccessful({ layout: sharedLayout });
        checkpoint(stateRoot, "sealed");
      },
    },
  }));
  if (cacheMode === "shared") {
    const snapshot = inspectCache({ cacheRoot: sharedCacheRoot });
    const plan = planCachePrune({ snapshot, policy: readCachePolicy(process.env), protectedEntryIds: new Set([sharedLayout.id]) });
    applyCachePrune({ plan, cacheRoot: sharedCacheRoot, dryRun: false });
  }
  if (buildApp) {
    console.log(`right-release build-app: ${result.releaseId} wrote the unsigned ${platform} app to $GATE_TARGET_DIR/app; the gate stores it`);
  } else {
    console.log(`right-release ${signOnly ? "package" : "build"}: ${result.resumed ? "resumed" : "sealed"} ${result.releaseId}`);
    console.log(`sealed: ${result.sealedDir}`);
  }
} finally {
  cacheLease?.release();
  suiteSlot?.release();
  heavySlot?.release();
  lock?.release();
}

// The config is the app's own code. A mac or win run that is not the build half imports it with the compiler tripwire armed, so its
// top-level code cannot compile before this run knows which half it is. enterHalf keeps the tripwire for the sign half and disarms it
// for a target the two halves do not handle.
async function loadReleaseConfig(commit) {
  if (!buildApp && SPLIT_PLATFORMS.includes(platform)) runTripwire.beforeDecision();
  return importReleaseConfig(configPath, { query: `commit=${commit}` });
}

async function registryAdmissionOnly() {
  const commit = releaseSource.commit;
  let config;
  try { config = await loadReleaseConfig(commit); }
  catch (error) { console.error(`right-release build: release config could not be loaded (${configPath}): ${error instanceof Error ? error.message : String(error)}`); process.exit(1); }
  let secretEnv = [];
  try {
    const early = await runAdmission({ root: appRoot, repoRoot: sourceRoot, releaseSource, configPath, config: config ?? {}, platform, commit, tiers: ["host"], rows: HOST_ROWS.filter((row) => row.id === "host-secret-env") });
    secretEnv = early.findings.filter((finding) => finding.row === "host-secret-env");
  } catch { secretEnv = []; }
  if (secretEnv.length) {
    for (const finding of secretEnv) console.error(`right-release build: host-secret-env: ${finding.detail}`);
    console.error(`right-release build: admission found ${secretEnv.length} blocking problem(s); nothing was started`);
    process.exit(1);
  }
  let extraLocks;
  try {
    const inputs = resolveReleaseBuildInputs({ repoRoot: sourceRoot, appRoot, configPath, config, target: config.targets?.[platform] });
    extraLocks = rightKitLockInventory({ requiredInputs: inputs.requiredInputs, cargoLockPaths: inputs.cargoLockPaths, nativeLayout: inputs.nativeLayout, config, root: appRoot });
  } catch { extraLocks = rightKitLockInventory({ config, root: appRoot }); }
  let resolution;
  try {
    resolution = await prepareRightKitResolution({
      root: appRoot, extraLocks,
      versions: JSON.parse(readFileSync(path.join(TOOL_ROOT, "rightkit-versions.json"), "utf8")),
      ownership: JSON.parse(readFileSync(path.join(TOOL_ROOT, "rightkit-ownership.json"), "utf8")),
      releaseVersion: RELEASE_TOOL_VERSION, admission: true, cacheDir: "",
    });
  } catch (error) {
    if (!(error instanceof RightKitRegistryError)) throw error;
    console.error(`right-release build: rightkit-registry: ${error.message}`);
    console.error("right-release build: registry admission found a blocking problem; nothing was started");
    process.exit(1);
  }
  for (const line of resolution.freshness.warnings) console.error(`[right-release] WARNING ${line}`);
  writeFileSync(path.resolve(registryAdmissionOut), `${JSON.stringify({ schema: DOOR_REGISTRY_ADMISSION_SCHEMA, commit, platform, observedAt: new Date().toISOString(), snapshot: resolution.snapshot })}\n`);
  console.log(`right-release build: rightkit-registry: ${resolution.summary}; admitted before any compile for this door run`);
  process.exit(0);
}

function doorRegistryAdmission(commit) {
  const file = process.env.RK_DOOR_REGISTRY_ADMISSION;
  if (!file) return null;
  try {
    const record = JSON.parse(readFileSync(file, "utf8"));
    return record?.schema === DOOR_REGISTRY_ADMISSION_SCHEMA && record.commit === commit && record.platform === platform && record.snapshot ? record : null;
  } catch { return null; }
}

async function admit() {
  let commit;
  let config;
  try {
    commit = releaseSource.commit;
    const dirtyConfig = sourceProblems({ include: [relativeConfig], required: [relativeConfig] }, commit);
    if (dirtyConfig.length > 0) fail(`dirty release config cannot be executed:\n${dirtyConfig.map((file) => `- ${file}`).join("\n")}`);
    try { config = await loadReleaseConfig(commit); } catch (error) { fail(`release config could not be loaded (${configPath}): ${error instanceof Error ? error.message : String(error)}`); }
  } catch (error) {
    if (error?.reported) process.exit(1);
    throw error;
  }
  try { enterHalf(config); } catch (error) {
    if (error?.reported) process.exit(1);
    throw error;
  }
  const platformName = platformDirOf(platform);
  const sealed = !ignoreSealed && config?.app && config?.version
    && existsSync(path.join(repoRoot, ".right-release", "sealed", `${config.app}-${config.version}-${commit.slice(0, 8)}`, platformName, "release-manifest.json"));
  const reuse = Boolean(resumeFrom) || Boolean(sealed);
  const result = await runAdmission({
    root: appRoot, repoRoot: sourceRoot, releaseSource, configPath, config: config ?? {}, platform, commit, skipChecks,
    tiers: reuse ? ["files", "host"] : ["files", "host", "network"],
    registry: async (ctx) => {
      const inputs = ctx.buildInputs();
      if (!inputs.ok) return undefined;
      const common = {
        root: appRoot,
        extraLocks: rightKitLockInventory({ requiredInputs: inputs.value.requiredInputs, cargoLockPaths: inputs.value.cargoLockPaths, nativeLayout: inputs.value.nativeLayout, config, root: appRoot }),
        versions: JSON.parse(readFileSync(path.join(TOOL_ROOT, "rightkit-versions.json"), "utf8")),
        ownership: JSON.parse(readFileSync(path.join(TOOL_ROOT, "rightkit-ownership.json"), "utf8")),
        releaseVersion: RELEASE_TOOL_VERSION,
      };
      const doorBound = doorRegistryAdmission(commit);
      if (doorBound) {
        try {
          const bound = await prepareRightKitResolution({ ...common, boundSnapshot: doorBound.snapshot, reuse: true });
          console.error(`right-release build: rightkit-registry: the verdict this door run took before its compile (${doorBound.observedAt}) covers this build; the registries are not asked again`);
          return bound;
        } catch (error) {
          if (!(error instanceof RightKitRegistryError)) throw error;
          console.error(`right-release build: rightkit-registry: the verdict taken before the compile does not cover this build's locks (${String(error.message).split("\n")[0]}); asking the registries now`);
        }
      }
      return prepareRightKitResolution({
        ...common,
        admission: true,
        ...(dryRun ? { cacheDir: "" } : {}),
      });
    },
  });
  for (const finding of result.findings) console.error(`right-release build: ${finding.row}: ${finding.detail}`);
  for (const line of formatNotRun(result)) console.error(`right-release build: ${line}`);
  if (result.findings.length > 0) {
    console.error(`right-release build: admission found ${result.findings.length} blocking problem(s); nothing was started`);
    process.exit(1);
  }
  return { config, commit, result, registry: result.out.registry ?? null };
}

// Decide which half this run is, before anything else starts a program. The sign half refuses to run inside a gate step, drops every
// Cargo name from its environment and keeps the compiler tripwire armed (compiler-tripwire.mjs) for itself and everything it starts.
function notGateBuilt(target) { return `right-release package signs the ${target} app the gate built and stored; it builds nothing. This config has no ${target} target the gate can build: give it a Tauri recipe (targets.${target}.${target === "win" ? "winPackage" : "macPackage"}) or declare an assembled app (assembly.${target} with targets.${target}.prePackage). A release is no longer admitted on its commit alone`; }
function enterHalf(loaded) {
  if (buildApp) {
    if (!isSplitTarget(platform, loaded)) fail(`right-release build-app builds a mac or win target the standard knows: a Tauri recipe (targets.${platform}.${platform === "win" ? "winPackage" : "macPackage"}) or an assembled app (assembly.${platform} with targets.${platform}.prePackage). This config has neither for ${platform}`);
    if (resumeFrom) fail(RESUME_REFUSED);
    process.env.RK_ADMISSION_STAGE = "build";
    return;
  }
  if (!isSplitTarget(platform, loaded)) {
    // A mac or win release is signed only from the app the gate stored. A target the gate cannot build that way has no other route.
    if (SPLIT_PLATFORMS.includes(platform)) fail(notGateBuilt(platform));
    runTripwire.drop();
    return;
  }
  // A resumed run would skip the restore and sign whatever sits in the checkout: the sign half always starts from the stored app.
  if (resumeFrom) fail(RESUME_REFUSED);
  try { assertPackageOutsideGate(process.env); } catch (error) { fail(error.message); }
  signOnly = true;
  process.env.RK_ADMISSION_STAGE = "sign";
  process.env.RIGHT_RELEASE_CACHE_MODE = "legacy";
  // The sign half carries no Cargo setting of its caller, and the tripwire is armed on what is left.
  runTripwire.keep(() => { for (const name of CARGO_NAMES) delete process.env[name]; });
}

function hashInputs(files) {
  const hashes = {};
  for (const file of files) {
    const key = path.relative(path.dirname(path.dirname(file)), file);
    if (Object.hasOwn(hashes, key)) fail(`release inputs share the hash key ${key}; rename one so every input is sealed`);
    hashes[key] = hashFile(file);
  }
  return hashes;
}

function hashFile(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

function hashFileText(text) {
  return createHash("sha256").update(text).digest("hex");
}

function sqlCipherFeatures(text) {
  return [...text.matchAll(/features\s*=\s*\[([^\]]+)\]/g)]
    .flatMap((match) => match[1].match(/"([^"]+)"/g) ?? [])
    .map((value) => value.slice(1, -1))
    .filter((value) => /sqlcipher|openssl/i.test(value));
}

function sealRelease({ gateAdmission = null, repoRoot = null, configRoot, managedCargoTarget, artifactPaths = null, androidTarget, iosSpec, nativeLayout, sealedDir, releaseId, config, target, platform, commit, inputHashes, toolVersions, cacheKey, signingIdentity, ownershipEvidence, managedRoot, stateRoot, rightkitRegistryFields, splitSealSource = null }) {
  const targetPrefix = "src-tauri/target/";
  const effectiveTargetPrefix = nativeLayout?.targetPrefix ?? targetPrefix;
  const resolveArtifactPath = artifactPaths?.mode === "split" ? (file) => {
    try { return resolveSplitArtifactPath(file, artifactPaths); } catch (error) { if (error instanceof ArtifactPathError) fail(error.message); throw error; }
  } : (file) => {
    const normalized = file.replaceAll(path.win32.sep, "/");
    if (managedCargoTarget && normalized.startsWith(targetPrefix)) {
      return path.join(managedCargoTarget, normalized.slice(targetPrefix.length));
    }
    if (managedCargoTarget && effectiveTargetPrefix !== targetPrefix && normalized.startsWith(effectiveTargetPrefix)) {
      return path.join(managedCargoTarget, normalized.slice(effectiveTargetPrefix.length));
    }
    const local = path.resolve(configRoot, file);
    if (existsSync(local)) return local;
    const managed = resolveArtifactDir({ app: config.app, version: config.version, managedRoot });
    let since = null;
    try { since = readArtifactMarker(markerPath({ app: config.app, version: config.version, managedRoot })).createdAt; } catch { since = null; }
    let managedCandidate = null;
    try { managedCandidate = managedArtifactCandidate({ managedDir: managed, file, since }); } catch (error) { fail(error.message); }
    if (managedCandidate) return managedCandidate;
    return local;
  };
  const sources = new Map();
  const addSource = (source, role) => {
    const current = sources.get(source) ?? new Set();
    current.add(role);
    sources.set(source, current);
  };
  for (const artifact of [...(target.installer?.artifacts ?? []), ...(target.updater?.artifacts ?? [])]) {
    if (typeof artifact?.file !== "string" || !artifact.file) fail("installer and updater artifacts must each declare a file");
  }
  for (const artifact of target.updater?.artifacts ?? []) {
    if (target.updater?.kind !== "appinstaller" && (typeof artifact.signature !== "string" || !artifact.signature)) fail(`updater artifact ${artifact.file} must declare the signature file sign-updater writes next to it`);
    if (artifact.key === undefined && config.distribution?.provider !== "github-releases") fail(`updater artifact ${artifact.file} must declare the R2 route key (key); only github-releases names the route from the file`);
  }
  for (const artifact of target.installer?.artifacts ?? []) addSource(resolveArtifactPath(artifact.file), "installer");
  for (const artifact of target.updater?.artifacts ?? []) {
    addSource(resolveArtifactPath(artifact.file), "updater");
    if (target.updater?.kind !== "appinstaller") addSource(resolveArtifactPath(artifact.signature), "updater-signature");
  }
  const aabSource = platform === "android" ? resolveArtifactPath(androidTarget.aab.file) : null;
  const ipaSource = platform === "ios" ? resolveArtifactPath(iosSpec.ipa) : null;
  for (const artifact of target.artifacts ?? []) {
    const file = typeof artifact === "string" ? artifact : artifact?.file;
    if (typeof file !== "string" || !file) fail("target.artifacts entries must be paths or { file }");
    const source = resolveArtifactPath(file);
    addSource(source, source === aabSource ? "aab" : source === ipaSource ? "ipa" : "portable");
  }
  if (sources.size === 0) fail(`nothing to seal: declare installer.artifacts, updater.artifacts or artifacts for the ${platform} target`);
  for (const file of sources.keys()) if (!existsSync(file)) fail(`cannot seal missing artifact: ${file}`);
  const updaterPublicKey = config.distribution?.updaterPublicKey ?? config.distribution?.updaterPubkey ?? target?.updater?.pubkey ?? target?.updater?.publicKey;
  if ((target.updater?.artifacts?.length ?? 0) > 0 && target.updater?.kind !== "appinstaller") {
    if (!isSuiteUpdaterApp(config.app) && (typeof updaterPublicKey !== "string" || !updaterPublicKey.trim())) fail("updater public key is required to verify updater artifacts before sealing");
    let trust;
    try { trust = resolveUpdaterTrust({ app: config.app, configuredPublicKey: updaterPublicKey, configuredKeyId: config.distribution?.updaterKeyId }); }
    catch (error) { fail(`updater trust rejected at seal: ${error.message}`); }
    for (const artifact of target.updater?.artifacts ?? []) {
      const source = resolveArtifactPath(artifact.file);
      const signature = readFileSync(resolveArtifactPath(artifact.signature), "utf8").trim();
      if (!signature) fail(`updater signature is empty, refusing to seal: ${artifact.signature}`);
      const label = `signature of ${path.basename(artifact.file)}`;
      try {
        assertUpdaterKeyId(signature, trust.keyId, label, { app: config.app });
        assertUpdaterSignature(readFileSync(source), signature, trust.publicKey, label);
      } catch (error) { fail(`updater signature rejected at seal: ${error.message}`); }
    }
  }
  let androidReceipt = null;
  if (platform === "android") {
    if (!sources.has(aabSource)) fail("android seal requires targets.android.artifacts to list aab.file");
    const [receiptPath] = signingIdentity.receiptInputs;
    if (!existsSync(receiptPath)) fail(`no signing receipts found to seal; expected at least ${receiptPath}`);
    try { androidReceipt = verifyAndroidReceipt(receiptPath, aabSource); } catch (error) { fail(`android AAB receipt rejected: ${error.message}`); }
    if (androidReceipt.signer?.certSha256 !== signingIdentity.uploadCertSha256) fail("android AAB receipt signer certificate is not the pinned upload certificate");
  }
  let iosReceipt = null;
  if (platform === "ios") {
    if (!sources.has(ipaSource)) fail("ios seal requires targets.ios.artifacts to list iosPackage.ipa");
    const [receiptPath] = signingIdentity.receiptInputs;
    if (!existsSync(receiptPath)) fail(`no signing receipts found to seal; expected at least ${receiptPath}`);
    try { iosReceipt = verifyIosReceipt(receiptPath, ipaSource); } catch (error) { fail(`ios IPA receipt rejected: ${error.message}`); }
    if (iosReceipt.teamId !== signingIdentity.teamId || iosReceipt.bundleId !== signingIdentity.bundleId) fail("ios IPA receipt team or bundle id is not the one pinned by the release config");
    if (iosReceipt.sourceCommit !== commit) fail(`ios IPA receipt was built from ${String(iosReceipt.sourceCommit)}, not the release commit ${commit}`);
  }
  let mediaSidecars = null;
  if (target.mediaSidecar !== undefined) {
    const receiptPath = path.resolve(stateRoot, MEDIA_SIDECAR_RECEIPT_NAME);
    if (!existsSync(receiptPath)) fail(`mediaSidecar is configured but its receipt is missing: ${receiptPath}`);
    try {
      const sidecarConfig = validateMediaSidecarConfig(target.mediaSidecar, { platform });
      const receipt = validateMediaSidecarReceipt(JSON.parse(readFileSync(receiptPath, "utf8")), { os: sidecarConfig.os, variant: sidecarConfig.variant, tools: sidecarConfig.tools });
      if (receipt.arch !== sidecarConfig.arch) throw new Error(`receipt arch ${receipt.arch} differs from the configured ${sidecarConfig.arch}`);
      if (platform === "win") {
        const rawReceipt = JSON.parse(readFileSync(signingIdentity.receiptInputs[0], "utf8"));
        const problems = windowsSidecarSigningProblems(rawReceipt, receipt);
        if (problems.length) throw new Error(problems.join("; "));
      }
      mediaSidecars = { ...receipt, receiptSha256: hashFile(receiptPath) };
    } catch (error) { fail(`media sidecar receipt rejected: ${error.message}`); }
  }
  const temp = `${sealedDir}.tmp-${process.pid}`;
  if (existsSync(temp)) rmSync(temp, { recursive: true, force: true });
  mkdirSync(temp, { recursive: true });
  const files = [];
  const artifactInputs = [];
  const sourceNames = new Map();
  for (const [source, roles] of sources) {
    let name = path.basename(source);
    if ([...sourceNames.values()].includes(name) && sourceNames.get(source) !== name) name = `${[...roles].join("-")}-${name}`;
    sourceNames.set(source, name);
    copyFileSync(source, path.join(temp, name));
    files.push(androidReceipt && source === aabSource && name === androidReceipt.file.name
      ? androidSealEntry(androidReceipt)
      : iosReceipt && source === ipaSource && name === iosReceipt.file.name
      ? iosSealEntry(iosReceipt)
      : { role: [...roles].sort().join("+"), name, sha256: hashFile(source), sizeBytes: statSync(source).size });
    artifactInputs.push({ source, name });
  }
  const routes = { patch: [], update: [] };
  for (const artifact of target.installer?.artifacts ?? []) {
    const source = resolveArtifactPath(artifact.file);
    routes.patch.push({ role: "installer", name: sourceNames.get(source), bucket: "public", key: artifact.key });
  }
  for (const artifact of target.updater?.artifacts ?? []) {
    const source = resolveArtifactPath(artifact.file);
    const signatureSource = target.updater?.kind === "appinstaller" ? null : resolveArtifactPath(artifact.signature);
    const githubUpdater = config.distribution?.provider === "github-releases";
    const routeKey = artifact.key ?? (githubUpdater ? path.basename(artifact.file) : undefined);
    const patchKey = artifact.patchKey ?? routeKey.replace("/updates/", "/installers/");
    routes.patch.push({ role: "updater", name: sourceNames.get(source), signature: signatureSource ? sourceNames.get(signatureSource) : undefined, bucket: "public", key: patchKey, platform: artifact.platform });
    routes.update.push({ role: "updater", name: sourceNames.get(source), signature: signatureSource ? sourceNames.get(signatureSource) : undefined, bucket: "private", key: routeKey, platform: artifact.platform });
  }
  const hardeningTargets = hardeningScanTargets(target);
  const hardeningScanned = hardeningTargets.length > 0;
  writeJson(path.join(temp, "hardening.json"), { schema: 1, status: hardeningScanned ? "passed" : "skipped", passed: hardeningScanned, checkedAt: new Date().toISOString(), targets: hardeningTargets.length, files: hardeningScanned ? files.map((file) => file.sha256) : [] });
  const signing = signingIdentity ? { ...signingIdentity, receipts: (() => {
    const present = signingIdentity.receiptInputs.filter((file) => existsSync(file));
    if (present.length === 0) fail(`no signing receipts found to seal; expected at least ${signingIdentity.receiptInputs[0]}`);
    if (platform === "mac") {
      if (present.length !== signingIdentity.receiptInputs.length) fail("missing current-build macOS signing or notarization receipt");
      validateNotarizationReceipt({ receiptPath: signingIdentity.receiptInputs[1], archive: resolveArtifactPath(target.notarize.file) });
    }
    const recorded = (file) => {
      if (!splitSealSource) return file;
      const rel = (base) => path.relative(base, file).replaceAll("\\", "/");
      if (!rel(splitSealSource.snapshotAppRoot).startsWith("../") && rel(splitSealSource.snapshotAppRoot) !== "..") fail(`signing receipt ${file} is inside the snapshot, which the next sync replaces; write it under the state root (${stateRoot}) so the seal can name it`);
      return rel(splitSealSource.checkoutAppRoot);
    };
    return present.map((file) => ({ file: recorded(file), sha256: hashFile(file) }));
  })() } : null;
  if (!gateAdmission && signing?.receipts?.length > 0 && repoRoot && !underGateStep(process.env)) {
    const compiled = readGateStored({ commit, to: "compile", requireOutputs: false, repo: repoRoot });
    gateAdmission = gateAdmissionRecord({ commit, stored: compiled, to: "compile", allowEmptyOutputs: true });
  }
  const producerFiles = producerFilesOf(gateAdmission) ?? (signing?.receipts?.length > 0 ? [] : null);
  const manifest = {
    schema: 1,
    releaseId,
    app: config.app,
    version: config.version,
    commit,
    ...(splitSealSource ? { tree: splitSealSource.tree, source: "snapshot" } : {}),
    ...(artifactPaths?.mode === "split" ? { boundTargets: boundTargetsEvidence(artifactPaths) } : {}),
    ownershipEvidence,
    ...rightkitRegistryFields,
    devtools: devtoolsEvidence(resolveDevtoolsAllowance({ config, root: configRoot })),
    platform,
    ...(typeof config.distribution?.provider === "string" ? { distribution: { provider: config.distribution.provider } } : {}),
    ...(mediaSidecars ? { mediaSidecars } : {}),
    cacheKey,
    signing,
    files,
    final: { files },
    ...(producerFiles !== null ? { producer: { files: producerFiles } } : {}),
    routes,
    inputs: inputHashes,
    ...(gateAdmission ? { gateAdmission } : {}),
    tools: toolVersions,
    checkpoints: ["preflight_complete", "build_complete", "signed", ...(hardeningScanned ? ["hardened"] : []), "sealed"],
    sealedAt: new Date().toISOString(),
  };
  writeJson(path.join(temp, "release-manifest.json"), manifest);
  if (existsSync(sealedDir)) fail(`sealed directory already exists: ${sealedDir}`);
  mkdirSync(path.dirname(sealedDir), { recursive: true });
  renameSync(temp, sealedDir);
  for (const item of files) {
    const file = path.join(sealedDir, item.name);
    try { chmodSync(file, 0o444); } catch {  }
  }
  materializeArtifacts({ app: config.app, version: config.version, managedRoot, files: artifactInputs });
  completeArtifactLease({ app: config.app, version: config.version, managedRoot });
  const retention = retainArtifacts({ app: config.app, managedRoot });
  if (retention.state === "unknown") console.error(`[right-release] artifact retention skipped: ${retention.reason}`);
  else if (retention.removed.length) console.log(`[right-release] artifact retention removed ${retention.removed.join(", ")}`);
}

function hardeningScanTargets(target) {
  return target?.hardening ?? target?.artifacts ?? [];
}

function collectToolVersions(packageManager, probeDir = process.cwd(), projectType) {
  if (projectType === "go") return {
    node: process.version, packageManager: `${packageManager} ${commandOutput(packageManager, ["--version"])}`,
    go: commandOutputAt("go", ["version"], probeDir),
    cargo: null, rustc: null, rustHost: null, sccache: null,
  };
  const rustcVerbose = commandOutputAt("rustc", ["-vV"], probeDir);
  return {
    node: process.version,
    packageManager: `${packageManager} ${commandOutput(packageManager, ["--version"])}`,
    cargo: commandOutputAt("cargo", ["--version"], probeDir),
    rustc: rustcVerbose,
    rustHost: rustcVerbose.match(/^host:\s*(.+)$/m)?.[1] ?? "unknown",
    sccache: commandExists("sccache") ? commandOutput("sccache", ["--version"]) : null,
  };
}

function runLocalStep(run) {
  const outer = heavySlot;
  return withLocalHeavySlot(heavyDecisionOfRun, run, { onSlot: (slot) => { heavySlot = slot ?? outer; } });
}

async function runProgress(cmd, runArgs, cwd, env, watchDir, diagnosticPath = null, { livenessOwnerTimeoutMs = null } = {}) {
  const { inactivityMs, absoluteMs } = releaseProgressLimits(env, { livenessOwnerTimeoutMs });
  const tickMs = Math.min(30_000, Math.max(250, Math.floor(inactivityMs / 4)));
  const clock = progressClock({ inactivityMs, absoluteMs, tickMs });
  const watchDirs = Array.isArray(watchDir) ? watchDir : [watchDir];
  let lastMtime = Math.max(...watchDirs.map(newestMtime));
  const started = Date.now();
  await new Promise((resolve, reject) => {
    let settled = false;
    let stopping = false;
    let managedRequestId = null;
    const settleResolve = () => { if (!settled) { settled = true; resolve(); } };
    const settleReject = (error) => { if (!settled) { settled = true; reject(error); } };
    const useShell = process.platform === "win32" && !/\.(?:exe|com)$/i.test(cmd);
    child = recordLockChild(spawn(cmd, runArgs, { cwd, env, stdio: ["inherit", "pipe", "pipe"], windowsHide: true, shell: useShell, detached: process.platform !== "win32" }), { env });
    try {
      if (child.pid && heavySlot) heavySlot.trackChild(child.pid, cmd);
    } catch (error) {
      child.once("error", () => {});
      if (child.pid) killTree(child.pid);
      child = null;
      reject(error);
      return;
    }
    const closeWatchers = watchProgress(watchDirs, () => { clock.progress(Date.now()); });
    let tail = "";
    for (const [stream, output] of [[child.stdout, process.stdout], [child.stderr, process.stderr]]) {
      stream.on("data", (chunk) => {
        clock.output(chunk, Date.now());
        tail = `${tail}${chunk}`.slice(-64 * 1024);
        if (!managedRequestId) managedRequestId = firstManagedRequestId(tail);
        output.write(chunk);
      });
    }
    let lastCpu = processGroupCpuSeconds(child.pid);
    const monitor = setInterval(() => {
      const mtime = Math.max(...watchDirs.map(newestMtime));
      if (mtime > lastMtime) { lastMtime = mtime; clock.progress(Date.now()); }
      const cpu = processGroupCpuSeconds(child.pid);
      if (cpu !== null && lastCpu !== null && cpu > lastCpu) clock.progress(Date.now());
      if (cpu !== null) lastCpu = cpu;
      const stalled = clock.tick(Date.now());
      if (stalled) void stop(stalled, cpu);
    }, tickMs);
    const cleanup = () => {
      clearInterval(monitor);
      closeWatchers();
      if (requestActiveRunStop === stop) requestActiveRunStop = null;
    };
    const stop = async (reason, cpu = null) => {
      if (stopping || settled) return;
      stopping = true;
      cleanup();
      let cancellation = { status: "NO_MANAGED_REQUEST" };
      try {
        cancellation = await cancelAndReapManagedRequest(managedRequestId, { cwd, env });
      } catch (error) {
        cancellation = { status: "CANCEL_REAP_FAILED", error: error.message };
      }
      if (diagnosticPath) {
        try {
          mkdirSync(path.dirname(diagnosticPath), { recursive: true });
          writeFileSync(diagnosticPath, [
            `reason: ${reason}`,
            `command: ${cmd} ${runArgs.join(" ")}`,
            `cwd: ${cwd}`,
            `watched: ${watchDirs.join(path.delimiter)}`,
            `elapsedMs: ${Date.now() - started}`,
            `cpuSeconds: ${cpu ?? "unavailable"}`,
            `managedRequestId: ${managedRequestId ?? "none"}`,
            `managedCancellation: ${JSON.stringify(cancellation)}`,
            `killedAt: ${new Date().toISOString()}`,
            "",
            "--- last output ---",
            tail || "(the step produced no output at all)",
            "",
          ].join("\n"));
          console.error(`right-release: stall diagnostic written to ${diagnosticPath}`);
        } catch {  }
      }
      if (child?.pid) killTree(child.pid);
      child = null;
      settleReject(new Error(`release step stalled: ${reason}`));
    };
    requestActiveRunStop = stop;
    child.once("error", (error) => { cleanup(); child = null; if (!stopping) settleReject(error); });
    child.once("exit", (code) => { cleanup(); child = null; if (!stopping) code === 0 ? settleResolve() : settleReject(new Error(`${cmd} exited ${code}`)); });
  });
}

function newestMtime(dir) {
  if (!existsSync(dir)) return 0;
  try { return statSync(dir).mtimeMs; } catch { return 0; }
}

function checkpoint(stateRoot, name) {
  const file = path.join(stateRoot, "checkpoints.json");
  const state = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : { schema: 1, completed: [] };
  if (!state.completed.includes(name)) state.completed.push(name);
  state.updatedAt = new Date().toISOString();
  writeJson(file, state);
}

function acquireLock(file) {
  if (existsSync(file)) {
    try {
      const existing = JSON.parse(readFileSync(file, "utf8"));
      if (!processAlive(existing.pid)) unlinkSync(file);
    } catch {
      unlinkSync(file);
    }
  }
  try {
    const fd = openSync(file, "wx");
    writeFileSync(fd, `${JSON.stringify({ pid: process.pid, startedAt: new Date().toISOString(), argv: process.argv })}\n`);
    closeSync(fd);
    return { release: () => { try { unlinkSync(file); } catch {  } } };
  } catch (error) {
    if (error.code === "EEXIST") fail(`another ${platform} release is active: ${file}`);
    throw error;
  }
}

function processAlive(pid) {
  if (!Number.isInteger(Number(pid)) || Number(pid) <= 0) return false;
  try { process.kill(Number(pid), 0); return true; } catch { return false; }
}

function assertDiskSpace(dir, minimumGb) {
  const stats = statfsSync(dir);
  const freeGb = Number(stats.bavail * stats.bsize) / 1024 ** 3;
  if (freeGb < minimumGb) fail(`insufficient disk space: ${freeGb.toFixed(1)} GiB free, ${minimumGb} GiB required`);
}

function assertExecutables(names) {
  for (const name of names) if (!commandExists(name)) fail(`required executable not found: ${name}`);
}

function commandExists(name) {
  const probe = process.platform === "win32" ? spawnSync("where.exe", [name], { stdio: "ignore", windowsHide: true }) : spawnSync("sh", ["-lc", `command -v '${name.replaceAll("'", "")}'`], { stdio: "ignore" });
  return probe.status === 0;
}

function assertSccacheVersion(version) {
  const match = String(version ?? "").match(/sccache\s+(\d+)\.(\d+)\.(\d+)/i);
  if (!match || Number(match[1]) === 0 && Number(match[2]) < 15) fail(sccacheRefusal(match ? match.slice(1).join(".") : null));
}

function commandOutput(cmd, runArgs) {
  try {
    return commandOutputPortable(cmd, runArgs);
  } catch (error) {
    fail(`required command failed: ${error.message}`);
  }
}

function git(cwd, runArgs, { trim = true } = {}) {
  return commandOutputAt("git", runArgs, cwd, { trim });
}

function commandOutputAt(cmd, runArgs, cwd, { trim = true } = {}) {
  const result = spawnSync(cmd, runArgs, { cwd, encoding: "utf8", windowsHide: true });
  if (result.status !== 0) fail(`${cmd} ${runArgs.join(" ")} failed: ${(result.stderr ?? "").trim()}`);
  return trim ? result.stdout.trim() : result.stdout;
}

function runChecked(cmd, runArgs, cwd, env = process.env) {
  const result = spawnSync(cmd, runArgs, { cwd, env, stdio: "inherit", windowsHide: true, shell: false });
  if (result.status !== 0) fail(`${cmd} exited ${result.status}`);
}

function runConfiguredReleaseCheck(command, { root, env }) {
  if (!command) return;
  if (typeof command.cmd !== "string" || !command.cmd.trim()) {
    fail("release preSeal check must declare a command");
  }
  const args = Array.isArray(command.args) ? command.args.map(String) : [];
  const cwd = path.resolve(root, command.cwd ?? ".");
  const result = spawnSync(command.cmd, args, {
    cwd,
    env: { ...process.env, ...env },
    stdio: "inherit",
    windowsHide: true,
    shell: false,
  });
  if (result.status !== 0) fail(`release preSeal check failed: ${command.cmd} ${args.join(" ")}`);
}

function killTree(pid) {
  terminateProcessTree(pid);
}

function writeJson(file, value) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

function usage(code) {
  console.log("usage: right-release build --platform win|mac|android|ios [--config right-release.config.json] [--dry-run]");
  process.exit(code);
}

function fail(message) {
  console.error(`right-release build: ${message}`);
  throw Object.assign(new Error(message), { reported: true });
}

function throwIfInterrupted() { if (interrupted) throw interrupted; }
