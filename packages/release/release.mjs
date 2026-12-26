#!/usr/bin/env node
import { expandPackageRecipeTarget, macPackageTriple } from "./package-recipe-targets.mjs";
import { packageHookBinaries, writePackageHookSignedReceipt } from "./package-hook-signed.mjs";
import { assertWindowsRunSigned, hasValidAuthenticode, uninstallerSigningEnv, verifyWindowsFiles } from "./sign-windows.mjs";
import { WIN_PACKAGE_DEFAULT_TRIPLE, winPackageUpdaterDisabled } from "./win-package-recipe.mjs";
import { access, readFile, readdir } from "node:fs/promises";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { buildLaunch, createNativeRunner } from "./build-launch.mjs";
import { NATIVE_SIGNING_FILE_ENV, nativeToolOf } from "./native-adapters.mjs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawn, spawnSync } from "./background-process.mjs";
import { validateRightKitCargoContract } from "./cargo-contract.mjs";
import { assertCargoProfileContract } from "./cargo-profile-contract.mjs";
import { assertQaAdoption, assertQaBackdoorContract } from "./qa-contract.mjs";
import { assertLegalReleaseContract } from "./legal-contract.mjs";
import { assertSecurityPolicy } from "./security-policy.mjs";
import { refreshRuntimeManifests, refreshSignedAppManifests, validateRuntimeManifestPaths } from "./runtime-manifest-refresh.mjs";
import { assertStageReceiptGuard, validateStageReceiptConfig } from "./stage-receipt.mjs";
import { assertPluginMatchesApp } from "./plugin-delivery.mjs";
import { DECLARED_UNRELATED_POLICY, declaredUnrelatedRefusal, isGateHomePruneJob, releaseArtifactPaths } from "./hosted-workflow-policy.mjs";
import { assertNativeIosPrepareHasManifest, assertPrimaryReleaseCheckout, dirtyBuildInputs, resolveReleaseBuildInputs } from "./release-invocation.mjs";
import { gitRootOf, isSnapshotSource, resolveReleaseSource, sourceRootOf } from "./release-source-identity.mjs";
import { lockfileDigestsForBuild, verifyLockfileDigestForSeal } from "./sealed-file-binding.mjs";
import { hasGoGateSnapshotEnv } from "./source-split.mjs";
import { ArtifactPathError, assertSplitCommandPaths, releaseCommandSteps, resolveArtifactPath, splitArtifactContext } from "./release-artifact-path.mjs";
import { declaredCargoManifest, hasDefaultTauriManifest, resolveNativeCargoLayout } from "./native-cargo-layout.mjs";
import {
  canonicalPackageIdentity,
  createNativeFinalizationReceipt,
  mintNativeProvenance,
  resolveNativeFinalizerConfig,
  validateNativeFinalizationOutput,
} from "./native-release-finalization.mjs";
import { packageCommandOptional, resolveProjectType } from "./project-type.mjs";
import { MSIX_SIGNING_CONTRACT, assertValidMsixTarget } from "./msix-config.mjs";
import { buildMsix } from "./msix-build.mjs";
import { msixBuildOptions } from "./msix-target.mjs";
import { rightKitVersionAllowed } from "./rightkit-version-policy.mjs";
import { RightKitRegistryError, SNAPSHOT_ENV, loadAdmittedSnapshot, prepareRightKitResolution, rightKitLockInventory, summarizeSnapshot, verifiedVersionMaps } from "./rightkit-registry-resolver.mjs";
import { collectReleasePreflight, formatPreflight, preflightFailures } from "./preflight.mjs";
import { patchTauriBundleType } from "./tauri-bundle-marker.mjs";
import { inspectNsisContents, nsisInstallersOf, verifyNsisEmbeddedBinary } from "./nsis-payload.mjs";
import { uninstallerProof } from "./sign-uninstaller.mjs";
import { terminateProcessTree } from "./heavy-command.mjs";
import { materializeHardeningEvidence } from "./hardening-evidence.mjs";
import { signingReceiptPath } from "./signing-receipts.mjs";
import { MEDIA_SIDECAR_OFFER_NAME, MEDIA_SIDECAR_RECEIPT_NAME, buildMediaSidecarReceipt, macSidecarSigningProblems, mediaSidecarNestedCode, planMediaSidecar, sidecarFileEvidence, validateMediaSidecarConfig, verifyStagedSidecars, writeMediaSidecarNotices } from "./media-sidecar.mjs";
import { loadSidecarCatalog } from "./media-sidecar-catalog.mjs";
import { EXTERNAL_BIN_RECEIPT_NAME, buildExternalBinReceipt, externalBinNestedCode, planExternalBin, validateExternalBinConfig, verifyStagedExternalBins } from "./external-bin.mjs";
import { notarizeAppBundle, validateNotarizationReceipt } from "./macos-notarization.mjs";
import { MACOS_PORTABLE_SIGNING_CONTRACT } from "./macos-signing-contract.mjs";
import { fileEvidence } from "./macos-file-evidence.mjs";
import { assertMacPolicyReceipt } from "./mac-signed-policy.mjs";
import { checkSignedMacCode } from "./mac-code-check.mjs";
import { readDmgSpec } from "./dmg-spec.mjs";
import { hasNonDefaultSettings, matrixReceiptProblems, planMacSigning, validateMacSigningConfig } from "./mac-signing-matrix.mjs";
import { buildStapledSwiftMacDmg, swiftMacDmgConfigError, swiftMacDmgPlan } from "./swift-mac-dmg.mjs";
import { runConfiguredChecks } from "./release-checks.mjs";
import { resolveMacosDeveloperIdIdentity } from "./macos-signing-identity.mjs";
import { DEFAULT_STORAGE_THRESHOLD_BYTES, findInstallerCopyScripts, findLargeRepositorySubdirectories } from "./installer-storage-doctor.mjs";
import { macosCodesignEnvironment } from "./codesign-environment.mjs";
import { assertNoQaControl, assertNoWebBundleMocks, frontendBundleDirs } from "./qa-control-scan.mjs";
import { assertReleaseDependencies } from "./release-dependencies.mjs";
import { assertNoForbiddenBuildFeatures } from "./qa-build-features.mjs";
import { expandRecipeBuildCommands, windowsTauriBundle } from "./recipe-build.mjs";
import { assertNoReleaseSwitches, commandTokens, localCrateDirsFromTree, resolveFeatureClosure, shippedRustTriples, validateNonShipped } from "./release-switch-scan.mjs";
import { iosOwnershipScope } from "./ownership-scope.mjs";
import { devtoolsEvidence, resolveDevtoolsAllowance } from "./devtools-policy.mjs";
import { runAndroidRelease, validateAndroidTarget } from "./android-release.mjs";
import { runIosPackageRecipe } from "./ios-package-recipe.mjs";
import { releaseSwitchInputs } from "./ios-build-context.mjs";
import { productionBuildEnv, productionModeProblems } from "./production-mode.mjs";
import { evaluatePrebuildGates } from "./prebuild-gates.mjs";
import { unstagedSidecars, sidecarsMissingFromApp } from "./stage-sidecar.mjs";
import { RESUME_REFUSED, STORED_APP_ENV, assertBuildAppInGateStep, buildAppOutDir, bundleTargetDir, collectBuildAppTools, collectPayload, denormalizeTree, isSplitTarget, normalizeTree, readStoredAppReceipt, splitTriples } from "./sign-half.mjs";
import { assertStoredResources, windowsResourceDigests } from "./tauri-resource-record.mjs";
import { declaredWindowsIdentity, storedIdentityDigest } from "./windows-identity-plan.mjs";
import { inRepoSourcesFor, isInRepoPackageLink } from "./in-repo-app.mjs";
import { readStoredAppDocument, selectStoredApp } from "./stored-app-input.mjs";
import { readGateStored } from "./gate-release-admission.mjs";
import { STORE_OUTPUT, compareDigests, describeDiff, digestsAgree, restoreUnsignedApp, treeDigests, unsignedAppDocument, writeUnsignedApp } from "./unsigned-app.mjs";
import { PARKED_LINE, RELEASED_LINE, START_BARRIER_ENV, START_BARRIER_PID_ENV, awaitStartBarrier as awaitStartBarrierFile, startBarrierOf } from "./start-barrier.mjs";
import { UNBOUND_ADVICE_CHECKS, UNBOUND_ADVICE_GATES, unboundRepository } from "./unbound-repository.mjs";
import { defaultReleaseConfigFile, importReleaseConfig, releaseConfigFieldProblems } from "./release-config.mjs";
import { describeRegistryError, formatNotRun, runAdmission } from "./admission.mjs";
import { sccacheRefusal } from "./admission-host.mjs";
import { sccacheRequired, underGateStep } from "./gate-step-env.mjs";

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
const HARDENING_SCAN = path.resolve(TOOL_ROOT, "hardeningscan.mjs");
const UPLOAD_LARGE = path.resolve(TOOL_ROOT, "upload-large.mjs");
const SIGN_WINDOWS = path.resolve(TOOL_ROOT, "sign-windows.mjs");
const SIGN_MACOS = path.resolve(TOOL_ROOT, "sign-macos.mjs");
const NOTARIZE_MACOS = path.resolve(TOOL_ROOT, "notarize-macos.mjs");
const SIGN_UPDATER = path.resolve(TOOL_ROOT, "sign-updater.mjs");
const RIGHTKIT_VERSIONS = JSON.parse(readFileSync(path.resolve(TOOL_ROOT, "rightkit-versions.json"), "utf8"));
const VERSION = JSON.parse(readFileSync(path.resolve(TOOL_ROOT, "package.json"), "utf8")).version;
const TIERS = new Set(["patch", "update"]);
const RIGHTKIT_ALLOWED = buildAllowedVersions(
  RIGHTKIT_VERSIONS.npm,
  RIGHTKIT_VERSIONS.stagedNpm,
  RIGHTKIT_VERSIONS.legacyNpm,
  RIGHTKIT_VERSIONS.registry?.npm,
);
const RIGHTKIT_CARGO_ALLOWED = buildAllowedVersions(
  RIGHTKIT_VERSIONS.cargo,
  RIGHTKIT_VERSIONS.stagedCargo,
  RIGHTKIT_VERSIONS.legacyCargo,
  RIGHTKIT_VERSIONS.registry?.cargo,
);
const RIGHTKIT_OWNERSHIP = JSON.parse(readFileSync(path.resolve(TOOL_ROOT, "rightkit-ownership.json"), "utf8"));
let rightKitVerifiedNpm = new Map();
const FORBIDDEN_RIGHTKIT_SPEC = /^(?:git|file|link|workspace):|github|github\.com/i;
const WINDOWS_NSIS_SIGNING_CONTRACT = "windows-raw-exe-authenticode-before-nsis-v1";
const WINDOWS_PORTABLE_SIGNING_CONTRACT = "windows-raw-exe-authenticode-before-portable-v1";
const WINDOWS_PAYLOAD_SIGNING_CONTRACT = "windows-payload-authenticode-before-nsis-v1";
const DEFAULT_NOTARIZATION_TIMEOUT_MS = 30 * 60 * 1000;

const APPLE_RELEASE_SECRETS = ["APPLE_CERTIFICATE_BASE64", "APPLE_CERTIFICATE_PASSWORD", "APPLE_KEYCHAIN_PASSWORD", "APPLE_API_KEY_BASE64", "APPLE_API_KEY", "APPLE_API_ISSUER"];
const PACKAGE_MANAGER_PUBLISH_SECRETS = ["HOMEBREW_TAP_TOKEN", "WINGET_CREATE_GITHUB_TOKEN"];

const SWIFT_PRIVATE_STEP_NAMES = new Set(["Configure private Swift package access", "Remove private Swift package access"]);
const SWIFT_PRIVATE_ANY_PROFILE = { only: "any profile", allows: () => true };
const SWIFT_PRIVATE_NODE_PROFILE = { only: "the node profile", allows: (manifest) => (manifest?.profile ?? "node") === "node" };
export const DEV_ARTIFACT_REMOVED = "devArtifact was removed: there is one build (GATE-CONTRACT GC-A15); use the release-candidate lane (bogusyogi/rightkit#2053)";
const SWIFT_PRIVATE_JOBS = new Map([
  ["ci.yml", new Map([["ci", SWIFT_PRIVATE_ANY_PROFILE], ["test", SWIFT_PRIVATE_NODE_PROFILE]])],
  ["swift-check.yml", new Map([["swift-check", SWIFT_PRIVATE_ANY_PROFILE]])],
  ["qualification.yml", new Map([["qualification", SWIFT_PRIVATE_ANY_PROFILE]])],
  ["release-candidate.yml", new Map([["candidate", SWIFT_PRIVATE_ANY_PROFILE]])],
  ["regenerate.yml", new Map([["regenerate", SWIFT_PRIVATE_ANY_PROFILE]])],
]);

// The gate starts these three, always for one commit and its tree. A hand start without both would hand the credential to any ref.
const SWIFT_PRIVATE_GATE_START_WORKFLOWS = new Set(["ci.yml", "qualification.yml", "swift-check.yml"]);
const args = process.argv.slice(2);
const opts = {
  config: defaultReleaseConfigFile(),
  platform: process.platform === "win32" ? "win" : process.platform === "darwin" ? "mac" : process.platform,
  upload: false,
  install: false,
  dryRun: false,
  skipChecks: false,
  doctor: false,
  gates: false,
  inspect: false,
  strict: false,
  tier: null,
  resume: false,
  resumeFrom: null,
};

const problems = [];
const notRunLines = [];
const failedChecks = new Set();
const DOCTOR_OWNED_ROWS = new Set(["rightkit-registry", "build-inputs", "dirty-inputs"]);
let unboundMemo;
function unbound() {
  if (unboundMemo === undefined) unboundMemo = unboundRepository({ root, source: workerSource });
  return unboundMemo;
}
const adviceLine = (name, detail) => `right-release: ADVICE ${name} (this repository is not bound by RightKit's app contract; nothing is refused): ${detail}`;
function reject(name, detail) {
  if (UNBOUND_ADVICE_CHECKS.has(name) && unbound()) { console.error(adviceLine(name, detail)); return; }
  failedChecks.add(name);
  problems.push({ name, detail: opts.doctor && DOCTOR_OWNED_ROWS.has(name) ? `${name}: ${detail}` : detail });
}
class ReleaseRefusal extends Error {
  constructor(message, rowId, found = [message]) {
    super(message);
    this.name = "ReleaseRefusal";
    this.rowId = rowId;
    this.problems = found;
  }
}
function rejectBlocked(name, blockers, what = name) {
  const blocker = blockers.find((candidate) => failedChecks.has(candidate));
  if (!blocker) return false;
  failedChecks.add(name);
  notRunLines.push(`${what} not run because ${blocker} failed`);
  return true;
}
async function check(name, after, run) {
  if (rejectBlocked(name, after)) return { ok: false };
  try {
    return { ok: true, value: await run() };
  } catch (error) {
    if (error instanceof ReleaseRefusal) for (const detail of error.problems) reject(name, detail);
    else reject(name, error instanceof Error ? error.message : `${name} threw a non-Error value: ${String(error)}`);
    return { ok: false };
  }
}
const printProblems = () => {
  for (const problem of problems.splice(0)) console.error(`right-release: ${problem.detail}`);
  for (const line of notRunLines.splice(0)) console.error(`right-release: ${line}`);
};

for (let i = 0; i < args.length; i++) {
  const arg = args[i];
  if (arg === "--") continue;
  else if (arg === "--config") opts.config = args[++i];
  else if (arg === "--platform") opts.platform = args[++i];
  else if (arg === "--upload" || arg === "--publish") opts.upload = true;
  else if (arg === "--no-upload" || arg === "--package") opts.upload = false;
  else if (arg === "--install") opts.install = true;
  else if (arg === "--dry-run") opts.dryRun = true;
  else if (arg === "--skip-checks") opts.skipChecks = true;
  else if (arg === "--skip-hardening") fail("--skip-hardening is forbidden; use exact artifact/source-bound hardeningAllowances");
  else if (arg === "--doctor") opts.doctor = true;
  else if (arg === "--before-compile") opts.doctor = opts.gates = opts.beforeCompile = true; // what the build refuses, and nothing only a doctor reports
  else if (arg === "--gates") opts.gates = true;
  else if (arg === "--admission") opts.admission = true;
  else if (arg === "--inspect") opts.inspect = true;
  else if (arg === "--strict") opts.strict = true;
  else if (arg === "--build-app") opts.buildApp = true;
  else if (arg === "--resume") opts.resume = true;
  else if (arg === "--resume-from") { opts.resume = true; opts.resumeFrom = args[++i]; }
  else if (arg === "--tier") opts.tier = args[++i];
  else if (arg.startsWith("--tier=")) opts.tier = arg.slice("--tier=".length);
  else if (arg === "--version") {
    console.log(VERSION);
    process.exit(0);
  }
  else if (arg === "-h" || arg === "--help") usage(0);
  else usage(2, `unknown argument: ${arg}`);
}

if (opts.gates && !opts.doctor) usage(2, "--gates is valid only with --doctor");
if ((opts.inspect || opts.strict) && !opts.doctor) usage(2, `${opts.inspect ? "--inspect" : "--strict"} is valid only with --doctor`);
if (opts.inspect && opts.admission) usage(2, "--inspect and --admission contradict each other: --inspect lists newer RightKit versions as information, --admission refuses them");
if (opts.upload) fail("combined build+upload was removed; run right-release build, then right-release upload --release <id> --tier patch|update");
if (opts.tier && !TIERS.has(opts.tier)) usage(2, `invalid --tier: ${opts.tier} (expected patch|update)`);
// The two halves of a Tauri release: --build-app (the gate's build step) stops before the first signing action and writes the unsigned
// app; a worker handed RIGHT_RELEASE_STORED_APP (the sign half, started by `right-release package`) never runs the build.
const signStored = Boolean(process.env[STORED_APP_ENV]) && !opts.buildApp;
if (opts.buildApp) { try { assertBuildAppInGateStep(process.env); } catch (error) { fail(error.message); } }
// A resumed run would skip the restore (or the build) and work on whatever sits in the checkout.
if ((signStored || opts.buildApp) && opts.resumeFrom) fail(RESUME_REFUSED);
let releaseTreeText;
const MAC_RESUME_PHASES = ["prepackage", "sign", "package", "post-sign", "harden"];
if (opts.resumeFrom && !MAC_RESUME_PHASES.includes(opts.resumeFrom)) usage(2, `invalid --resume-from: ${opts.resumeFrom}`);

const requestedConfigPath = path.resolve(opts.config);
const configPath = opts.doctor ? realpathSync.native(requestedConfigPath) : requestedConfigPath;
let doctorInvocation;
if (opts.doctor) {
  const invocationRoot = path.dirname(configPath);
  const repoRoot = git(invocationRoot, ["rev-parse", "--show-toplevel"]);
  // A preflight runs in any checkout: it builds and signs nothing. The main checkout is asked for by what does.
  if (!opts.beforeCompile) assertPrimaryReleaseCheckout(repoRoot);
  const relativeConfig = path.relative(repoRoot, configPath).replaceAll("\\", "/");
  if (relativeConfig.startsWith("../")) fail("release config must live inside the Git repository");
  const commit = git(repoRoot, ["rev-parse", "HEAD"]);
  const dirtyConfig = dirtyBuildInputs(repoRoot, { include: [relativeConfig], required: [relativeConfig] }, commit);
  if (dirtyConfig.length > 0) fail(`dirty release config cannot be executed:\n${dirtyConfig.map((file) => `- ${file}`).join("\n")}`);
  doctorInvocation = { repoRoot, commit };
}
let config;
try { config = await importReleaseConfig(configPath); } catch (error) { fail(`release config could not be loaded (${configPath}): ${error instanceof Error ? error.message : String(error)}`); }
if (!config) usage(2, `config did not export default: ${configPath}`);
if (config.schema !== 1) fail(`unsupported config schema: ${config.schema ?? "<missing>"} (expected 1)`);
// A split target is built by the gate's build-app step and signed from the gate's store. Run any other way (by hand, with or without
// --resume-from) the worker would build it or sign whatever sits in the checkout, so it refuses before any phase.
if (!opts.doctor && !opts.dryRun && !opts.buildApp && !signStored && isSplitTarget(opts.platform, config)) {
  fail("this target is built by the gate's `right-release build-app` step and signed by `right-release package`, which takes the unsigned app from the gate's store; the worker does not run it by hand");
}
const signOnlyPreflight = signStored || (opts.doctor && isSplitTarget(opts.platform, config));
const sccacheVersion = signOnlyPreflight ? null : assertSharedSccachePrerequisite();
for (const refusal of releaseConfigFieldProblems(config)) reject(refusal.name, refusal.detail);

const SIGN_EXISTING_SECRETS = new Set(["APPLE_CERTIFICATE_BASE64", "APPLE_CERTIFICATE_PASSWORD", "APPLE_KEYCHAIN_PASSWORD"]);
const SIGN_EXISTING_ACTIONS = new Set(["actions/checkout", "actions/setup-node", "pnpm/action-setup", "actions/download-artifact", "actions/upload-artifact"]);
const SIGN_EXISTING_RIGHT_RELEASE_COMMANDS = new Set(["ownership", "sign-mac-files"]);
const SIGN_EXISTING_BUILD_RE = /\b(?:cargo|rustc|xcodebuild|tauri|cmake|msbuild|gradle|notarytool|stapler)\b|swift build|right-release build|--release\b|\b(?:npm|pnpm|yarn) (?:run|build)\b/;
const SIGN_EXISTING_GUARD = "  private-repo-guard:\n    runs-on: ubuntu-24.04\n    steps:\n      - name: Refuse private repository\n        if: ${{ github.event.repository.private }}\n        run: exit 1\n";
const SIGN_EXISTING_JOB_HEAD = /^(?:    #[^\n]*\n)*    needs: \[private-repo-guard\]\n    if: \$\{\{ github\.event_name == 'workflow_dispatch' && github\.ref_name == github\.event\.repository\.default_branch \}\}\n    environment: [A-Za-z0-9][A-Za-z0-9._-]*\n    runs-on: (?:macos|xcode)-[A-Za-z0-9._-]+\n(?:    timeout-minutes: \d+\n)?    permissions:\n      contents: read\n      actions: read\n    steps:\n/;
const SUPERSEDE_JOB_HEAD = /^\n  supersede:\n    needs: \[private-repo-guard\]\n    if: \$\{\{ github\.event_name == '(?:push|workflow_dispatch)' && github\.ref_name == github\.event\.repository\.default_branch \}\}\n    runs-on: ubuntu-[0-9.]+\n    timeout-minutes: \d+\n    permissions:\n      contents: read\n      actions: write\n    steps:\n/;

const root = path.dirname(configPath);
// RightKit's own test app is built from its checkout's sources; every other app gets null and every rule as before (in-repo-app.mjs).
const inRepoSources = inRepoSourcesFor(root);
const workdir = path.resolve(root, config.workdir ?? ".");
const nativeIos = opts.platform === "ios" && !hasDefaultTauriManifest({ appRoot: root });
const goBuild = resolveProjectType({ appRoot: root, config, target: config.targets?.[opts.platform] }) === "go";
const nativeLayout = nativeIos || goBuild ? null : resolveNativeCargoLayout({ appRoot: root, config });
const nativeAssembly = config.nativeAssembly;
const nativeFinalizer = resolveNativeFinalizerConfig(nativeAssembly);
const rightKitSnapshotFile = process.env[SNAPSHOT_ENV] || null;
let rightKitResolution = null;
let workerSource = null;
let artifactPathContext = null;
if (!opts.doctor && (process.env.RK_GATE_CHECKOUT || hasGoGateSnapshotEnv(process.env))) {
  try {
    const resolved = resolveReleaseSource({ cwd: process.env.RK_GATE_CHECKOUT ? process.cwd() : root });
    if (isSnapshotSource(resolved) || process.env.RK_GATE_CHECKOUT) workerSource = resolved;
  } catch (error) { fail(`${error.code ?? "RK_SOURCE_IDENTITY"}: ${error.message}`); }
}
try {
  const lockInventory = () => {
    try {
      const repoRoot = workerSource ? sourceRootOf(workerSource) : git(root, ["rev-parse", "--show-toplevel"]);
      let canonicalTarget = config.targets?.[opts.platform];
      try { canonicalTarget = expandPackageRecipeTarget(canonicalTarget, { platform: opts.platform, appRoot: root, config }); } catch {  }
      const inputs = resolveReleaseBuildInputs({ repoRoot, appRoot: root, configPath, config, target: canonicalTarget });
      return rightKitLockInventory({ requiredInputs: inputs.requiredInputs, cargoLockPaths: inputs.cargoLockPaths, nativeLayout: inputs.nativeLayout, config, root });
    } catch {
      return rightKitLockInventory({ nativeLayout, config, root });
    }
  };
  if (!opts.doctor) {
    // `right-release build` admitted this snapshot, checked it against the locks and printed its
    // freshness; the worker only loads the admitted record (identity, digest, lock payload) and uses
    // it, so the registry pass is not repeated (GATE-CONTRACT AA18).
    if (!rightKitSnapshotFile) throw new RightKitRegistryError("no-admission", "no admitted RightKit registry snapshot was handed to the release worker; run it through `right-release build`, which admits the release");
    const stateRoot = process.env.RIGHT_RELEASE_STATE_ROOT;
    if (!stateRoot) throw new RightKitRegistryError("no-admission", "RIGHT_RELEASE_STATE_ROOT is not set; the admitted RightKit registry snapshot cannot be located");
    const commit = workerSource ? workerSource.commit : git(root, ["rev-parse", "HEAD"]);
    const boundSnapshot = loadAdmittedSnapshot(stateRoot, { releaseId: `${config.app}-${config.version}-${commit.slice(0, 8)}`, commit, platform: opts.platform, snapshotFile: rightKitSnapshotFile });
    rightKitResolution = { snapshot: boundSnapshot, source: "bound", freshness: null, verified: verifiedVersionMaps(boundSnapshot), summary: summarizeSnapshot(boundSnapshot, "bound") };
  } else {
    rightKitResolution = await prepareRightKitResolution({
      root,
      extraLocks: lockInventory(),
      versions: RIGHTKIT_VERSIONS,
      ownership: RIGHTKIT_OWNERSHIP,
      releaseVersion: VERSION,
      admission: !opts.inspect,
    });
  }
} catch (error) {
  rightKitResolution = null;
  // Before a compile no answer is not a refusal: the build asks the registries again.
  if (opts.beforeCompile && error.recoverable) { failedChecks.add("rightkit-registry"); notRunLines.push(`rightkit-registry gave no answer, so the build asks it: ${error.message}`); }
  else reject("rightkit-registry", describeRegistryError(error, config.app ?? path.basename(root)));
}
if (rightKitResolution?.freshness) {
  const { newer, tasks, warnings, notes } = rightKitResolution.freshness;
  const out = opts.doctor ? console.log : console.error;
  for (const line of newer) out(`right-release: newer RightKit version (informational): ${line}`);
  for (const line of tasks) out(`right-release: LANE TASK ${line}`);
  for (const line of warnings) console.error(`right-release: WARNING ${line}`);
  for (const line of notes) console.error(`right-release: note ${line}`);
}
if (rightKitResolution) rightKitVerifiedNpm = rightKitResolution.verified.npm;
if (!((nativeIos || resolveProjectType({ appRoot: root, config, target: config.targets?.[opts.platform] }) === "swiftpm") && !existsSync(path.join(root, "package.json")))) {
  const packageJson = await check("package-json", [], async () => JSON.parse(await readFile(path.join(root, "package.json"), "utf8")));
  const packageLabel = () => config.app ?? packageJson.value?.name ?? "app";
  await check("qa-backdoor-contract", ["package-json"], () => assertQaBackdoorContract(root, packageJson.value.scripts ?? {}));
  await check("hosted-workflows", [], () => validateHostedWorkflowFiles(root, packageLabel(), config.hostedWorkflows, releaseArtifactPaths(config)));
  await check("package-manager", ["package-json"], () => validatePackageManagerPin(packageJson.value, packageLabel()));
  await check("package-workspace-scripts", ["package-json"], () => validateNoParentWorkspaceScripts(packageJson.value, packageLabel()));
  await check("rightkit-pin-specs", ["package-json", "rightkit-registry"], () => validateRightKitPinSpecs(packageJson.value, packageLabel()));
  await check("rightkit-release-supported", ["package-json", "rightkit-registry"], () => validateRightKitReleaseSupported(packageJson.value, packageLabel()));
}
await check("rightkit-cargo-contract", ["rightkit-registry"], () => {
  validateRightKitCargoContract(root, mergeVerifiedVersions(RIGHTKIT_CARGO_ALLOWED, rightKitResolution.verified.cargo), config.app ?? path.basename(root), { inRepo: inRepoSources });
});
await check("cargo-profile-contract", [], () => assertCargoProfileContract(root, config.app ?? path.basename(root)));
await check("qa-adoption", [], () => assertQaAdoption({ appRoot: root, app: config.app }));
let target = config.targets?.[opts.platform];
await check("target", [], () => {
  let expanded;
  try { expanded = expandPackageRecipeTarget(target, { platform: opts.platform, appRoot: root, config, deferSplitTarget: Boolean(startBarrierOf(process.env)) }); } catch (error) { throw new Error(`${config.app ?? "app"} ${opts.platform} ${error.message}`); }
  if (!expanded) throw new Error(`${config.app ?? "app"} has no ${opts.platform} release target`);
  target = expanded;
});
// A split's Cargo target is the one the gate's compile stage proved; a build the gate started early checks it once its barrier opens.
const splitPathsAfterBarrier = Boolean(workerSource && startBarrierOf(process.env));
await check("split-artifact-paths", ["target"], () => {
  if (!workerSource || splitPathsAfterBarrier) return;
  assertSplitCommandPaths(releaseCommandSteps({ target, config, root }), artifactContext());
});
const legalCheck = await check("legal-contract", [], () => (config.legal
  ? assertLegalReleaseContract(root, config.legal, config.app ?? path.basename(root), opts.platform)
  : null));
await check("security-policy", [], () => (config.security ? assertSecurityPolicy(root, config.security, config.app ?? path.basename(root)) : null));
const legalContract = legalCheck.ok ? legalCheck.value : null;
let runtimeManifests = [];
let macSigning;
const macSigningOf = (app) => {
  const macSignConfig = mediaSidecarConfig || externalBinConfig
    ? { ...target.sign, nestedCode: { ...(mediaSidecarConfig ? mediaSidecarNestedCode(mediaSidecarConfig) : {}), ...(externalBinConfig ? externalBinNestedCode(externalBinConfig) : {}), ...(target.sign.nestedCode ?? {}) } }
    : target.sign;
  try { return validateMacSigningConfig(macSignConfig, { root }); } catch (error) { throw new Error(`${app} mac ${error.message}`); }
};
let mediaSidecarConfig = null;
let externalBinConfig = null;
let androidTarget;
let iosSpec;
const app = config.app ?? "app";
if (!rejectBlocked("target-checks", ["target"], "the target checks (signed, mediaSidecar, externalBin, publishBlocked and the platform signing and package contract)")) {
  if (target.signed !== true) reject("target-signed", `${app} ${opts.platform} must declare signed: true; unsigned release targets are forbidden`);
  if (target.mediaSidecar !== undefined) {
    if (opts.platform !== "mac" && opts.platform !== "win") reject("media-sidecar", `${app} ${opts.platform} does not support mediaSidecar (mac and win only)`);
    else await check("media-sidecar", [], () => {
      try { mediaSidecarConfig = validateMediaSidecarConfig(target.mediaSidecar, { platform: opts.platform }); } catch (error) { throw new Error(`${app} ${opts.platform} ${error.message}`); }
    });
  }
  if (target.externalBin !== undefined) {
    if (opts.platform !== "mac" && opts.platform !== "win") reject("external-bin", `${app} ${opts.platform} does not support externalBin (mac and win only)`);
    else await check("external-bin", ["media-sidecar"], () => {
      try { externalBinConfig = validateExternalBinConfig(target.externalBin, { platform: opts.platform, reservedNames: mediaSidecarConfig?.tools ?? [] }); } catch (error) { throw new Error(`${app} ${opts.platform} ${error.message}`); }
    });
  }
  if (target.sign?.runtimeManifests !== undefined) {
    if (opts.platform !== "mac" && opts.platform !== "win") reject("runtime-manifests", `${app} ${opts.platform} does not support sign.runtimeManifests (mac and win only)`);
    else await check("runtime-manifests", [], () => { try { runtimeManifests = validateRuntimeManifestPaths(target.sign.runtimeManifests); } catch (error) { throw new Error(`${app} ${opts.platform} ${error.message}`); } });
  }
  if (target.plugin !== undefined) {
    await check("plugin", [], () => { try { assertPluginMatchesApp({ root, plugin: target.plugin, version: config.version }); } catch (error) { throw new Error(`${app} ${opts.platform} ${error.message}`); } });
  }
  if (target.sign?.stageReceipt !== undefined) {
    if (opts.platform !== "mac" && opts.platform !== "win") reject("stage-receipt-guard", `${app} ${opts.platform} does not support sign.stageReceipt (mac and win only)`);
    else await check("stage-receipt-guard", [], () => { try { validateStageReceiptConfig(target.sign.stageReceipt); } catch (error) { throw new Error(`${app} ${opts.platform} ${error.message}`); } });
  }
  if (opts.platform === "win") {
    const isNsis = target.signingContract === WINDOWS_NSIS_SIGNING_CONTRACT;
    const isPortable = target.signingContract === WINDOWS_PORTABLE_SIGNING_CONTRACT;
    const isPayload = target.signingContract === WINDOWS_PAYLOAD_SIGNING_CONTRACT;
    const isMsix = target.signingContract === MSIX_SIGNING_CONTRACT;
    if (!isNsis && !isPortable && !isPayload && !isMsix) reject("win-signing-contract", `${app} win must declare signingContract: ${WINDOWS_NSIS_SIGNING_CONTRACT}, ${WINDOWS_PAYLOAD_SIGNING_CONTRACT}, ${WINDOWS_PORTABLE_SIGNING_CONTRACT} or ${MSIX_SIGNING_CONTRACT}`);
    if (isMsix) {
      await check("win-msix", [], () => assertValidMsixTarget(target, app));
    } else {
      rejectBlocked("win-contract-rules", ["win-signing-contract"], "the win NSIS and portable rules (sign.files, distinct raw EXE and installer files)");
      if (!target.prePackage?.cmd) reject("win-prepackage", `${app} win must declare prePackage for the raw EXE build`);
      const rawFiles = target.sign?.prePackageFiles;
      if (!rawFiles?.length) reject("win-sign-prepackage-files", `${app} win must declare at least one sign.prePackageFiles raw EXE`);
      else {
        if (rawFiles.some((file) => typeof file !== "string") || target.sign.nestedCode !== undefined) reject("win-sign-entries", `${app} win sign.prePackageFiles entries must be path strings; object entries and sign.nestedCode are macOS-only`);
        if (isNsis && rawFiles.length !== 1) reject("win-nsis-raw-exe", `${app} win NSIS must declare exactly one sign.prePackageFiles raw EXE`);
      }
      if (isNsis && !target.sign?.files?.length) reject("win-nsis-sign-files", `${app} win NSIS must declare sign.files for installer signing`);
      if (isNsis && rawFiles?.length && target.sign?.files?.length && rawFiles.some((file) => target.sign.files.includes(file))) reject("win-distinct-files", `${app} win raw EXE and installer signing files must be distinct`);
      if (isPayload) {
        if (!target.package?.cmd) reject("win-payload-package", `${app} win payload must declare package (the NSIS packing command, for example right-release nsis-pack)`);
        if (!target.sign?.files?.length) reject("win-payload-sign-files", `${app} win payload must declare sign.files for installer signing`);
        else if (rawFiles?.some((file) => target.sign.files.includes(file))) reject("win-distinct-files", `${app} win payload files and installer signing files must be distinct`);
        if (rawFiles?.length && new Set(rawFiles.map((file) => path.basename(String(file)).toLowerCase())).size !== rawFiles.length) reject("win-payload-names", `${app} win payload sign.prePackageFiles must have distinct file names (each is proved embedded in the installer by its name)`);
      }
      if (isPortable && target.sign?.files?.length) reject("win-portable-sign-files", `${app} win portable release must sign every executable through sign.prePackageFiles and omit sign.files`);
    }
  }
  if (opts.platform === "mac") {
    if (target.signingContract !== MACOS_PORTABLE_SIGNING_CONTRACT) reject("mac-signing-contract", `${app} mac must declare signingContract: ${MACOS_PORTABLE_SIGNING_CONTRACT}`);
    if (!target.prePackage?.cmd) reject("mac-prepackage", `${app} mac must declare prePackage to materialize Developer ID signing files`);
    if (typeof target.sign?.entitlements === "string" && !(target.sign.prePackageFiles ?? []).some((entry) => entry && typeof entry === "object" && typeof entry.entitlements === "string" && entry.entitlements.trim())) {
      reject("mac-sign-entitlements-string", `${app} mac sign.entitlements is a string, which only development signing reads: release signing would sign the app with no entitlements. Set them on the bundle's sign.prePackageFiles entry ({ file, entitlements })`);
    }
    if (!target.sign?.prePackageFiles?.length) reject("mac-sign-prepackage-files", `${app} mac must declare at least one sign.prePackageFiles`);
    else if (!rejectBlocked("mac-signing", ["media-sidecar", "external-bin"], `${app} mac signing config validation (it reads the sidecar and externalBin configs)`)) {
      await check("mac-signing", [], () => {
        macSigning = macSigningOf(app);
      });
    }
    if (!target.notarize?.file) reject("mac-notarize-file", `${app} mac must declare notarize.file`);
    else {
      if (target.notarize.appBeforePackage && !target.notarize.app) reject("mac-notarize-app", `${app} mac notarize.appBeforePackage requires notarize.app`);
      if (target.notarize.staple === false && (target.notarize.app || /\.(dmg|pkg)$/i.test(target.notarize.file))) {
        reject("mac-notarize-staple", `${app} mac notarize.staple: false applies only to an archive of bare executables (no notarize.app, not a .dmg/.pkg)`);
      }
    }
    await check("mac-swift-dmg", [], () => {
      const swiftDmgError = swiftMacDmgConfigError({ target, projectType: resolveProjectType({ appRoot: root, config, target }), appName: app });
      if (swiftDmgError) throw new Error(swiftDmgError);
    });
    if (target.dmg && typeof target.dmg === "object" && target.dmg.spec !== undefined && !rejectBlocked("mac-dmg-spec", ["mac-notarize-file"], `${app} mac targets.mac.dmg.spec validation (it reads notarize.app)`)) {
      await check("mac-dmg-spec", [], () => {
        try {
          if (typeof target.dmg.spec !== "string" || !target.dmg.spec) throw new Error("dmg.spec must be a path string");
          const specOptions = readDmgSpec(path.resolve(root, target.dmg.spec), { app: target.notarize.app });
          for (const asset of [specOptions.background, specOptions.volumeIcon]) if (asset && !existsSync(asset)) throw new Error(`referenced file not found: ${asset}`);
        } catch (error) { throw new Error(`${app} mac targets.mac.dmg.spec: ${error.message}`); }
      });
    }
  }
  if (opts.platform === "android") {
    await check("android-target", [], () => {
      try { androidTarget = validateAndroidTarget(target, { root }); } catch (error) { throw new Error(`${app} android ${error.message}`); }
    });
  }
  if (opts.platform === "ios") {
    if (target.recipe?.kind !== "iosPackage") reject("ios-target", `${app} ios must declare targets.ios.iosPackage; there is no hand-written iOS package script`);
    else {
      iosSpec = target.recipe.spec;
      if (nativeIos) await check("ios-prepare-manifest", [], () => {
        try { assertNativeIosPrepareHasManifest(iosSpec, config, root); } catch (error) { throw new Error(`${app} ios ${error.message}`); }
      });
    }
  }
  if (opts.upload && target.publishBlocked) reject("publish-blocked", `${app} ${opts.platform} publish blocked: ${target.publishBlocked}`);
}
if (opts.doctor) {
  const inputs = await check("build-inputs", ["target"], () => resolveReleaseBuildInputs({
    repoRoot: doctorInvocation.repoRoot,
    appRoot: root,
    configPath,
    config,
    target,
  }));
  await check("dirty-inputs", ["build-inputs"], () => {
    const dirtyInputs = dirtyBuildInputs(doctorInvocation.repoRoot, inputs.value.buildInputs, doctorInvocation.commit);
    if (dirtyInputs.length > 0) throw new Error(`dirty files can change the packaged app; resolve them before release:\n${dirtyInputs.map((file) => `- ${file}`).join("\n")}`);
  });
  let notRun = [];
  const admission = await check("admission", ["target"], () => runAdmission({
    root, repoRoot: doctorInvocation.repoRoot, configPath, config, platform: opts.platform, target, tiers: ["files", "host"],
    env: signOnlyPreflight || opts.beforeCompile ? { ...process.env, RK_ADMISSION_STAGE: opts.beforeCompile ? "before-compile" : "sign" } : process.env,
    mode: "doctor", skipDoctorOwned: true, skipChecks: opts.skipChecks, commit: doctorInvocation.commit,
  }));
  if (admission.ok) {
    for (const finding of admission.value.findings) reject(finding.row, `${finding.row}: ${finding.detail}`);
    notRun = admission.value.notRun;
  }
  console.log(`right-release ${VERSION}`);
  console.log(`config: ${configPath}`);
  console.log(`app: ${config.app}`);
  console.log(`platform: ${opts.platform}`);
  console.log(`tier: ${opts.tier ?? "<required for release/publish>"}`);
  console.log(`packageManager: ${config.packageManager}`);
  if (rightKitResolution) console.log(`rightkit-registry: ${rightKitResolution.summary}`);
  console.log(`workdir: ${workdir}`);
  console.log(`hardeningscan: ${HARDENING_SCAN}`);
  if (sccacheVersion) console.log(`sccache: ${sccacheVersion}`);
  if (legalContract) {
    console.log(`legal: ${legalContract.manifestPath}`);
    console.log(`legalAcceptance: ${legalContract.acceptanceVersion}`);
    console.log(`legalManifestSha256: ${legalContract.manifestSha256}`);
  }
  if (!failedChecks.has("target")) {
    if (target.sign?.files?.length) console.log(`sign: ${target.sign.files.join(", ")}`);
    if (target.publishBlocked) console.log(`publishBlocked: ${target.publishBlocked}`);
  }
  const managedRoot = process.env.RIGHTKIT_MANAGED_ROOT;
  if (!opts.beforeCompile) await check("artifact-storage", [], () => {
    const installerCopyFindings = findInstallerCopyScripts({
      appRoot: root,
      workspaceRoot: process.env.RIGHTKIT_WORKSPACE_ROOT ?? path.resolve(doctorInvocation.repoRoot, ".."),
    });
    const storageFindings = [
      ...installerCopyFindings,
      ...findLargeRepositorySubdirectories({ appRoot: root, managedRoot, declared: config.storage?.declaredStores ?? [], thresholdBytes: Number(process.env.RIGHTKIT_ARTIFACT_STORAGE_THRESHOLD_BYTES ?? DEFAULT_STORAGE_THRESHOLD_BYTES) }),
    ];
    if (storageFindings.length) {
      console.log("artifact-storage: report-only storage findings detected:");
      for (const finding of storageFindings) console.log(`  - ${finding.path}: ${finding.reason}`);
      throw new Error(`artifact-storage found ${storageFindings.length} repository storage finding(s); move outputs to RIGHT_RELEASE_ARTIFACT_DIR`);
    } else console.log("artifact-storage: no installer-copy scripts detected");
  });

  let failures = [];
  const machine = await check("preflight", ["target", "build-inputs"], () => {
    const { nativeLayout: resolvedNativeLayout, cargoLockPaths: pinnedCargoLocks } = inputs.value;
    return collectReleasePreflight({
      config, configPath, appRoot: root, repoRoot: doctorInvocation.repoRoot, platform: opts.platform,
      nativeLayout: resolvedNativeLayout, pinnedCargoLocks, signOnly: signOnlyPreflight, dryRun: Boolean(opts.dryRun), publishing: Boolean(opts.upload), commit: doctorInvocation.commit,
    });
  });
  if (machine.ok) {
    console.log("preflight:");
    console.log(formatPreflight(machine.value));
    failures = preflightFailures(machine.value);
  }
  let gateFindings = [];
  if (opts.gates) {
    const blocker = ["target", ...(opts.platform === "ios" ? ["ios-target"] : [])].find((name) => failedChecks.has(name));
    gateFindings = blocker
      ? [{ name: "prebuild-gates", detail: `BLOCKED by ${blocker}` }]
      : evaluatePrebuildGates({ root, config, target, platform: opts.platform, iosSpec, nativeIos, nativeAssembly, nativeFinalizer, strict: !opts.dryRun }).findings;
  }
  if (unbound()) {
    for (const finding of gateFindings.filter((entry) => UNBOUND_ADVICE_GATES.has(entry.name))) console.error(adviceLine(`gate ${finding.name}`, finding.detail));
    gateFindings = gateFindings.filter((entry) => !UNBOUND_ADVICE_GATES.has(entry.name));
  }
  const configProblems = problems.length;
  printProblems();
  if (gateFindings.length) {
    console.log(gateFindings.map((finding) => `  [FAIL] gate:${finding.name}: ${finding.detail}`).join("\n"));
  }
  for (const line of formatNotRun({ notRun })) console.error(`right-release: ${line}`);
  let appCheckLines = [];
  try { appCheckLines = JSON.parse(process.env.RK_APP_CHECK_FINDINGS ?? "[]").filter((line) => !/: the app check found problems in /.test(line)); } catch { appCheckLines = []; }
  for (const line of appCheckLines) console.error(line);
  const appCheckFindings = appCheckLines.filter((line) => line.startsWith("FAIL ")).length;
  const total = failures.length + gateFindings.length + configProblems + appCheckFindings + (opts.strict ? notRun.length : 0);
  if (total > 0) {
    console.error(`right-release: preflight found ${total} blocking problem(s); the build would fail on these`);
    process.exit(1);
  }
  process.exit(0);
}

let prePackScanned = false;
const prebuildBlocker = ["target", ...(opts.platform === "ios" ? ["ios-target"] : [])].find((name) => failedChecks.has(name));
// The sign half starts no compiler, so it does not ask cargo for the feature closure: it reads back the one the build half computed
// from this same source and stored with the app (unsigned-app.json), with the checkout's own root put back in.
const sourceTop = () => (workerSource ? sourceRootOf(workerSource) : git(root, ["rev-parse", "--show-toplevel"]));
const lockSource = (commit) => ({ repoRoot: workerSource ? gitRootOf(workerSource) : sourceTop(), sourceRoot: sourceTop(), commit });
const buildLocks = opts.buildApp ? lockfileDigestsForBuild(lockSource(process.env.GATE_COMMIT)) : undefined;
const storedInput = signStored ? loadStoredInput() : null;
const { findings: allPrebuildFindings, devtoolsAllowance, inventoryText: releaseSwitchInventoryText, presenceAccepted: releasePresenceAccepted, treeText: evaluatedTreeText } = prebuildBlocker
  ? { findings: [{ name: "prebuild-gates", detail: `BLOCKED by ${prebuildBlocker}` }], devtoolsAllowance: { mode: "denied" }, inventoryText: null }
  : evaluatePrebuildGates({ root, config, target, platform: opts.platform, iosSpec, nativeIos, nativeAssembly, nativeFinalizer, strict: !opts.dryRun, ...(storedInput ? { recordedClosure: { treeText: denormalizeTree(storedInput.document.featureTree, sourceTop()) } } : {}) });
releaseTreeText = evaluatedTreeText;
const prebuildAdvice = unbound() ? allPrebuildFindings.filter((finding) => UNBOUND_ADVICE_GATES.has(finding.name)) : [];
const prebuildFindings = allPrebuildFindings.filter((finding) => !prebuildAdvice.includes(finding));
for (const finding of prebuildAdvice) console.error(adviceLine(`gate ${finding.name}`, finding.detail));
if (problems.length || prebuildFindings.length) {
  printProblems();
  for (const finding of prebuildFindings) console.error(`right-release: ${finding.detail.startsWith("BLOCKED by ") ? `gate ${finding.name}: ` : ""}${finding.detail}`);
  process.exit(1);
}

const lockRoot = (() => {
  if (!workerSource || !isSnapshotSource(workerSource)) return root;
  const relative = path.relative(sourceRootOf(workerSource), root);
  if (relative.startsWith("..") || path.isAbsolute(relative)) fail(`the release config directory ${root} is not inside the door snapshot ${sourceRootOf(workerSource)}; the release lock has no checkout counterpart`);
  return path.join(gitRootOf(workerSource), relative);
})();
// A door run builds from the snapshot and writes nothing into the checkout (a build is made from a commit): its lock lives in the
// checkout's git folder, one folder per release config directory, where it never shows in `git status`.
const lockDir = (() => {
  if (!workerSource || !isSnapshotSource(workerSource)) return null;
  const gitDir = path.join(gitRootOf(workerSource), ".git");
  if (!existsSync(gitDir) || !statSync(gitDir).isDirectory()) return null;
  return path.join(gitDir, "right-release", path.relative(gitRootOf(workerSource), lockRoot) || ".");
})();
const releaseLock = acquireReleaseLock(lockRoot, config.app ?? path.basename(root), opts.platform, opts.tier, lockDir);
const mode = "package";
// Declared before the top-level Mac path calls runMacPreSealBeforeNotarize: a later `let` throws in its temporal dead zone.
let macPreSealRan = false;
let command = target.package;
if (!command && opts.platform !== "android" && opts.platform !== "ios" && !packageCommandOptional(target, resolveProjectType({ appRoot: root, config, target }), { expanded: true })) fail(`${config.app ?? "app"} has no ${opts.platform} ${mode} command`);
if (opts.upload && !target.publish && !target.upload) {
  fail(`${config.app ?? "app"} has no ${opts.platform} upload config`);
}

const barrierDeferredTarget = Boolean(startBarrierOf(process.env));
await awaitStartBarrier();
if (barrierDeferredTarget) {
  // The barrier deferred the split Cargo-target binding; bind it strictly now that the gate's compile stage has proved the target.
  try { target = expandPackageRecipeTarget(config.targets[opts.platform], { platform: opts.platform, appRoot: root, config }); } catch (error) { fail(`${config.app ?? "app"} ${opts.platform} ${error.message}`); }
  command = target.package;
  if (opts.platform === "mac" && macSigning) { try { macSigning = macSigningOf(config.app ?? path.basename(root)); } catch (error) { fail(error.message); } }
}
if (splitPathsAfterBarrier) {
  try { assertSplitCommandPaths(releaseCommandSteps({ target, config, root }), artifactContext()); }
  catch (error) { fail(error.message); }
}
const started = Date.now();
console.log(`right-release ${VERSION}: ${config.app ?? path.basename(root)} ${opts.platform} ${mode} tier=${opts.tier ?? "neutral"}`);
const macResumeAt = opts.platform === "mac" && opts.resumeFrom ? MAC_RESUME_PHASES.indexOf(opts.resumeFrom) : 0;
const runMacPhase = (phase) => opts.platform !== "mac" || !opts.resumeFrom || MAC_RESUME_PHASES.indexOf(phase) >= macResumeAt;

if (opts.install) await runInstall(config.packageManager, workdir);
await runConfiguredChecks({
  packageManager: config.packageManager,
  checks: config.checks,
  workdir,
  // The sign half signs what the gate already built and checked; the app's own check scripts run in the build half.
  skipChecks: opts.skipChecks || signStored,
  run: runPackageScript,
});

let nativeFinalization = null;
let bundleMarkerReceipts = [];
let windowsExternalBins = null;
let windowsIdentityFile = null;
// Every file this run signs, or an app hook rewrites, where it stands; each is verified again before the seal (rightkit#2302).
const signedInPlace = new Set();
if (opts.platform === "win" && target.signingContract === MSIX_SIGNING_CONTRACT) {
  await buildOrRestore();
  assertNoQaControlBinaries("msix staged payload", [resolveDeclaredPath(root, target.msix.stageDir)], { requireBinary: true, prePack: true });
  if (opts.buildApp) await endBuildHalf({});
  const options = msixBuildOptions({ root, target, app: config.app, dryRun: opts.dryRun, receipts: {
    pe: windowsReceiptPath(root, "raw-exe"), msix: windowsReceiptPath(root, "installer"),
    dir: path.dirname(windowsReceiptPath(root, "raw-exe")) } });
  const built = buildMsix(options, { log: (event) => console.log(`right-release: ${JSON.stringify(event)}`) });
  console.log(`right-release: msix ${built.dryRun ? "dry-run" : "built"} ${options.out}`);
  if (!built.dryRun) signedInPlace.add(built.out);
  if (!built.dryRun) assertNoQaControlBinaries("msix package", [options.out], { requireBinary: true });
} else if (opts.platform === "win") {
  const rawFiles = target.sign.prePackageFiles.map((p) => resolveDeclaredPath(root, p));
  const sidecarPlan = await prepareMediaSidecar(root, { stage: !signStored });
  const externalPlan = await prepareExternalBin(root, { stage: !signStored });
  await buildOrRestore();
  for (const file of rawFiles) await mustExist(file, `missing raw EXE signing artifact: ${file}`);
  if (target.sign?.stageReceipt && !opts.dryRun) { try { assertStageReceiptGuard({ root, config: target.sign.stageReceipt, mode: "release" }); } catch (error) { fail(error.message); } }
  const sidecarPre = sidecarPlan && !opts.dryRun ? verifyStagedSidecars(sidecarPlan) : [];
  const externalPre = externalPlan && !opts.dryRun ? verifyExternalBins(externalPlan) : [];
  const storedSidecarFiles = signStored && storedInput?.document?.payload
    ? storedInput.document.payload.filter((entry) => entry.role === "sidecar" || entry.role === "externalBin").map((entry) => resolveReleaseArtifactPath(root, entry.restoreTo))
    : [];
  const sidecarFiles = [...new Set([...sidecarPre, ...externalPre].map((file) => file.stagedPath).concat(storedSidecarFiles))];
  assertNoQaControlBinaries("windows media sidecar and externalBin", sidecarFiles, { prePack: true });
  assertNoQaControlBinaries("windows raw EXE", rawFiles, { requireBinary: true, prePack: true });
  // The build half ends here, before the bundle marker is patched and before the first signature: the raw EXE is stored as built.
  if (opts.buildApp) await endBuildHalf({ sidecarPlan, externalPlan });
  const isNsis = target.signingContract === WINDOWS_NSIS_SIGNING_CONTRACT;
  const identityPlan = signStored ? declaredWindowsIdentity(config) : null;
  if (identityPlan) {
    windowsIdentityFile = resolveDeclaredPath(root, `${identityPlan.out}/${identityPlan.package}`);
    if (!opts.dryRun) {
      const expected = storedIdentityDigest(identityPlan, storedInput);
      await mustExist(windowsIdentityFile, "missing declared windows.identity MSIX");
      if (createHash("sha256").update(readFileSync(windowsIdentityFile)).digest("hex") !== expected) fail("restored windows.identity MSIX differs from the stored producer");
    }
  }
  bundleMarkerReceipts = !isNsis || opts.dryRun ? [] : rawFiles.map((file) => patchTauriBundleType(file, { bundle: target.bundleMarker ?? "nsis" }));
  for (const receipt of bundleMarkerReceipts) {
    console.log(`right-release: bundle marker ${receipt.bundle} ${receipt.alreadyPatched ? "already applied" : "applied"} at offset ${receipt.offset} in ${path.basename(receipt.file)}`);
  }
  await signWindows([...rawFiles, ...sidecarFiles], "raw-exe", root);
  // The build half left the declared windows.identity MSIX unsigned (it signs nothing); sign the restored one before the installer bundles it.
  if (windowsIdentityFile) await signWindows([windowsIdentityFile], "identity", root);
  if (runtimeManifests.length && !opts.dryRun) {
    try { refreshRuntimeManifests({ base: root, manifests: runtimeManifests, log: (line) => console.log(line) }); } catch (error) { fail(error.message); }
  }
  if (sidecarPlan && !opts.dryRun) {
    const signed = Object.fromEntries(sidecarPre.map((file) => [file.tool, sidecarFileEvidence(file.stagedPath)]));
    writeMediaSidecarReceipt(root, buildMediaSidecarReceipt(sidecarPlan, sidecarPre, signed));
  }
  if (externalPlan && !opts.dryRun) {
    const signed = Object.fromEntries(externalPre.map((file) => [file.tool, sidecarFileEvidence(file.stagedPath)]));
    writeExternalBinReceipt(root, buildExternalBinReceipt(externalPlan, externalPre, signed));
    windowsExternalBins = { arch: externalPlan.config.arch, files: externalPre };
  }
  if (nativeAssembly?.packageHook && !hasNativeTargetSpecificPrePackage(target, nativeAssembly.packageHook)) {
    const hookBinaries = packageHookBinaries(nativeAssembly.packageHook, root);
    await runCommand(nativeAssembly.packageHook, root);
    if (!opts.dryRun) writePackageHookSignedReceipt(root, hookBinaries);
    if (!opts.dryRun) {
      for (const { file, preSignSha256 } of hookBinaries) if (createHash("sha256").update(readFileSync(file)).digest("hex") !== preSignSha256) signedInPlace.add(file);
    }
  }
  if (nativeFinalizer) {
    nativeFinalization = await runNativeFinalizer({
      finalizer: nativeFinalizer,
      nativeAssembly,
      target,
      root,
      signedFiles: rawFiles,
    });
  }
} else if (opts.platform === "mac") {
  const sidecarPlan = await prepareMediaSidecar(root, { stage: runMacPhase("prepackage") && !signStored });
  const externalPlan = await prepareExternalBin(root, { stage: runMacPhase("prepackage") && !signStored });
  if (runMacPhase("prepackage")) await buildOrRestore();
  const signingEntries = macSigning.entries.map((entry) => ({ ...entry, file: resolveReleaseArtifactPath(root, entry.file) }));
  for (const { file } of signingEntries) await mustExist(file, `missing macOS Developer ID signing artifact: ${file}`);
  if (target.sign?.stageReceipt && !opts.dryRun) { try { assertStageReceiptGuard({ root, config: target.sign.stageReceipt, mode: "release" }); } catch (error) { fail(error.message); } }
  assertNoQaControlBinaries("macOS signing set", signingEntries.map(({ file }) => file), { requireBinary: true, prePack: true });
  if (target.notarize.app) {
    const stagedApp = resolveReleaseArtifactPath(root, target.notarize.app);
    await mustExist(stagedApp, `missing macOS app to be packed into the DMG: ${stagedApp}`);
    assertNoQaControlBinaries("macOS app staged for the DMG", [stagedApp], { requireBinary: true, prePack: true });
  }
  // The build half ends here, before the first signing action: what it built is stored unsigned and nothing is signed or notarized.
  if (opts.buildApp) await endBuildHalf({ sidecarPlan, externalPlan });
  if (runMacPhase("sign")) {
    await signMacos(signingEntries, root, "signing", macSigning.nestedCode, macSigning.nestedSigning);
    // Another team's app went in: read every program in the signed bundle, so one the signing missed fails before it ships.
    if (target.recipe?.helperApps && !opts.dryRun) {
      const app = signingEntries.find((entry) => /\.app\/?$/.test(entry.file));
      try { console.log(`right-release: ${checkSignedMacCode({ app: app.file, universal: target.recipe.universal, helpers: target.recipe.helperApps }).checked} program(s) in the signed app checked`); }
      catch (error) { fail(error.message); }
    }
    if (sidecarPlan && !opts.dryRun) {
      const app = signingEntries.find((entry) => /\.app\/?$/.test(entry.file));
      if (!app) fail("mediaSidecar on macOS needs an .app entry in sign.prePackageFiles");
      writeMediaSidecarReceipt(root, finishMacSidecar(sidecarPlan, app.file, root));
    }
    if (externalPlan && !opts.dryRun) {
      const app = signingEntries.find((entry) => /\.app\/?$/.test(entry.file));
      if (!app) fail("externalBin on macOS needs an .app entry in sign.prePackageFiles");
      writeExternalBinReceipt(root, finishMacExternalBin(externalPlan, app.file, root));
    }
    runMacPreSealBeforeNotarize(root);
    if (target.notarize.appBeforePackage) await notarizeAppBeforePackage(root);
  }
} else if (opts.platform === "android") {
  await runAndroidRelease({
    root, app: config.app ?? path.basename(root), target: androidTarget, dryRun: opts.dryRun,
    runGradle: (gradle, env) => runCommand(gradle, root, { env }),
    native: createNativeRunner({ cwd: root, env: process.env }),
    resolveArtifact: (declared) => resolveReleaseArtifactPath(root, declared),
    scanFiles: (label, files, scanOptions) => assertNoQaControlBinaries(label, files, scanOptions),
    receiptDir: path.resolve(process.env.RIGHT_RELEASE_STATE_ROOT ?? path.join(root, ".right-release", "receipts")),
    allowContentOnlyDevtools: devtoolsAllowance.mode === "content-only",
  });
} else if (opts.platform === "ios") {
  await runIosPackageRecipe({
    root, app: config.app ?? path.basename(root), spec: iosSpec, dryRun: opts.dryRun,
    native: createNativeRunner({ cwd: root, env: process.env }),
    receiptDir: path.resolve(process.env.RIGHT_RELEASE_STATE_ROOT ?? path.join(root, ".right-release", "receipts")),
    scanFiles: (label, files, scanOptions) => assertNoQaControlBinaries(label, files, scanOptions),
    ...(process.env.RIGHT_RELEASE_VAULT_STATE_ROOT ? { counterDir: path.join(path.resolve(process.env.RIGHT_RELEASE_VAULT_STATE_ROOT), "ios-build-numbers") } : {}),
  });
} else if (nativeAssembly) {
  if (nativeAssembly.packageHook) await runCommand(nativeAssembly.packageHook, root);
  if (nativeFinalizer) {
    nativeFinalization = await runNativeFinalizer({
      finalizer: nativeFinalizer,
      nativeAssembly,
      target,
      root,
      signedFiles: target.sign?.prePackageFiles ?? target.sign?.files ?? [],
    });
  }
}

assertNoQaControlBinaries("target.qaControlScan", (target.qaControlScan ?? []).map((p) => resolveReleaseArtifactPath(root, p)), { requireBinary: (target.qaControlScan ?? []).length > 0, prePack: true });

assertNoWebBundleMocksInFrontend("pre-package", { required: false });

if (opts.platform === "mac" && runMacPhase("package")) {
  const swiftDmg = swiftMacDmgPlan({ target, projectType: resolveProjectType({ appRoot: root, config, target }), appName: config.app ?? path.basename(root), resolve: (p) => resolveReleaseArtifactPath(root, p) });
  if (swiftDmg) {
    if (opts.dryRun) console.log(`dry-run: build DMG ${swiftDmg.out} from stapled app ${swiftDmg.app}, then sign it`);
    else await buildStapledSwiftMacDmg(swiftDmg, { allowContentOnlyDevtools: devtoolsAllowance.mode === "content-only", remove: (file) => rmSync(file, { force: true }), signDmg: (dmg) => signMacos([{ file: dmg, options: [] }], root, "dmg-signing") });
  }
}
// The package command runs makensis, which writes the uninstaller: the installer template has it signed by this release's signer.
if (opts.platform === "win") Object.assign(process.env, uninstallerSigningEnv());
if (command && (opts.platform !== "mac" || runMacPhase("package"))) await runCommand(signStored ? installerCommand(command) : command, root);
// The sign half compiles nothing: `build-app` read the web files where it built them, and the checkout it signs from may hold none.
assertNoWebBundleMocksInFrontend("post-package", { required: !opts.dryRun && !signStored });

for (const rel of target.artifacts ?? []) {
  await mustExist(resolveReleaseArtifactPath(root, rel), `missing release artifact: ${rel}`);
}

if (nativeFinalization) await completeNativeFinalization(nativeFinalization, { root, target, nativeAssembly });

// The files a config names are not all an installer carries: every member of a finished one is read before it is signed or goes further.
const builtInstallers = opts.platform !== "win" ? [] : nsisInstallersOf(target).map((p) => resolveReleaseArtifactPath(root, p));
const { signed: uninstallerSignedAtBuild, gap: uninstallerGap } = uninstallerProof(builtInstallers);
const installerContents = builtInstallers.map((installer) => {
  if (opts.dryRun) return console.log(`dry-run: open every member of ${path.basename(installer)}`);
  const requireUninstaller = /-before-nsis-v1$/.test(target.signingContract ?? "");
  try { return inspectNsisContents(installer, { isSigned: hasValidAuthenticode, checkUninstaller: (file) => verifyWindowsFiles([file]), requireUninstaller, uninstallerSignedAtBuild, uninstallerGap }); } catch (error) { return fail(error.message); }
});

if (opts.platform === "win" && target.signingContract === WINDOWS_PAYLOAD_SIGNING_CONTRACT) {
  const files = target.sign.files.map((p) => resolveReleaseArtifactPath(root, p));
  for (const file of files) await mustExist(file, `missing signing artifact: ${file}`);
  await verifyWindowsPayloadEmbedding({ root, target, files });
  await signWindows(files, "installer", root);
  if (target.postSign) await runCommands(target.postSign, root);
  if (target.updater?.artifacts?.length) {
    const updaterFiles = [...new Set(target.updater.artifacts.map((artifact) => resolveReleaseArtifactPath(root, artifact.file)))];
    await run("node", [SIGN_UPDATER, ...(opts.dryRun ? ["--dry-run"] : []), ...updaterFiles.flatMap((file) => ["--file", file])], root);
  }
}

if (opts.platform === "win" && target.signingContract === WINDOWS_NSIS_SIGNING_CONTRACT) {
  const files = target.sign.files.map((p) => resolveReleaseArtifactPath(root, p));
  for (const file of files) await mustExist(file, `missing signing artifact: ${file}`);
  await verifyWindowsEmbedding({ root, target, files, markers: bundleMarkerReceipts, externalBins: windowsExternalBins, identityFile: windowsIdentityFile });
  await signWindows(files, "installer", root);
  if (target.postSign) await runCommands(target.postSign, root);
  const updaterFiles = [...new Set((target.updater?.artifacts ?? []).map((artifact) => resolveReleaseArtifactPath(root, artifact.file)))];
  const updaterDisabled = winPackageUpdaterDisabled(config.targets?.win, target);
  if (!updaterFiles.length && !updaterDisabled) fail(`${config.app} win must declare updater.artifacts for post-code-signing minisign`);
  if (updaterFiles.length) await run("node", [SIGN_UPDATER, ...(opts.dryRun ? ["--dry-run"] : []), ...updaterFiles.flatMap((file) => ["--file", file])], root);
}

if (opts.platform === "win" && target.signingContract === WINDOWS_PORTABLE_SIGNING_CONTRACT && target.postSign) {
  await runCommands(target.postSign, root);
}

if (target.postSign && opts.platform !== "win" && (opts.platform !== "mac" || runMacPhase("post-sign"))) {
  await runCommands(target.postSign, root);
}

// SSOT 1.4 item 41: a release that the hardening scan will fail is not sent to Apple's notary first. On a Mac run that also
// hardens, the scan runs before notarizing (stapling adds only the ticket, which the scan does not read), and not again after.
let hardened = false;
async function runHardening() {
  hardened = true;
  const scanTargets = target.hardening ?? target.artifacts ?? [];
  if (scanTargets.length) {
    let hardeningEvidence = null;
    if (target.hardeningAllowances?.length) {
      const receiptRoot = path.resolve(root, ".right-release", "receipts");
      mkdirSync(receiptRoot, { recursive: true });
      hardeningEvidence = path.join(receiptRoot, opts.platform + "-hardening-evidence.json");
      materializeHardeningEvidence({ root, allowances: target.hardeningAllowances, outputPath: hardeningEvidence });
    }
    if (!opts.dryRun && !prePackScanned) fail("no pre-pack payload scan ran for this release (raw EXE, staged payload or .app); an installer cannot be scanned after packing");
    assertNoQaControlBinaries("hardening targets", scanTargets.map((p) => resolveReleaseArtifactPath(root, p)));
    await run("node", [
      HARDENING_SCAN,
      ...(hardeningEvidence ? ["--allow-evidence", hardeningEvidence] : []),
      ...scanTargets.map((p) => resolveReleaseArtifactPath(root, p)),
    ], root);
  }
}

if (opts.platform === "mac") {
  runMacPreSealBeforeNotarize(root);
  if (runMacPhase("harden")) await runHardening();
  const archive = resolveReleaseArtifactPath(root, target.notarize.file);
  await mustExist(archive, `missing macOS notarization archive: ${archive}`);
  await notarizeMacos(archive, root);
}

if (!hardened && (opts.platform !== "mac" || runMacPhase("harden"))) await runHardening();

// Last before this run's upload routes and the seal in build-release.mjs: nothing re-signed here leaves without the product's signature.
try {
  assertWindowsRunSigned({ platform: opts.platform, dryRun: opts.dryRun, signed: signedInPlace, storedInput, resolve: (declared) => resolveReleaseArtifactPath(root, declared) });
} catch (error) { fail(error.message); }

if (opts.upload && target.publish) {
  await runCommand(target.publish, root);
}

if (opts.upload && !target.publish) {
  for (const item of target.upload ?? []) {
    const file = resolveReleaseArtifactPath(root, item.file);
    await mustExist(file, `missing upload artifact: ${item.file}`);
    await run("node", [UPLOAD_LARGE, file, item.key, item.bucket ?? "public"], root);
  }
}

if (signStored) {
  console.log("right-release: no stale-artifact sweep in the sign half: it has no Cargo target and starts no cargo");
} else if (underGateStep(process.env)) {
  // `cargo sweep` deletes build output of toolchains that are no longer installed. Under a gate step the checkout's
  // `target` is a link into the gate's target folder, and what is kept there is the gate's to decide.
  console.log("right-release: no stale-artifact sweep under a gate step: the target folder is the gate's");
} else if (process.env.RIGHT_RELEASE_CACHE_MODE === "shared" && process.env.RIGHT_RELEASE_CACHE_OWNER === "rightkit-v2") {
  console.log("right-release: shared cache prune delegated to RightKit Cache V2");
} else {
  sweepStaleRustArtifacts();
}

console.log(`right-release: done (${Date.now() - started}ms)`);
releaseLock.release();

function usage(code, message) {
  if (message) console.error(`right-release: ${message}\n`);
  console.error("usage: right-release build --platform mac|win [--config right-release.config.json]   (build is tier-neutral; tier applies only to: right-release upload --release <id> --platform mac|win --tier patch|update)");
  process.exit(code);
}

function assertNoQaControlBinaries(label, files, { requireBinary = false, prePack = false } = {}) {
  if (opts.dryRun || files.length === 0) return;
  try {
    const stats = assertNoQaControl(files, label, { requireBinary, allowContentOnlyDevtools: devtoolsAllowance.mode === "content-only" });
    const unboundHere = unbound();
    assertNoReleaseSwitches({ binaryPaths: files, devtools: devtoolsAllowance, inventoryText: unboundHere ? undefined : releaseSwitchInventoryText ?? undefined, appForbid: unboundHere ? [] : config.releaseSwitches?.forbid ?? [], requireBinary: false, presenceAccepted: releasePresenceAccepted ?? [] }, `${label} (release switches)`);
    if (prePack && stats.binaries > 0) prePackScanned = true;
    for (const opaque of stats.opaque) {
      console.log(`right-release: ${label}: ${opaque.kind.toUpperCase()} payload is compressed and cannot be scanned (${opaque.file}); the raw payload was scanned before packing`);
    }
  } catch (error) {
    fail(error.message);
  }
}

function frontendDirs() { try { return frontendBundleDirs({ root, target }); } catch (error) { return fail(error.message); } }

function assertNoWebBundleMocksInFrontend(phase, { required }) {
  const dirs = frontendDirs() ?? [];
  const present = dirs.filter((dir) => existsSync(dir));
  if (!required && present.length === 0) return;
  if (dirs.length === 0) return;
  try {
    const { files } = assertNoWebBundleMocks(required ? dirs : present, `${phase} frontend bundle`, { requireFiles: true });
    console.log(`right-release: ${phase} frontend bundle: ${files} web file(s) scanned, no browser-QA mock marker`);
  } catch (error) { fail(error.message); }
}

function artifactContext() {
  artifactPathContext ??= splitArtifactContext({
    cwd: root, env: process.env, nativeLayout, config, target: config.targets?.[opts.platform],
    ...(workerSource?.mode === "snapshot" ? { snapshotRoot: workerSource.snapshot } : {}),
  });
  return artifactPathContext;
}

function resolveReleaseArtifactPath(root, declared) {
  try { return resolveArtifactPath(declared, artifactContext()); }
  catch (error) { if (error instanceof ArtifactPathError) fail(error.message); throw error; }
}

function resolveDeclaredPath(root, declared) {
  const context = artifactContext();
  return context.mode === "split" ? resolveReleaseArtifactPath(root, declared) : path.resolve(root, declared);
}

function fail(message) {
  printProblems();
  console.error(`right-release: ${message}`);
  if (opts.doctor) console.error("right-release: doctor stopped here: this problem prevents the checks after it from running; fix it and run the doctor again to see the rest");
  process.exit(1);
}

function git(cwd, runArgs) {
  const result = spawnSync("git", runArgs, { cwd, encoding: "utf8", windowsHide: true });
  if (result.status !== 0) fail(`git ${runArgs.join(" ")} failed: ${(result.stderr ?? result.stdout ?? "").trim()}`);
  return result.stdout.trim();
}

function assertSharedSccachePrerequisite() {
  if (!sccacheRequired(process.env.RIGHT_RELEASE_CACHE_MODE, process.env)) return null;
  const result = spawnSync("sccache", ["--version"], { encoding: "utf8", windowsHide: true });
  const output = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
  const version = output.match(/\b(\d+)\.(\d+)\.(\d+)\b/);
  const valid = result.status === 0 && version && isAtLeastVersion(version.slice(1).map(Number), [0, 15, 0]);
  if (!valid) fail(sccacheRefusal(version?.[0]));
  return version[0];
}

function isAtLeastVersion(actual, minimum) {
  for (let index = 0; index < minimum.length; index += 1) {
    if (actual[index] !== minimum[index]) return actual[index] > minimum[index];
  }
  return true;
}

async function mustExist(file, message) {
  if (opts.dryRun) return;
  await access(file).catch(() => fail(message));
}

async function runNativeFinalizer({ finalizer, nativeAssembly, target, root, signedFiles }) {
  if (!finalizer?.cmd) fail(`${config.app} ${opts.platform} nativeAssembly.finalizer must declare a command`);
  const signedArtifacts = nativeSignedArtifacts(signedFiles, root);
  const packageIdentity = nativePackageIdentity({ nativeAssembly, target });
  const provenance = mintNativeProvenance({
    app: config.app,
    version: config.version,
    platform: opts.platform,
    architecture: target.selectedArchitecture ?? target.architecture ?? nativeAssembly?.architecture ?? process.arch,
    targetTriple: target.cargoTarget ?? target.targetTriple ?? target.rustTarget,
    signedArtifacts,
    packageIdentity,
  });
  const outputPath = nativeFinalizerOutputPath({ finalizer, target, root });
  const finalizerCommand = {
    ...finalizer,
    args: finalizer.args.map((arg) => expandFinalizerToken(arg, { provenance, outputPath, packageIdentity })),
  };
  if (!opts.dryRun) rmSync(outputPath, { force: true });
  const stdout = await runCommand(finalizerCommand, root, {
    captureStdout: true,
    env: {
      RIGHT_RELEASE_NATIVE_PROVENANCE: provenance,
      RIGHT_RELEASE_NATIVE_FINALIZATION_RECEIPT: outputPath,
      RIGHT_RELEASE_NATIVE_PACKAGE_IDENTITY: JSON.stringify(packageIdentity),
      RIGHT_RELEASE_NATIVE_SIGNED_ARTIFACTS: JSON.stringify(signedArtifacts),
    },
  });
  if (opts.dryRun) return { outputPath, provenance, signedArtifacts, packageIdentity, output: null };

  let output = null;
  if (existsSync(outputPath)) {
    try { output = JSON.parse(readFileSync(outputPath, "utf8")); } catch (error) { fail(`native finalizer output is not valid JSON: ${outputPath}: ${error.message}`); }
  } else if (stdout?.trim()) {
    try { output = JSON.parse(stdout); } catch { fail(`native finalizer output missing: ${outputPath}`); }
  } else {
    fail(`native finalizer output missing: ${outputPath}`);
  }
  output = enrichNativeFinalizerOutput(output, root);
  try {
    output = validateNativeFinalizationOutput(output, { expectedProvenance: provenance });
  } catch (error) {
    fail(`invalid native finalizer output: ${error.message}`);
  }
  return { outputPath, provenance, signedArtifacts, packageIdentity, output };
}

function enrichNativeFinalizerOutput(output, root) {
  if (output?.provenance) return output;
  if (output?.runtime?.provenance) return { ...output, provenance: output.runtime.provenance };
  if (!output?.output) return output;
  const manifestPath = path.join(path.resolve(root, output.output), "share", "legion", "release.json");
  if (!existsSync(manifestPath)) return output;
  try {
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
    const provenance = manifest.runtime?.provenance;
    if (provenance) return { ...output, provenance };
  } catch {
    return output;
  }
  return output;
}

async function completeNativeFinalization(finalization, { root, target, nativeAssembly }) {
  if (opts.dryRun) {
    console.log(`dry-run: native finalization receipt binds archive identity at ${finalization.outputPath}`);
    return;
  }
  const archivePath = nativeArchiveCandidates({ root, target, nativeAssembly }).find((file) => existsSync(file));
  if (!archivePath) fail(`${config.app} ${opts.platform} native finalization cannot find final archive`);
  let receipt;
  try {
    receipt = createNativeFinalizationReceipt({
      app: config.app,
      version: config.version,
      platform: opts.platform,
      architecture: target.selectedArchitecture ?? target.architecture ?? nativeAssembly?.architecture ?? process.arch,
      targetTriple: target.cargoTarget ?? target.targetTriple ?? target.rustTarget,
      signedArtifacts: finalization.signedArtifacts,
      packageIdentity: finalization.packageIdentity,
      archivePath,
      finalizerOutput: finalization.output,
      root,
    });
  } catch (error) {
    fail(`native finalization archive binding failed: ${error.message}`);
  }
  mkdirSync(path.dirname(finalization.outputPath), { recursive: true });
  writeFileSync(finalization.outputPath, `${JSON.stringify(receipt, null, 2)}\n`);
  console.log(`right-release: native finalization verified ${receipt.provenance} archive=${receipt.archiveSha256}`);
}

function nativeSignedArtifacts(files, root) {
  const values = Array.isArray(files) ? files : [];
  return values.map((value) => {
    const declared = typeof value === "string" ? value : value?.path ?? value?.file;
    if (!declared) fail("native finalizer signed artifact path is missing");
    const absolute = resolveDeclaredPath(root, declared);
    const evidencePath = () => { const relative = path.relative(root, absolute).replaceAll("\\", "/"); return relative.startsWith("..") ? absolute.replaceAll("\\", "/") : relative; };
    if (opts.dryRun) return { path: evidencePath() };
    if (!existsSync(absolute)) fail(`native finalizer signed artifact missing: ${absolute}`);
    return {
      path: evidencePath(),
      sha256: createHash("sha256").update(readFileSync(absolute)).digest("hex"),
      sizeBytes: readFileSync(absolute).length,
    };
  });
}

function nativePackageIdentity({ nativeAssembly, target }) {
  const declared = nativeAssembly?.packageIdentity ?? target.packageIdentity;
  if (declared) return canonicalPackageIdentity(declared);
  const artifacts = [
    ...(target.artifacts ?? []),
    ...(target.installer?.artifacts ?? []).map((artifact) => artifact.file),
    ...(target.updater?.artifacts ?? []).map((artifact) => artifact.file),
  ].filter(Boolean);
  return canonicalPackageIdentity({
    kind: target.packageKind ?? "release",
    platform: opts.platform,
    architecture: target.selectedArchitecture ?? target.architecture ?? nativeAssembly?.architecture ?? process.arch,
    ...(artifacts.length ? { artifacts } : {}),
  });
}

function nativeArchiveCandidates({ root, target, nativeAssembly }) {
  const declared = [
    nativeAssembly?.archive,
    nativeAssembly?.archivePath,
    nativeAssembly?.packageIdentity?.path,
    target.archive,
    target.archivePath,
    ...(target.artifacts ?? []),
    ...(target.installer?.artifacts ?? []).map((artifact) => artifact.file),
    ...(target.updater?.artifacts ?? []).map((artifact) => artifact.file),
  ].filter((value) => typeof value === "string" && value.trim());
  return [...new Set(declared.map((value) => resolveDeclaredPath(root, value)))];
}

function nativeFinalizerOutputPath({ finalizer, target, root }) {
  const declared = finalizer.output
    ?? target.evidence?.provenance
    ?? target.provenance
    ?? `.right-release/receipts/native-finalization-${opts.platform}.json`;
  return path.resolve(root, declared);
}

function expandFinalizerToken(value, { provenance, outputPath, packageIdentity }) {
  const replacements = {
    "{{provenance}}": provenance,
    "{provenance}": provenance,
    "${RIGHT_RELEASE_NATIVE_PROVENANCE}": provenance,
    "$RIGHT_RELEASE_NATIVE_PROVENANCE": provenance,
    "{{receipt}}": outputPath,
    "{receipt}": outputPath,
    "${RIGHT_RELEASE_NATIVE_FINALIZATION_RECEIPT}": outputPath,
    "$RIGHT_RELEASE_NATIVE_FINALIZATION_RECEIPT": outputPath,
    "{{packageIdentity}}": JSON.stringify(packageIdentity),
    "{packageIdentity}": JSON.stringify(packageIdentity),
  };
  return Object.entries(replacements).reduce((result, [token, replacement]) => result.replaceAll(token, replacement), String(value));
}

function hasNativeTargetSpecificPrePackage(target, packageHook) {
  if (!target?.prePackage || !packageHook || target.prePackage.cmd !== packageHook.cmd) return false;
  const args = target.prePackage.args ?? [];
  return args.some((arg) => ["--platform", "--architecture", "--target", "--out"].includes(arg));
}

// The sign half's input: the receipt `right-release package` wrote after it copied the stored app out of the gate's store and checked
// every file against the gate's reply, and the unsigned-app.json inside that verified copy.
function loadStoredInput() {
  let receipt;
  let document;
  try {
    receipt = readStoredAppReceipt(process.env[STORED_APP_ENV]);
    // The receipt does not vouch for itself: it must be for this checkout's commit, and the gate is asked again for what it stored.
    const commit = workerSource ? workerSource.commit : git(root, ["rev-parse", "HEAD"]);
    if (receipt.commit !== commit) throw new Error(`the receipt is for ${receipt.commit}, not this checkout's commit ${commit}`);
    const again = selectStoredApp(readGateStored({ commit, to: "build", repo: git(root, ["rev-parse", "--show-toplevel"]) }), { commit });
    const listed = Object.fromEntries(Object.entries(again.files).map(([rel, value]) => [rel.slice(STORE_OUTPUT.length + 1), value]));
    const drift = compareDigests(listed, receipt.expected);
    if (!digestsAgree(drift)) throw new Error(`the receipt does not list what the gate stored for ${commit} (${describeDiff(drift)})`);
    document = readStoredAppDocument(again, { platform: opts.platform, app: config.app, version: config.version }, { root: receipt.workDir });
    verifyLockfileDigestForSeal({ ...lockSource(commit), lockfiles: document.lockfiles });
  } catch (error) { fail(`the stored unsigned app cannot be read (${error.message}); run it through \`right-release package\`, which takes it from the gate's store`); }
  // Before anything is restored, patched or signed: the installer step reads resources from this checkout, not from the store.
  // config.targets.win is the target as declared; the expanded one no longer says winPackage.
  if (opts.platform === "win" && config.targets?.win?.winPackage) {
    try { assertStoredResources({ document, actual: windowsResourceDigests({ appRoot: root, target: config.targets.win }) }); } catch (error) { fail(error.message); }
  }
  return { receipt, document };
}

function restoreStoredApp({ receipt, document }) {
  // The copy was verified when it was made; it is checked again here so nothing between that moment and the first signature can change it.
  const diff = compareDigests(receipt.expected, treeDigests(path.join(receipt.workDir, STORE_OUTPUT)));
  if (!digestsAgree(diff)) fail(`the verified copy of the stored app changed before it was signed (${describeDiff(diff)}); nothing was signed`);
  try {
    const restored = restoreUnsignedApp({ workDir: receipt.workDir, document, expected: receipt.expected, resolve: (declared) => resolveReleaseArtifactPath(root, declared) });
    for (const item of restored) console.log(`right-release: restored the gate's unsigned ${item.role} to ${item.restoreTo}`);
  } catch (error) { fail(error.message); }
}

function toolOutput(cmd, runArgs) {
  const result = spawnSync(cmd, runArgs, { cwd: root, encoding: "utf8", windowsHide: true, shell: process.platform === "win32" });
  return result.status === 0 ? String(result.stdout ?? "").trim() : null;
}

// The build of a split target happens in one place: the sign half puts the verified unsigned app where the build would have left it,
// the build half (a gate step) runs the build, and the worker run any other way refuses.
async function buildOrRestore() {
  if (signStored) restoreStoredApp(storedInput);
  else if (!opts.buildApp && !opts.dryRun && isSplitTarget(opts.platform, config)) fail("this target is built by the gate's `right-release build-app` step and signed by `right-release package`; the worker does not build it");
  else await runCommand(target.prePackage, root);
}

// In the sign half the Windows installer step (`tauri bundle`) is told where the restored EXE is, whatever Cargo setting the host has.
function installerCommand(command) {
  if (opts.platform !== "win" || target.recipe?.kind !== "winPackage" || !command || typeof command !== "object") return command;
  const triple = splitTriples("win", config, { winDefault: WIN_PACKAGE_DEFAULT_TRIPLE })[0];
  let dir;
  try { dir = bundleTargetDir(resolveReleaseArtifactPath(root, target.sign.prePackageFiles[0]), triple); } catch (error) { fail(error.message); }
  return { ...command, env: { ...(command.env ?? {}), CARGO_TARGET_DIR: dir } };
}

async function endBuildHalf(plans) {
  await finishBuildApp(plans);
  releaseLock.release();
  process.exit(0);
}

// The build half's last act: copy the unsigned payload into `$GATE_TARGET_DIR/app` with unsigned-app.json. The gate stores that folder.
async function finishBuildApp({ sidecarPlan, externalPlan }) {
  assertNoWebBundleMocksInFrontend("built", { required: true });
  if (opts.dryRun) { console.log("dry-run: would write the unsigned app and unsigned-app.json to $GATE_TARGET_DIR/app"); return; }
  // The paths the sign half will have: the same target expanded as a plain checkout expands it, with no Cargo target setting.
  let declaredTarget;
  try { declaredTarget = expandPackageRecipeTarget(config.targets[opts.platform], { platform: opts.platform, appRoot: root, config, env: {}, resolveTargetRoot: (manifest) => path.join(path.dirname(manifest), "target") }); } catch (error) { fail(`${config.app ?? "app"} ${opts.platform} ${error.message}`); }
  // A declared windows.identity is built by the build (right-release windows-identity) and bundled by the installer step: it is carried too.
  const identity = opts.platform === "win" ? declaredWindowsIdentity(config) : null;
  if (identity) {
    const msix = path.join(root, identity.out, identity.package);
    if (!existsSync(msix) || !statSync(msix).isFile() || !statSync(msix).size) fail(`windows.identity produced no MSIX: ${msix}`);
  }
  const payload = collectPayload({
    platform: opts.platform, root, declared: declaredTarget, expanded: target, resolve: (declared) => resolveReleaseArtifactPath(root, declared),
    plans: [{ kind: "sidecar", files: sidecarPlan?.files }, { kind: "externalBin", files: externalPlan?.files }],
    assembly: config.assembly?.[opts.platform] ?? null,
    identityFiles: identity ? [identity.out] : [],
  });
  const triples = splitTriples(opts.platform, config, { macTriple: macPackageTriple, winDefault: WIN_PACKAGE_DEFAULT_TRIPLE });
  const unstaged = triples.flatMap((triple) => unstagedSidecars({ appRoot: root, manifest: config.sidecars, target: triple }));
  if (unstaged.length) fail(`the config declares sidecars that no build step staged, so the app would ship without them: ${unstaged.join(", ")}; set macPackage.stageSidecars, or run \`right-release stage-sidecar\` in winPackage.prepare`);
  // An assembled app names every file it takes, and its assembly fails on a missing one.
  const left = config.assembly?.[opts.platform] ? [] : sidecarsMissingFromApp({ platform: opts.platform, payload, manifest: config.sidecars, targets: triples });
  if (left.length) fail(`the finished ${opts.platform} app does not hold the sidecars its config declares: ${left.join(", ")}; list them in ${opts.platform === "mac" ? "the Tauri bundle's externalBin" : "sign.stageReceipt, so that the installer is made with them"}`);
  const commit = process.env.GATE_COMMIT;
  let resources;
  try { resources = opts.platform === "win" ? windowsResourceDigests({ appRoot: root, target: config.targets.win }) : null; } catch (error) { fail(error.message); }
  const document = unsignedAppDocument({
    app: config.app, version: config.version, platform: opts.platform, triples, commit, payload,
    lockfiles: verifyLockfileDigestForSeal({ ...lockSource(commit), lockfiles: buildLocks }),
    tools: collectBuildAppTools({ projectType: resolveProjectType({ appRoot: root, config, target }), packageManager: config.packageManager ?? "pnpm", toolOutput }),
    featureTree: normalizeTree(releaseTreeText, [sourceTop()]),
    resources,
  });
  const written = writeUnsignedApp({ outDir: buildAppOutDir(process.env), document, sources: new Map(payload.map((entry) => [entry.store, entry.source])) });
  console.log(`right-release: build-app wrote the unsigned ${opts.platform} app (${payload.map((entry) => `${entry.role} ${entry.store}`).join(", ")}) and ${written}`);
}

function runMacPreSealBeforeNotarize(root) {
  if (macPreSealRan || !target?.preSeal || opts.dryRun) return;
  macPreSealRan = true;
  const cmd = target.preSeal.cmd;
  if (typeof cmd !== "string" || !cmd.trim()) fail("release preSeal check must declare a command");
  const args = Array.isArray(target.preSeal.args) ? target.preSeal.args.map(String) : [];
  const cwd = path.resolve(root, target.preSeal.cwd ?? ".");
  const r = spawnSync(cmd, args, {
    cwd,
    env: {
      ...process.env,
      RIGHT_RELEASE_PLATFORM: opts.platform,
      ...(process.env.RIGHT_RELEASE_RELEASE_ID ? { RIGHT_RELEASE_RELEASE_ID: process.env.RIGHT_RELEASE_RELEASE_ID } : {}),
    },
    stdio: "inherit",
    windowsHide: true,
    shell: false,
  });
  if (r.status !== 0) fail(`release preSeal check failed: ${cmd} ${args.join(" ")}`);
}

function sweepStaleRustArtifacts() {
  if (!nativeLayout) return;
  const candidates = [...new Set([root, workdir, nativeLayout.manifestDir, nativeLayout.workspaceRoot])];
  const projects = candidates.filter((dir) => existsSync(path.join(dir, "target")));
  for (const dir of projects) {
    if (opts.dryRun) {
      console.log(`dry-run: cargo sweep --installed ${dir}`);
      continue;
    }
    try {
      const result = spawnSync("cargo", ["sweep", "--installed", dir], { stdio: "inherit" });
      if (result.status !== 0) {
        console.log("right-release: stale-artifact sweep skipped (install with: cargo install cargo-sweep)");
        return;
      }
    } catch {
      console.log("right-release: stale-artifact sweep skipped (install with: cargo install cargo-sweep)");
      return;
    }
  }
}

async function runInstall(pm, cwd) {
  if (pm === "pnpm") { const t = buildLaunch("pnpm", ["install", "--frozen-lockfile"], { cwd, exists: existsSync }); await run(t.command, t.args, cwd, t.env ?? {}, { install: true }); }
  else if (pm === "npm") { const t = buildLaunch("npm", ["ci"], { cwd, exists: existsSync }); await run(t.command, t.args, cwd, t.env ?? {}, { install: true }); }
  else fail(`unsupported package manager: ${pm}`);
}

async function runPackageScript(pm, script, cwd, options = {}) {
  if (script === false) return null;
  const target = buildLaunch(pm, ["run", script], { cwd, exists: existsSync });
  const output = await run(target.command, target.args, cwd, target.env ?? {}, options.captureStdout ? { captureStdout: true } : {});
  if (!options.captureStdout || opts.dryRun) return null;
  if (output) process.stdout.write(output);
  return output;
}

function commandList(value) {
  if (value == null) return [];
  return Array.isArray(value) ? value : [value];
}

// The gate starts the package build while its compile stage still runs: everything above (admission record, preflight,
// prebuild gates, the release lock) reads only the commit's sources, and nothing below runs until the gate writes "go"
// with the environment its compile stage produced. "stop", or the gate's process gone, ends this build before it built anything.
async function awaitStartBarrier(env = process.env) {
  if (!startBarrierOf(env)) return;
  console.log(PARKED_LINE);
  const answer = await awaitStartBarrierFile({ env });
  if (!answer.go) fail(answer.reason);
  console.log(RELEASED_LINE);
  Object.assign(env, answer.env);
  delete env[START_BARRIER_ENV];
  delete env[START_BARRIER_PID_ENV];
  const owed = env.RIGHT_RELEASE_NODE_MODULES_OWED;
  delete env.RIGHT_RELEASE_NODE_MODULES_OWED;
  if (owed && !existsSync(path.join(owed, "node_modules"))) fail(`the gate's snapshot at ${owed} has no node_modules: the gate installs them before the package stage; nothing is installed here (rightkit#1443)`);
}

async function runCommands(value, root, options) {
  for (const command of commandList(value)) await runCommand(command, root, options);
}

async function runCommand(command, root, { env = {}, captureStdout = false } = {}) {
  const cwd = path.resolve(root, command.cwd ?? ".");
  const nativeCommand = nativeToolOf(command.cmd) !== null;
  const { [NATIVE_SIGNING_FILE_ENV]: signingFile, ...dynamicEnv } = env;
  const commandEnvironment = { ...(await commandEnv(command, root)), ...(nativeCommand ? dynamicEnv : env) };
  const assembles = (command.args ?? []).map(String).includes("assemble-app");
  const buildNumber = assembles && /^[1-9][0-9]*$/.test(process.env.RIGHT_BUILD_NUMBER ?? "") ? { RIGHT_BUILD_NUMBER: process.env.RIGHT_BUILD_NUMBER } : {};
  const stepEnv = Object.keys(buildNumber).length ? { ...(command.env ?? {}), ...buildNumber } : command.env;
  const target = buildLaunch(command.cmd, command.args ?? [], { env: { ...process.env, ...commandEnvironment }, stepEnv, cwd, exists: existsSync, ...(nativeCommand && signingFile ? { signingFile } : {}) });
  return run(target.command, target.args, cwd, { ...commandEnvironment, ...(target.env ?? {}) }, {
    ...command,
    captureStdout,
    timeoutMs: commandTimeoutMs(command),
  });
}

function commandTimeoutMs(command) {
  if (Object.hasOwn(command, "timeoutMs")) return command.timeoutMs;
  const tokens = [command.cmd, ...(command.args ?? [])].map((value) => String(value));
  return command.notarize === true || command.notarization === true || tokens.some((value) => /notari[sz]/i.test(value))
    ? DEFAULT_NOTARIZATION_TIMEOUT_MS
    : undefined;
}

async function validateHostedWorkflowFiles(root, appName, hostedWorkflows, artifacts = []) {
  const workflowDir = path.join(root, ".github", "workflows");
  if (!existsSync(workflowDir)) return;
  const workflows = (await readdir(workflowDir)).sort();
  if (workflows.length) await validateHostedWorkflows(root, appName, workflows, hostedWorkflows, artifacts);
}

function validatePackageManagerPin(pkg, appName) {
  if (pkg.packageManager !== RIGHTKIT_VERSIONS.packageManager) {
    throw new ReleaseRefusal(`${appName} packageManager must be ${RIGHTKIT_VERSIONS.packageManager}, got ${pkg.packageManager ?? "<missing>"}`, "package-manager");
  }
}

function validateNoParentWorkspaceScripts(pkg, appName) {
  const scripts = JSON.stringify(pkg.scripts ?? {});
  if (scripts.includes("../tools/right-release") || scripts.includes("../rightkit/packages/release")) {
    throw new ReleaseRefusal(`${appName} package.json must call the right-release bin, not parent-workspace release source`, "package-workspace-scripts");
  }
}

function validateRightKitPinSpecs(pkg, appName) {
  const found = [];
  const rightKitDeps = { ...(pkg.dependencies ?? {}), ...(pkg.devDependencies ?? {}) };
  for (const [name, specifier] of Object.entries(rightKitDeps).filter(([name]) => name.startsWith("@rightkit/"))) {
    // RightKit's own test app links the packages of its checkout (in-repo-app.mjs); a seal made from them is a test seal.
    if (isInRepoPackageLink(inRepoSources, { appRoot: root, name, specifier })) continue;
    if (FORBIDDEN_RIGHTKIT_SPEC.test(String(specifier))) {
      found.push(`${appName} ${name} must come from the published npm package, not ${specifier}`);
      continue;
    }
    const allowed = RIGHTKIT_ALLOWED.get(name);
    if (allowed && !rightKitVerifiedNpm.get(name)?.has(specifier) && !rightKitVersionAllowed(allowed, specifier)) {
      found.push(`${appName} ${name} must be one of ${[...allowed].join(", ")}, got ${specifier}`);
    }
  }
  if (found.length) throw new ReleaseRefusal(found.join("\n"), "rightkit-pin-specs", found);
}

function validateRightKitReleaseSupported(pkg, appName) {
  const releaseAllowed = RIGHTKIT_ALLOWED.get("@rightkit/release");
  const releaseSpecifier = pkg.devDependencies?.["@rightkit/release"];
  if (isInRepoPackageLink(inRepoSources, { appRoot: root, name: "@rightkit/release", specifier: releaseSpecifier })) return;
  if (!releaseAllowed || !(rightKitVerifiedNpm.get("@rightkit/release")?.has(releaseSpecifier) || rightKitVersionAllowed(releaseAllowed, releaseSpecifier))) {
    throw new ReleaseRefusal(`${appName} must depend on a supported @rightkit/release version in devDependencies`, "rightkit-release-supported");
  }
}

function workflowTriggerBlocks(source) {
  const lines = source.split("\n");
  const blocks = [];
  for (let index = 0; index < lines.length; index += 1) {
    if (!/^(?:on|"on"|'on')[ \t]*:/.test(lines[index])) continue;
    let end = index + 1;
    while (end < lines.length && (lines[end] === "" || /^[\s#]/.test(lines[end]))) end += 1;
    blocks.push(lines.slice(index, end).join("\n"));
  }
  return blocks;
}

function workflowJobAt(source, index) {
  const marker = "\njobs:\n";
  const jobsAt = source.indexOf(marker);
  if (jobsAt < 0) return null;
  const bodyStart = jobsAt + marker.length;
  const unindented = /^[^\s#]/m.exec(source.slice(bodyStart));
  const bodyEnd = unindented ? bodyStart + unindented.index : source.length;
  if (index < bodyStart || index >= bodyEnd) return null;
  let job = null;
  for (const header of source.slice(bodyStart, bodyEnd).matchAll(/^ {2}(?![\s#])([^\n]*)$/gm)) {
    const start = bodyStart + header.index;
    if (start > index) break;
    const key = /^(?:"([^"\n]*)"|'([^'\n]*)'|([^\s:"'][^\s:]*))[ \t]*:/.exec(header[1]);
    job = { name: key ? (key[1] ?? key[2] ?? key[3]) : header[1], start };
  }
  return job;
}

// Reads only the managed layout, two spaces a level; a trigger written in any other way counts as a hand start without the inputs.
function startsOnlyInGateShape(blocks) {
  if (blocks.length !== 1) return false;
  const [head, ...rest] = blocks[0].split("\n");
  const lines = rest.filter((line) => !/^[ \t]*(?:#.*)?$/.test(line));
  const inline = /^on: (?:\[([a-z_, ]+)\]|([a-z_]+))$/.exec(head);
  if (inline) return lines.length === 0 && !(inline[1] ?? inline[2]).split(/[, ]+/).includes("workflow_dispatch");
  if (head !== "on:") return false;
  const under = (from, indent) => {
    const end = lines.findIndex((line, index) => index >= from && !line.startsWith(indent));
    return lines.slice(from, end < 0 ? lines.length : end);
  };
  if (lines.some((line) => !/^  (?: |[a-z_]+:)/.test(line))) return false;
  const at = lines.findIndex((line) => line.startsWith("  workflow_dispatch:"));
  if (at < 0) return true;
  if (lines[at] !== "  workflow_dispatch:" || lines[at + 1] !== "    inputs:") return false;
  const inputs = under(at + 2, "      ");
  return ["expected_sha", "expected_tree"].every((name) => {
    const from = inputs.indexOf(`      ${name}:`);
    if (from < 0) return false;
    const end = inputs.findIndex((line, index) => index > from && /^ {6}\S/.test(line));
    return inputs.slice(from + 1, end < 0 ? inputs.length : end).includes("        required: true");
  });
}

function swiftPrivateSecretRefusal({ source, workflow, manifest, lanes, name, index }) {
  const refuse = (reason) => `secrets.${name}: ${reason}`;
  const entries = manifest?.swift?.privatePackages;
  const declared = Array.isArray(entries)
    && entries.length > 0
    && entries.every((entry) => typeof entry?.secret === "string" && /^[A-Za-z_][A-Za-z0-9_]{0,99}$/.test(entry.secret) && !/^github_/i.test(entry.secret));
  if (!declared || !entries.some((entry) => entry.secret === name)) {
    return refuse(Array.isArray(entries) && entries.length > 0
      ? "not an allowed release secret and not declared in .rightgit.json swift.privatePackages"
      : "not an allowed release secret for this workflow");
  }
  const publishSecrets = manifest?.candidate?.releaseChain?.publishSecrets;
  const reserved = new Set([...APPLE_RELEASE_SECRETS, ...PACKAGE_MANAGER_PUBLISH_SECRETS, ...(Array.isArray(publishSecrets) ? publishSecrets : [])]);
  const collisions = entries.map((entry) => entry.secret).filter((secret) => reserved.has(secret));
  if (collisions.length > 0) {
    return refuse(`.rightgit.json swift.privatePackages declares a signing or publishing secret name (${collisions.join(", ")})`);
  }
  const jobs = SWIFT_PRIVATE_JOBS.get(workflow);
  if (!jobs) return refuse(`swift.privatePackages credentials are never rendered into ${workflow}`);
  const lane = workflow.replace(/\.yml$/, "");
  if (!lanes.includes(lane)) return refuse(`lane ${lane} is not listed in .rightgit.json`);
  const triggerBlocks = workflowTriggerBlocks(source);
  if (triggerBlocks.length === 0) return refuse(`${workflow} has no on: block to check its triggers`);
  const untrusted = /\b(pull_request_target|workflow_run)\b/.exec(triggerBlocks.join("\n"));
  if (untrusted) return refuse(`${workflow} is triggered by ${untrusted[1]}`);
  if (SWIFT_PRIVATE_GATE_START_WORKFLOWS.has(workflow) && !startsOnlyInGateShape(triggerBlocks)) {
    return refuse(`${workflow} has a workflow_dispatch trigger without the gate's required inputs expected_sha and expected_tree`);
  }
  const job = workflowJobAt(source, index);
  if (!job) return refuse(`reference sits outside every job of ${workflow}`);
  const rule = jobs.get(job.name);
  if (!rule) return refuse(`job '${job.name}' of ${workflow} may not hold the swift.privatePackages credential (allowed: ${[...jobs.keys()].join(", ")})`);
  if (!rule.allows(manifest)) return refuse(`job '${job.name}' of ${workflow} is rendered only for ${rule.only}`);
  const lineStart = source.lastIndexOf("\n", index) + 1;
  const lineEnd = source.indexOf("\n", index);
  const line = source.slice(lineStart, lineEnd < 0 ? source.length : lineEnd);
  const envLine = /^ {10}RIGHT_GIT_PRIVATE_TOKEN_(0|[1-9]\d*): \$\{\{ secrets\.([A-Za-z0-9_]+) \}\}$/.exec(line);
  if (!envLine || envLine[2] !== name || entries[Number(envLine[1])]?.secret !== name) {
    return refuse("not a RIGHT_GIT_PRIVATE_TOKEN_<n> env line naming entry <n> of swift.privatePackages");
  }
  const beforeLine = source.slice(job.start, lineStart);
  const owner = [...beforeLine.matchAll(/^ {6}- [^\n]*$/gm)].at(-1);
  const ownerName = /^ {6}- name: (.+)$/.exec(owner?.[0] ?? "")?.[1];
  const sinceOwner = owner ? beforeLine.slice(owner.index).split("\n") : [];
  let header = sinceOwner.length - 1;
  while (header >= 0 && (sinceOwner[header] === "" || /^ {10}/.test(sinceOwner[header]))) header -= 1;
  if (!SWIFT_PRIVATE_STEP_NAMES.has(ownerName) || sinceOwner[header] !== "        env:") {
    return refuse('not in the env of the "Configure private Swift package access" or "Remove private Swift package access" step');
  }
  return null;
}

function signExistingRefusal(source) {
  const jobsAt = source.indexOf("\njobs:\n");
  if (jobsAt < 0) return "it declares no jobs";
  const head = source.slice(0, jobsAt + 1);
  const jobs = source.slice(jobsAt + 7);
  const onBlock = /^on:\n((?:[ \t]+[^\n]*\n|\n)*)/m.exec(head)?.[1] ?? "";
  const triggers = [...onBlock.matchAll(/^  ([A-Za-z_]+):/gm)].map((match) => match[1]);
  if (triggers.length !== 1 || triggers[0] !== "workflow_dispatch") return "it must be triggered by workflow_dispatch only";
  if (!/^permissions:\n  contents: read\n  actions: read\n(?!  )/m.test(head)) return "workflow permissions must be exactly contents: read and actions: read";
  const names = [...jobs.matchAll(/^  ([A-Za-z0-9_-]+):[ \t]*$/gm)].map((match) => match[1]);
  if (names.join(",") !== "private-repo-guard,sign-existing") return `jobs must be exactly private-repo-guard and sign-existing, got ${names.join(", ") || "none"}`;
  const marker = "\n  sign-existing:\n";
  const guard = jobs.slice(0, jobs.indexOf(marker) + 1).replace("    runs-on: ubuntu-24.04\n    timeout-minutes: 2\n", "    runs-on: ubuntu-24.04\n");
  if (!guard.startsWith(SIGN_EXISTING_GUARD) || guard.length !== SIGN_EXISTING_GUARD.length + (guard.endsWith("\n\n") ? 1 : 0)) return "the private-repo-guard job is not the managed guard";
  const sign = jobs.slice(jobs.indexOf(marker) + marker.length);
  if (!SIGN_EXISTING_JOB_HEAD.test(sign)) return "the sign-existing job must need only private-repo-guard, run only for workflow_dispatch on the default branch in an environment on a macOS runner, with job permissions exactly contents: read and actions: read";
  const secrets = [...source.matchAll(/\bsecrets\.([A-Z0-9_]+)/gi)].map((match) => match[1]);
  const signSecrets = [...sign.matchAll(/\bsecrets\.([A-Z0-9_]+)/gi)].map((match) => match[1]);
  if (secrets.length !== signSecrets.length || new Set(secrets).size !== SIGN_EXISTING_SECRETS.size || secrets.some((name) => !SIGN_EXISTING_SECRETS.has(name))) return "it must reference exactly the three Apple Developer ID secrets, inside the sign-existing job";
  for (const [, action] of sign.matchAll(/^\s*(?:- )?uses: (\S+)/gm)) {
    const [name, pin] = action.split("@");
    if (!SIGN_EXISTING_ACTIONS.has(name) || !/^[0-9a-f]{40}$/.test(pin ?? "")) return `action ${action} is not an allowed commit-pinned action`;
  }
  for (const [, command] of source.matchAll(/right-release\s+([A-Za-z][A-Za-z-]*)/g)) {
    if (!SIGN_EXISTING_RIGHT_RELEASE_COMMANDS.has(command)) return `right-release ${command} is not allowed; the lane only signs an existing artifact`;
  }
  if (!/right-release sign-mac-files /.test(sign)) return "it must run right-release sign-mac-files";
  const build = SIGN_EXISTING_BUILD_RE.exec(sign);
  if (build) return `it must not build, notarize or release (found ${JSON.stringify(build[0])})`;
  return null;
}

async function loadRightKitCiRenderer(root) {
  return (await loadRightKitCiModule(root, "sync.mjs", "renderLanes"))?.renderLanes ?? null;
}

async function loadRightKitCiModule(root, file, exportName) {
  const candidates = [pathToFileURL(fileURLToPath(new URL(`../ci/${file}`, import.meta.url))).href];
  try {
    candidates.push(pathToFileURL(createRequire(path.join(root, "package.json")).resolve(`@rightkit/ci/${file}`)).href);
  } catch {
  }
  for (const href of candidates) {
    try {
      if (href.startsWith("file:") && !existsSync(fileURLToPath(href))) continue;
      const loaded = await import(href);
      if (typeof loaded[exportName] === "function") return loaded;
    } catch {
    }
  }
  return null;
}

async function signExistingRenderRefusal(root, manifest, source) {
  const renderLanes = await loadRightKitCiRenderer(root);
  if (!renderLanes) return "the @rightkit/ci renderer is not available (install @rightkit/ci as a devDependency), so the file cannot be compared with its managed render";
  let expected;
  try {
    expected = renderLanes(manifest, root).find((lane) => lane.filename === "sign-existing.yml")?.content;
  } catch (error) {
    return `the manifest does not render a sign-existing lane (${error.message})`;
  }
  if (typeof expected !== "string") return "the manifest does not render a sign-existing lane";
  if (source.replace(/\r\n?/g, "\n") !== expected.replace(/\r\n?/g, "\n")) return "the file is not byte-for-byte the @rightkit/ci render of this repository's .rightgit.json (run right-git sync); extra, changed or reordered steps are refused";
  return null;
}


async function validateDeclaredWorkflowBlock(root, appName, manifest, declaredFiles) {
  const validator = (await loadRightKitCiModule(root, "workflows.mjs", "validateWorkflows"))?.validateWorkflows;
  const renderLanes = await loadRightKitCiRenderer(root);
  if (!validator || !renderLanes) throw new ReleaseRefusal(`${appName} right-git-ci-only policy cannot verify .rightgit.json workflows: @rightkit/ci is not available (install @rightkit/ci as a devDependency)`, "hosted-workflows");
  const errors = [];
  validator(manifest, errors);
  if (errors.length > 0) throw new ReleaseRefusal(`${appName} right-git-ci-only policy refuses the .rightgit.json workflows block: ${errors.join("; ")}`, "hosted-workflows");
  let rendered;
  try {
    rendered = renderLanes(manifest, root);
  } catch (error) {
    throw new ReleaseRefusal(`${appName} right-git-ci-only policy cannot render the .rightgit.json workflows block: ${error.message}`, "hosted-workflows");
  }
  for (const file of declaredFiles) {
    const expected = rendered.find((entry) => entry.filename === file)?.content;
    const actual = await readFile(path.join(root, ".github", "workflows", file), "utf8");
    if (typeof expected !== "string" || actual.replace(/\r\n?/g, "\n") !== expected.replace(/\r\n?/g, "\n")) {
      throw new ReleaseRefusal(`${appName} ${file} is not byte-for-byte the @rightkit/ci render of its .rightgit.json workflows entry (run right-git sync)`, "hosted-workflows");
    }
  }
}

function declaredWorkflowPolicyRefusal(appName, workflow, source) {
  const refuse = (why) => { throw new ReleaseRefusal(`${appName} right-git managed ${workflow} violates the declared-workflow policy: ${why}`, "hosted-workflows"); };
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  const permissionsAt = lines.flatMap((line, i) => (/^\s*permissions\s*:/.test(line) ? [i] : []));
  if (permissionsAt.length !== 1 || lines[permissionsAt[0]] !== "permissions:" || lines[permissionsAt[0] + 1] !== "  contents: read" || /^ {2,}\S/.test(lines[permissionsAt[0] + 2] ?? "")) refuse("permissions must be exactly one top-level `contents: read`");
  if (/\bsecrets\b/i.test(source)) refuse("it references the secrets context");
  let step = null;
  const steps = [];
  for (const line of lines) {
    if (/^ {6}- /.test(line)) { step = [line]; steps.push(step); }
    else if (step && (/^ {7,}\S/.test(line) || line === "")) step.push(line);
    else step = null;
  }
  for (const body of steps) {
    const uses = /^ {6}- uses: (\S+)|^ {8}uses: (\S+)/m.exec(body.join("\n"));
    if (!uses) continue;
    const ref = uses[1] ?? uses[2];
    if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_./-]+@[0-9a-f]{40}$/.test(ref)) refuse(`action ${ref} is not commit-pinned`);
    if (/^actions\/checkout@/.test(ref) && !body.some((line) => /^ {10}persist-credentials: false\s*$/.test(line))) refuse("a checkout step does not set persist-credentials: false");
    if (body.some((line) => /persist-credentials:\s*true/.test(line))) refuse("persist-credentials: true");
  }
  if (/^\s*(?:- )?uses:/m.test(lines.filter((l) => !steps.some((b) => b.includes(l))).join("\n"))) refuse("a uses: sits outside a step list");
}

async function validateHostedWorkflows(root, appName, workflows, policy, artifacts = []) {
  if (policy !== null && typeof policy === "object" && policy.policy === DECLARED_UNRELATED_POLICY) {
    const texts = new Map();
    for (const file of workflows) texts.set(file, await readFile(path.join(root, ".github", "workflows", file), "utf8"));
    const refusal = declaredUnrelatedRefusal({ declaration: policy, workflows, read: (file) => texts.get(file), artifacts });
    if (refusal) throw new ReleaseRefusal(`${appName} ${DECLARED_UNRELATED_POLICY} hosted workflows refused: ${refusal}`, "hosted-workflows");
    return;
  }
  if (policy !== "right-git-ci-only") {
    throw new ReleaseRefusal(`${appName} hosted workflow files are forbidden: ${workflows.join(", ")} (set hostedWorkflows to "right-git-ci-only", or to { policy: "${DECLARED_UNRELATED_POLICY}", files: { <file>: <reason> } } when they are a pipeline unrelated to the released app)`, "hosted-workflows");
  }
  const manifestPath = path.join(root, ".rightgit.json");
  let manifest;
  try {
    manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  } catch {
    throw new ReleaseRefusal(`${appName} right-git-ci-only policy requires a valid .rightgit.json`, "hosted-workflows");
  }
  if (manifest !== null && typeof manifest === "object" && Object.hasOwn(manifest, "devArtifact")) throw new ReleaseRefusal(`${appName} .rightgit.json: ${DEV_ARTIFACT_REMOVED}`, "hosted-workflows");
  const lanes = manifest?.lanes;
  const safeLanes = new Set(["ci", "swift-check", "qualification", "package-smoke", "release-candidate", "publish-npm", "publish-package-managers", "regenerate", "sign-existing"]);
  if (manifest?.schemaVersion !== 1
    || manifest?.compile !== "github-actions-only"
    || !Array.isArray(lanes)
    || lanes.length === 0
    || !(lanes.includes("ci") || lanes.includes("swift-check"))
    || new Set(lanes).size !== lanes.length
    || lanes.some((lane) => !safeLanes.has(lane))) {
    throw new ReleaseRefusal(`${appName} right-git-ci-only policy requires compile=github-actions-only plus unique .rightgit.json lanes drawn from [${[...safeLanes].map((lane) => `"${lane}"`).join(", ")}] and including "ci" or "swift-check"`, "hosted-workflows");
  }
  const declaredWorkflows = manifest?.workflows;
  if (declaredWorkflows !== undefined && (declaredWorkflows === null || typeof declaredWorkflows !== "object" || Array.isArray(declaredWorkflows))) {
    throw new ReleaseRefusal(`${appName} right-git-ci-only policy requires .rightgit.json workflows to be an object`, "hosted-workflows");
  }
  const declaredFiles = Object.entries(declaredWorkflows ?? {}).map(([name, config]) => {
    if (config === null || typeof config !== "object" || Array.isArray(config)) throw new ReleaseRefusal(`${appName} right-git-ci-only policy requires .rightgit.json workflows.${name} to be an object`, "hosted-workflows");
    const file = typeof config?.file === "string" ? config.file : `${name}.yml`;
    if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,60}\.yml$/.test(file)) throw new ReleaseRefusal(`${appName} right-git-ci-only policy refuses workflow file name ${JSON.stringify(file)} declared by .rightgit.json`, "hosted-workflows");
    return file;
  });
  const expectedWorkflows = [...new Set([...lanes.map((lane) => `${lane}.yml`), ...declaredFiles])].sort();
  if (JSON.stringify(workflows) !== JSON.stringify(expectedWorkflows)) {
    throw new ReleaseRefusal(`${appName} right-git-ci-only policy requires workflows declared by .rightgit.json; expected ${expectedWorkflows.join(", ")}, got: ${workflows.join(", ")}`, "hosted-workflows");
  }
  if (declaredFiles.length > 0) await validateDeclaredWorkflowBlock(root, appName, manifest, declaredFiles);
  for (const workflow of expectedWorkflows) {
    const source = await readFile(path.join(root, ".github", "workflows", workflow), "utf8");
    if (!source.startsWith("# Managed by right-git")) {
      throw new ReleaseRefusal(`${appName} ${workflow} is not marked as right-git managed`, "hosted-workflows");
    }
    if (declaredFiles.includes(workflow)) declaredWorkflowPolicyRefusal(appName, workflow, source);
    const jobSpan = (jobName) => {
      const marker = `\n  ${jobName}:\n`;
      const start = source.indexOf(marker);
      if (start < 0) return null;
      const remainder = source.slice(start + marker.length);
      const next = /\n  [A-Za-z0-9_-]+:\n/.exec(remainder);
      return { start, end: next ? start + marker.length + next.index : source.length };
    };
    const inside = (index, span) => span && index >= span.start && index < span.end;
    const requestedSecrets = [...source.matchAll(/\bsecrets\.([A-Z0-9_]+)/gi)].map((match) => ({ name: match[1], index: match.index }));
    const allowedMacosSecrets = new Set(APPLE_RELEASE_SECRETS);
    const windowsSpan = jobSpan("windows-sign");
    const macosSpan = jobSpan("macos-sign");
    const publishSpan = jobSpan("publish");
    const windowsSource = windowsSpan ? source.slice(windowsSpan.start, windowsSpan.end) : "";
    const macosSource = macosSpan ? source.slice(macosSpan.start, macosSpan.end) : "";
    const publishSource = publishSpan ? source.slice(publishSpan.start, publishSpan.end) : "";
    const legacySigningGate = (job) => new RegExp(
      `${job}:\\n    needs: \\[candidate\\]\\n    if: \\$\\{\\{ startsWith\\(github\\.ref, 'refs\\/tags\\/v'\\)(?: \\|\\| \\(github\\.event_name == 'workflow_dispatch' && inputs\\.signed_qualification == true\\))? \\}\\}`,
    );
    const admittedSigningGate = (job) => new RegExp(
      `${job}:\\n    needs: \\[admission, candidate(?:, dev-qualification)?\\]\\n    if: \\$\\{\\{ needs\\.admission\\.outputs\\.signed_qualification == 'true' \\}\\}`,
    );
    const protectedWindowsSigning = workflow === "release-candidate.yml"
      && manifest?.candidate?.signWindows === true
      && (legacySigningGate("windows-sign").test(windowsSource) || admittedSigningGate("windows-sign").test(windowsSource));
    const protectedMacosSigning = workflow === "release-candidate.yml"
      && manifest?.candidate?.signMacos === true
      && (legacySigningGate("macos-sign").test(macosSource) || admittedSigningGate("macos-sign").test(macosSource));
    const regenerateSpan = workflow === "regenerate.yml" ? jobSpan("regenerate") : null;
    const regenerateSource = regenerateSpan ? source.slice(regenerateSpan.start, regenerateSpan.end) : "";
    const protectedRegenerate = workflow === "regenerate.yml"
      && manifest?.regenerate && typeof manifest.regenerate.script === "string"
      && /^on:\n  workflow_dispatch:\n(?!  )/m.test(source)
      && /regenerate:\n    needs: \[private-repo-guard\]\n    if: \$\{\{ github\.event_name == 'workflow_dispatch' \}\}\n/.test(regenerateSource)
      && /branch="right-git\/regenerate-\$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}"\n/.test(regenerateSource)
      && /git push origin "HEAD:refs\/heads\/\$branch"\n/.test(regenerateSource)
      && !/git push(?![^\n]*"HEAD:refs\/heads\/\$branch")/.test(regenerateSource);
    const allowedRegeneratePermissions = new Set(["contents", "pull-requests"]);
    const supersedeSpan = workflow === "ci.yml" ? jobSpan("supersede") : null;
    const supersedeSource = supersedeSpan ? source.slice(supersedeSpan.start, supersedeSpan.end) : "";
    const protectedSupersede = workflow === "ci.yml"
      && manifest?.concurrency?.mainPushes !== "queue"
      && SUPERSEDE_JOB_HEAD.test(supersedeSource)
      && !/^\s*-?\s*uses:/m.test(supersedeSource);
    const pruneSpan = workflow === "ci.yml" ? jobSpan("gate-home-prune") : null;
    const protectedPrune = pruneSpan !== null && isGateHomePruneJob(source.slice(pruneSpan.start, pruneSpan.end));
    const signExistingSpan = workflow === "sign-existing.yml" ? jobSpan("sign-existing") : null;
    let protectedSignExisting = false;
    if (workflow === "sign-existing.yml") {
      const reason = manifest?.signExisting && typeof manifest.signExisting === "object"
        ? (signExistingRefusal(source) ?? await signExistingRenderRefusal(root, manifest, source))
        : "the manifest declares no signExisting";
      if (reason !== null) throw new ReleaseRefusal(`${appName} right-git managed sign-existing.yml is not the protected sign-existing shape: ${reason}`, "hosted-workflows");
      protectedSignExisting = true;
    }
    const releaseChain = workflow === "release-candidate.yml" ? manifest?.candidate?.releaseChain : undefined;
    const allowedReleaseSecrets = new Set(releaseChain?.publishSecrets ?? []);
    const writePermissions = [...source.matchAll(/^\s*(actions|attestations|checks|contents|deployments|discussions|id-token|issues|models|packages|pages|pull-requests|security-events|statuses):\s*write\s*$/gmi)].map((match) => ({ name: match[1].toLowerCase(), index: match.index }));
    const legacyReleasePublishGate = /publish:\n    needs: \[[^\n]*installed-qualification[^\n]*\]\n    if: \$\{\{ startsWith\(github\.ref, 'refs\/tags\/v'\) && needs\.installed-qualification\.result == 'success'/.test(publishSource);
    const admittedReleasePublishGate = /publish:\n    needs: \[(?=[^\n]*\badmission\b)(?=[^\n]*\binstalled-qualification\b)(?=[^\n]*\bmacos-sign\b)[^\n]*\]\n    if: \$\{\{ needs\.admission\.outputs\.publish == 'true' && needs\.installed-qualification\.result == 'success' && needs\.macos-sign\.result == 'success' \}\}/.test(publishSource);
    const protectedReleasePublish = releaseChain
      && (legacyReleasePublishGate || admittedReleasePublishGate)
      && /\n    permissions:\n      contents: write\n/.test(publishSource);
    const refusedSecrets = requestedSecrets
      .filter(({ name, index }) => !(protectedMacosSigning && inside(index, macosSpan) && allowedMacosSecrets.has(name))
        && !(protectedSignExisting && inside(index, signExistingSpan) && SIGN_EXISTING_SECRETS.has(name))
        && !(protectedReleasePublish && inside(index, publishSpan) && allowedReleaseSecrets.has(name)))
      .map(({ name, index }) => swiftPrivateSecretRefusal({ source, workflow, manifest, lanes, name, index }))
      .filter((reason) => reason !== null);
    if (/^\s*permissions:\s*write-all\s*$/mi.test(source)
      || writePermissions.some(({ name, index }) => {
        if (protectedRegenerate && inside(index, regenerateSpan) && allowedRegeneratePermissions.has(name)) return false;
        if (protectedSupersede && inside(index, supersedeSpan) && name === "actions") return false;
        if (protectedPrune && inside(index, pruneSpan) && name === "actions") return false;
        return name === "id-token"
          ? !(protectedWindowsSigning && inside(index, windowsSpan))
          : name !== "contents" || !protectedReleasePublish || !inside(index, publishSpan);
      })
      || /pull_request_target\s*:/i.test(source)
      || /\bsecrets\s*\[/i.test(source)
      || refusedSecrets.length > 0) {
      const reasons = [...new Set(refusedSecrets)];
      const detail = reasons.length > 10 ? [...reasons.slice(0, 10), `${reasons.length - 10} more`] : reasons;
      throw new ReleaseRefusal(`${appName} right-git managed ${workflow} requests release-capable permissions or secrets${detail.length > 0 ? `: ${detail.join("; ")}` : ""}`, "hosted-workflows");
    }
  }
}

function mergeVerifiedVersions(bundled, verified) {
  const merged = new Map([...bundled].map(([name, versions]) => [name, new Set(versions)]));
  for (const [name, versions] of verified) {
    const set = merged.get(name) ?? new Set();
    for (const version of versions) set.add(version);
    merged.set(name, set);
  }
  return merged;
}

function buildAllowedVersions(published = {}, staged = {}, legacy = {}, registry = {}) {
  const allowed = new Map();
  for (const [name, value] of [
    ...Object.entries(published),
    ...Object.entries(staged),
    ...Object.entries(legacy),
    ...Object.entries(registry),
  ]) {
    const versions = allowed.get(name) ?? new Set();
    for (const version of Array.isArray(value) ? value : [value]) versions.add(version);
    allowed.set(name, versions);
  }
  return allowed;
}

async function commandEnv(command, root) {
  const env = { ...(command.env ?? {}) };
  for (const [name, rel] of Object.entries(command.envFiles ?? {})) {
    if (opts.dryRun) continue;
    env[name] = await readFile(path.resolve(root, expandEnv(rel)), "utf8");
  }
  return env;
}

function expandEnv(value) {
  return String(value).replace(/%([^%]+)%/g, (_, name) => process.env[name] ?? "");
}

async function prepareMediaSidecar(root, { stage = true } = {}) {
  if (!mediaSidecarConfig) return null;
  if (signStored && !mediaSidecarConfig.catalog) return null;
  if (!nativeLayout) fail(`${config.app ?? "app"} ${opts.platform} mediaSidecar needs a native Cargo manifest to read the sidecar catalog, and this app has none`);
  let plan;
  try {
    const loaded = loadSidecarCatalog({ config: mediaSidecarConfig, root, manifestPath: nativeLayout.manifestPath });
    plan = planMediaSidecar({ config: mediaSidecarConfig, ...loaded, root });
  } catch (error) { fail(`${config.app ?? "app"} ${opts.platform} mediaSidecar: [${error.code ?? "ERROR"}] ${error.message}`); }
  console.log(`right-release: media sidecar ${plan.rows.map((row) => row.id).join(", ")}`);
  if (opts.dryRun) {
    console.log(`dry-run: would write ${plan.notices.length + 1} notice file(s) to ${mediaSidecarConfig.notices.dir} and expect ${plan.files.map((file) => path.basename(file.stagedPath)).join(", ")} in ${mediaSidecarConfig.stageDir}`);
    return plan;
  }
  if (stage) {
    try { writeMediaSidecarNotices(plan); } catch (error) { fail(`mediaSidecar: [${error.code ?? "ERROR"}] ${error.message}`); }
    if (mediaSidecarConfig.stage) await runCommand(mediaSidecarConfig.stage, root);
  }
  return plan;
}

function finishMacSidecar(plan, appPath, root) {
  let preSign;
  const signed = {};
  const checked = [];
  try { preSign = verifyStagedSidecars(plan); } catch (error) { fail(`mediaSidecar: [${error.code ?? "ERROR"}] ${error.message}`); }
  for (const file of plan.files) {
    const inBundle = path.join(appPath, ...file.bundlePath.split("/"));
    if (!existsSync(inBundle)) fail(`mediaSidecar: ${file.tool} is not inside the built app at ${file.bundlePath}; list it under Tauri externalBin`);
    signed[file.tool] = sidecarFileEvidence(inBundle);
    checked.push({ file: inBundle, sha256: signed[file.tool].sha256 });
  }
  const nestedReceipt = path.resolve(path.dirname(macosReceiptPath(root, "signing")), "macos-signing-nested.json");
  let nested;
  try { nested = JSON.parse(readFileSync(nestedReceipt, "utf8")); } catch { fail(`mediaSidecar: missing nested macOS signing receipt ${nestedReceipt}`); }
  const problems = macSidecarSigningProblems(nested, checked);
  if (problems.length) fail(`mediaSidecar: sidecar signing evidence rejected: ${problems.join("; ")}`);
  const bundled = readdirSync(appPath, { recursive: true }).map(String);
  if (!bundled.some((entry) => path.basename(entry) === MEDIA_SIDECAR_OFFER_NAME)) {
    fail(`mediaSidecar: ${MEDIA_SIDECAR_OFFER_NAME} is not inside the built app; add ${mediaSidecarConfig.notices.dir} to the Tauri bundle resources`);
  }
  return buildMediaSidecarReceipt(plan, preSign, signed);
}

async function prepareExternalBin(root, { stage = true } = {}) {
  if (!externalBinConfig) return null;
  const plan = planExternalBin({ config: externalBinConfig, root });
  console.log(`right-release: externalBin ${plan.files.map((file) => path.basename(file.stagedPath)).join(", ")}`);
  if (opts.dryRun) {
    console.log(`dry-run: would expect ${plan.files.map((file) => path.basename(file.stagedPath)).join(", ")} in ${externalBinConfig.stageDir}`);
    return plan;
  }
  if (stage && externalBinConfig.stage) await runCommand(externalBinConfig.stage, root);
  return plan;
}

function verifyExternalBins(plan) {
  try { return verifyStagedExternalBins(plan); } catch (error) { fail(`externalBin: [${error.code ?? "ERROR"}] ${error.message}`); }
}

function finishMacExternalBin(plan, appPath, root) {
  const preSign = verifyExternalBins(plan);
  const signed = {};
  const checked = [];
  for (const file of plan.files) {
    const inBundle = path.join(appPath, ...file.bundlePath.split("/"));
    if (!existsSync(inBundle)) fail(`externalBin: ${file.tool} is not inside the built app at ${file.bundlePath}; list it under Tauri externalBin`);
    signed[file.tool] = sidecarFileEvidence(inBundle);
    checked.push({ file: inBundle, sha256: signed[file.tool].sha256 });
  }
  const nestedReceipt = path.resolve(path.dirname(macosReceiptPath(root, "signing")), "macos-signing-nested.json");
  let nested;
  try { nested = JSON.parse(readFileSync(nestedReceipt, "utf8")); } catch { fail(`externalBin: missing nested macOS signing receipt ${nestedReceipt}`); }
  const problems = macSidecarSigningProblems(nested, checked);
  if (problems.length) fail(`externalBin: signing evidence rejected: ${problems.join("; ")}`);
  return buildExternalBinReceipt(plan, preSign, signed);
}

function writeExternalBinReceipt(root, receipt) {
  const file = path.resolve(process.env.RIGHT_RELEASE_STATE_ROOT ?? path.join(root, ".right-release", "receipts"), EXTERNAL_BIN_RECEIPT_NAME);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(receipt, null, 2)}\n`);
  console.log(`right-release: externalBin receipt ${file}`);
}

function writeMediaSidecarReceipt(root, receipt) {
  const file = path.resolve(process.env.RIGHT_RELEASE_STATE_ROOT ?? path.join(root, ".right-release", "receipts"), MEDIA_SIDECAR_RECEIPT_NAME);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(receipt, null, 2)}\n`);
  console.log(`right-release: media sidecar receipt ${file}`);
}

async function signWindows(files, phase, root) {
  const args = [SIGN_WINDOWS];
  const receipt = windowsReceiptPath(root, phase);
  if (opts.dryRun) args.push("--dry-run");
  else {
    if (existsSync(receipt)) unlinkSync(receipt);
    args.push("--receipt", receipt);
  }
  console.log(`right-release: signing windows ${phase}`);
  await run("node", [...args, ...files], root);
  if (!opts.dryRun) {
    verifyWindowsReceipt(receipt, files, phase);
    for (const file of files) signedInPlace.add(path.resolve(file));
  }
}

function windowsReceiptPath(root, phase) {
  return signingReceiptPath({ appRoot: root, target, platform: "win", phase, stateRoot: process.env.RIGHT_RELEASE_STATE_ROOT });
}

function macSignInvocation(items, receiptPath, extra = []) {
  if (opts.dryRun || !items.some(hasNonDefaultSettings)) return [SIGN_MACOS, ...extra, "--receipt", receiptPath, ...items.map((item) => item.file)];
  const manifest = path.resolve(path.dirname(receiptPath), `${path.basename(receiptPath, ".json")}.manifest.json`);
  mkdirSync(path.dirname(manifest), { recursive: true });
  writeFileSync(manifest, `${JSON.stringify({ schema: 1, entries: items.map((item) => ({ file: item.file, ...(item.identifier ? { identifier: item.identifier } : {}), ...(item.entitlements ? { entitlements: item.entitlements } : {}), options: item.options ?? [] })) }, null, 2)}\n`);
  return [SIGN_MACOS, ...extra, "--receipt", receiptPath, "--manifest", manifest];
}

async function signMacos(entries, root, phase = "signing", nestedCode = [], nestedSigning) {
  const files = entries.map((entry) => entry.file);
  let nestedPolicies = [];
  const receipt = phase === "signing" ? macosReceiptPath(root, "signing") : path.resolve(process.env.RIGHT_RELEASE_STATE_ROOT ?? path.join(root, ".right-release", "receipts"), `macos-${phase}.json`);
  let nested = [];
  try { ({ nested } = opts.dryRun ? { nested: [] } : planMacSigning({ entries, nestedCode, nestedSigning, root })); } catch (error) { fail(error.message); }
  if (opts.dryRun && (nestedCode.length || entries.some(hasNonDefaultSettings))) {
    console.log(`right-release: dry-run: per-file signing matrix (${nestedCode.length} nestedCode rule(s), ${entries.filter(hasNonDefaultSettings).length} entry setting(s)); nested code is resolved against the built bundle at sign time`);
  }
  if (nested.length) {
    const nestedReceipt = path.resolve(path.dirname(receipt), `macos-${phase}-nested.json`);
    if (existsSync(nestedReceipt)) unlinkSync(nestedReceipt);
    console.log(`right-release: signing ${nested.length} nested code item(s) inside-out`);
    await run("node", macSignInvocation(nested, nestedReceipt), root);
    verifyMacosSigningSettings(nestedReceipt, nested);
    nestedPolicies = JSON.parse(readFileSync(nestedReceipt, "utf8")).files.filter((item) => item.codePolicy);
  }
  if (!opts.dryRun) {
    try { refreshSignedAppManifests({ phase, entries, manifests: runtimeManifests, log: (line) => console.log(line) }); } catch (error) { fail(error.message); }
  }
  const args = macSignInvocation(entries, receipt, opts.dryRun ? ["--dry-run"] : []);
  if (!opts.dryRun && existsSync(receipt)) unlinkSync(receipt);
  console.log("right-release: signing macOS Developer ID files");
  await run("node", args, root);
  if (!opts.dryRun) {
    const evidence = verifyMacosSigningReceipt(receipt, files);
    verifyMacosSigningSettings(receipt, entries);
    if (phase === "signing") {
      for (const item of nestedPolicies) {
        if (item.after.sha256 !== fileEvidence(item.file).sha256) fail(`nested signed code changed during packaging: ${item.file}`);
      }
      if (nestedPolicies.length) evidence.nestedCode = nestedPolicies;
      assertMacPolicyReceipt(evidence, config.targets.mac, root);
      if (nestedPolicies.length) writeFileSync(receipt, `${JSON.stringify(evidence, null, 2)}\n`);
    }
  }
}

async function notarizeMacos(archive, root) {
  const receipt = macosReceiptPath(root, "notarization");
  const args = [NOTARIZE_MACOS];
  if (opts.dryRun) args.push("--dry-run");
  args.push("--receipt", receipt);
  if (target.notarize.profile) args.push("--profile", target.notarize.profile);
  if (target.notarize.staple === false) args.push("--no-staple");
  if (target.notarize.app && !target.notarize.appBeforePackage) args.push("--app", resolveReleaseArtifactPath(root, target.notarize.app));
  args.push(archive);
  if (!opts.dryRun && existsSync(receipt)) unlinkSync(receipt);
  console.log("right-release: notarizing macOS archive");
  await run("node", args, root);
  if (!opts.dryRun) verifyMacosNotarizationReceipt(receipt, archive);
}

async function notarizeAppBeforePackage(root) {
  const app = resolveReleaseArtifactPath(root, target.notarize.app);
  const receipt = macosReceiptPath(root, "app-notarization");
  const zip = `${app}.zip`;
  console.log("right-release: notarizing and stapling macOS app before packaging");
  if (opts.dryRun) { console.log(`dry-run: notarize app ${app} (zip ${zip}) receipt ${receipt}`); return; }
  await mustExist(app, `missing macOS app bundle for notarize.app: ${app}`);
  if (existsSync(receipt)) unlinkSync(receipt);
  try {
    notarizeAppBundle({ app, zip, receiptPath: receipt, profile: target.notarize.profile });
    validateNotarizationReceipt({ receiptPath: receipt, archive: zip });
  } catch (error) { fail(`app notarization failed: ${error.message}`); }
  finally { rmSync(zip, { force: true }); }
}

function macosReceiptPath(root, phase) {
  return signingReceiptPath({ appRoot: root, target, platform: "mac", phase, stateRoot: process.env.RIGHT_RELEASE_STATE_ROOT });
}

function verifyMacosSigningReceipt(receipt, files) {
  if (!existsSync(receipt)) fail(`missing macOS Developer ID signing receipt: ${receipt}`);
  let evidence;
  try { evidence = JSON.parse(readFileSync(receipt, "utf8")); } catch { fail(`invalid macOS Developer ID signing receipt: ${receipt}`); }
  let expectedIdentity;
  try { expectedIdentity = resolveMacosDeveloperIdIdentity(); } catch (error) { fail(error.message); }
  const expected = files.map((file) => path.resolve(file)).sort();
  const actual = Array.isArray(evidence.files) ? evidence.files.map((item) => path.resolve(item.file)).sort() : [];
  const hashes = new Map(files.map((file) => [path.resolve(file), fileEvidence(file).sha256]));
  if (evidence.schema !== 1 || evidence.signingContract !== MACOS_PORTABLE_SIGNING_CONTRACT || !expectedIdentity || evidence.identity !== expectedIdentity
    || JSON.stringify(expected) !== JSON.stringify(actual)
    || evidence.files.some((item) => item.codesign !== "strict-valid" || item.identity !== expectedIdentity || item.timestampPresent !== true || item.after?.sha256 !== hashes.get(path.resolve(item.file)))) fail(`invalid macOS Developer ID signing receipt evidence: ${receipt}`);
  return evidence;
}

function verifyMacosSigningSettings(receipt, items) {
  if (!items.some(hasNonDefaultSettings)) return;
  let evidence;
  try { evidence = JSON.parse(readFileSync(receipt, "utf8")); } catch { fail(`invalid macOS Developer ID signing receipt: ${receipt}`); }
  const problems = matrixReceiptProblems(evidence.files, items, (file) => fileEvidence(file).sha256);
  if (problems.length) fail(`macOS signing receipt does not match the signing matrix (${receipt}):\n${problems.map((line) => `- ${line}`).join("\n")}`);
}

function verifyMacosNotarizationReceipt(receipt, archive) {
  try { validateNotarizationReceipt({ receiptPath: receipt, archive }); }
  catch (error) { fail(error.message); }
}

async function verifyWindowsEmbedding({ root, target, files, markers, externalBins, identityFile }) {
  if (opts.dryRun) {
    console.log("dry-run: verify installer embeds the signed raw EXE and external binaries");
    return;
  }
  const rawFile = resolveDeclaredPath(root, target.sign.prePackageFiles[0]);
  const payload = [
    { file: rawFile, entry: path.basename(rawFile) },
    ...(externalBins?.files ?? []).map(({ stagedPath, bundledName }) => ({ file: stagedPath, entry: bundledName, exactMember: true })),
    ...(identityFile ? [{ file: identityFile, entry: path.basename(identityFile), exactMember: true }] : []),
  ];
  if (new Set(payload.map(({ entry }) => entry.toLowerCase())).size !== payload.length) {
    fail("NSIS signed payload entries must have distinct bundled names");
  }
  const rawReceiptPath = windowsReceiptPath(root, "raw-exe");
  let rawReceipt;
  try { rawReceipt = JSON.parse(readFileSync(rawReceiptPath, "utf8")); } catch { fail(`missing raw EXE signing receipt: ${rawReceiptPath}`); }

  const signedPayload = [];
  for (const { file, entry, exactMember } of payload) {
    const receipt = file === identityFile ? JSON.parse(readFileSync(windowsReceiptPath(root, "identity"), "utf8")) : rawReceipt;
    const signedSha256 = receipt.files?.find((item) => path.resolve(item.file) === file)?.after?.sha256;
    if (!signedSha256) fail(`Windows signing receipt does not record a signed digest for ${file}`);
    await mustExist(file, `signed executable disappeared before packaging completed: ${file}`);
    const verifiedSha256 = createHash("sha256").update(readFileSync(file)).digest("hex");
    if (verifiedSha256 !== signedSha256) {
      fail(
        `packaging rewrote the signed executable ${file}: signed sha256 ${signedSha256}, on-disk sha256 ${verifiedSha256}. `
        + "Its Authenticode signature is now invalid. Apply every deterministic byte patch before signing, never after.",
      );
    }
    signedPayload.push({ file, entry, exactMember, signedSha256, verifiedSha256 });
  }
  await run("node", [SIGN_WINDOWS, "--verify-only", ...signedPayload.map(({ file }) => file)], root);
  const verified = [];
  for (const { file, entry, exactMember, signedSha256, verifiedSha256 } of signedPayload) {
    const embedded = [];
    for (const installer of files) {
      let receipt;
      try {
        receipt = verifyNsisEmbeddedBinary({ installer, entryName: entry, expectedSha256: signedSha256, exactMember });
      } catch (error) {
        fail(error.message);
      }
      console.log(`right-release: ${path.basename(installer)} embeds the signed ${receipt.entry} (sha256 ${receipt.sha256.slice(0, 16)}…)`);
      embedded.push(receipt);
    }
    verified.push({ file, entry, signedSha256, verifiedSha256, embedded });
  }

  const identity = identityFile ? verified.pop() : null;
  const [{ embedded, entry: _rawEntry, ...rawExe }, ...sidecars] = verified;
  const receiptPath = windowsReceiptPath(root, "embedding");
  mkdirSync(path.dirname(receiptPath), { recursive: true });
  writeFileSync(receiptPath, `${JSON.stringify({
    schema: 1,
    rawExe,
    ...(identity ? { identity } : {}),
    ...(sidecars.length ? { sidecars, externalBinArch: externalBins.arch } : {}),
    bundleMarkers: markers ?? [],
    embedded,
    contents: installerContents,
    verifiedAt: new Date().toISOString(),
  }, null, 2)}\n`);
}

async function verifyWindowsPayloadEmbedding({ root, target, files }) {
  if (opts.dryRun) {
    console.log("dry-run: verify the installer embeds every signed payload file");
    return;
  }
  const payloadFiles = target.sign.prePackageFiles.map((p) => resolveDeclaredPath(root, p));
  const rawReceiptPath = windowsReceiptPath(root, "raw-exe");
  let rawReceipt;
  try { rawReceipt = JSON.parse(readFileSync(rawReceiptPath, "utf8")); } catch { fail(`missing payload signing receipt: ${rawReceiptPath}`); }
  const embedded = [];
  for (const file of payloadFiles) {
    const signedSha256 = rawReceipt.files?.find((item) => path.resolve(item.file) === file)?.after?.sha256;
    if (!signedSha256) fail(`payload signing receipt does not record a signed digest for ${file}`);
    await mustExist(file, `signed payload file disappeared before packaging completed: ${file}`);
    const currentSha256 = createHash("sha256").update(readFileSync(file)).digest("hex");
    if (currentSha256 !== signedSha256) fail(`packaging rewrote the signed payload file ${file}: signed sha256 ${signedSha256}, on-disk sha256 ${currentSha256}. Its Authenticode signature is now invalid.`);
    await run("node", [SIGN_WINDOWS, "--verify-only", file], root);
    for (const installer of files) {
      let receipt;
      try { receipt = verifyNsisEmbeddedBinary({ installer, entryName: path.basename(file), expectedSha256: signedSha256 }); } catch (error) { fail(error.message); }
      console.log(`right-release: ${path.basename(installer)} embeds the signed ${receipt.entry} (sha256 ${receipt.sha256.slice(0, 16)}…)`);
      embedded.push(receipt);
    }
  }
  const receiptPath = windowsReceiptPath(root, "embedding");
  mkdirSync(path.dirname(receiptPath), { recursive: true });
  writeFileSync(receiptPath, `${JSON.stringify({ schema: 1, payload: payloadFiles, embedded, contents: installerContents, verifiedAt: new Date().toISOString() }, null, 2)}\n`);
}

function verifyWindowsReceipt(receipt, files, phase) {
  if (!existsSync(receipt)) fail(`missing ${phase} Windows signing receipt: ${receipt}`);
  let evidence;
  try { evidence = JSON.parse(readFileSync(receipt, "utf8")); } catch { fail(`invalid ${phase} Windows signing receipt: ${receipt}`); }
  if (evidence.schema !== 1 || !Array.isArray(evidence.files) || evidence.files.length !== files.length) fail(`ambiguous ${phase} Windows signing receipt: ${receipt}`);
  const expected = files.map((file) => path.resolve(file)).sort();
  const actual = evidence.files.map((item) => path.resolve(item.file)).sort();
  const currentHashes = new Map(files.map((file) => [path.resolve(file), createHash("sha256").update(readFileSync(file)).digest("hex")]));
  if (JSON.stringify(expected) !== JSON.stringify(actual) || evidence.files.some((item) => item.authenticode !== "Valid" || item.subject !== "CN=Damned Ventures LLC" || item.timestampPresent !== true || item.after?.sha256 !== currentHashes.get(path.resolve(item.file)))) {
    fail(`invalid ${phase} Windows signing receipt evidence: ${receipt}`);
  }
}

function run(cmd, runArgs, cwd, env = {}, options = {}) {
  const printable = `${cmd} ${runArgs.join(" ")}`.trim();
  const releaseEnv = opts.tier ? { RIGHT_RELEASE_TIER: opts.tier } : {};
  if (opts.dryRun) {
    const timeout = options.timeoutMs ? ` timeout=${options.timeoutMs}ms` : "";
    const tier = opts.tier ? `RIGHT_RELEASE_TIER=${opts.tier} ` : "";
    console.log(`dry-run: (${cwd}) ${tier}${printable}${timeout}`);
    return Promise.resolve("");
  }
  const started = Date.now();
  return new Promise((resolve) => {
    const launch = windowsTauriBundle(cmd, runArgs, cwd) ?? {
      command: cmd, args: runArgs, shell: process.platform === "win32" && !/\.(?:exe|com)$/i.test(cmd),
    };
    const child = spawn(launch.command, launch.args, {
      cwd,
      env: macosCodesignEnvironment(options.install ? { ...process.env, ...releaseEnv, ...env } : productionBuildEnv({ ...process.env, ...releaseEnv, ...env })),
      stdio: options.captureStdout ? ["inherit", "pipe", "inherit"] : "inherit",
      shell: launch.shell,
      windowsHide: true,
    });
    let stdout = "";
    if (options.captureStdout) child.stdout?.on("data", (chunk) => { stdout += String(chunk); });
    const timer = options.timeoutMs
      ? setTimeout(() => {
          killProcessTree(child.pid);
          console.error(`right-release step timed out after ${Math.round(options.timeoutMs / 1000)}s: ${printable}`);
          process.exit(1);
        }, options.timeoutMs)
      : null;
    child.on("error", (error) => {
      if (timer) clearTimeout(timer);
      console.error(`right-release step failed to start: ${printable}`);
      console.error(error.message);
      process.exit(1);
    });
    child.on("exit", (code) => {
      if (timer) clearTimeout(timer);
      console.log(`right-release step: ${printable} (${Date.now() - started}ms)`);
      if (code !== 0) process.exit(code ?? 1);
      resolve(options.captureStdout ? stdout : "");
    });
  });
}

function acquireReleaseLock(root, app, platform, tier, lockDirOverride = null) {
  const lockDir = lockDirOverride ?? path.join(root, ".cache", "right-release");
  const lockPath = path.join(lockDir, `${platform}.lock.json`);
  mkdirSync(lockDir, { recursive: true });
  const existing = readLock(lockPath);
  if (existing?.pid && isRightReleaseProcess(existing.pid)) {
    if (opts.dryRun) {
      console.log(`dry-run: would kill previous ${app} ${platform} release pid=${existing.pid}`);
    } else {
      console.error(`right-release: killing previous ${app} ${platform} release pid=${existing.pid}`);
      killProcessTree(existing.pid);
    }
  } else if (existing?.pid) {
    console.error(`right-release: removing stale ${app} ${platform} release lock pid=${existing.pid}`);
  }
  const lock = {
    pid: process.pid,
    app,
    platform,
    tier,
    startedAt: new Date().toISOString(),
    cwd: root,
    argv: process.argv,
  };
  writeFileSync(lockPath, `${JSON.stringify(lock, null, 2)}\n`);
  let released = false;
  const release = () => {
    if (released) return;
    released = true;
    const current = readLock(lockPath);
    if (current?.pid === process.pid) {
      try {
        unlinkSync(lockPath);
      } catch {
      }
    }
  };
  process.once("exit", release);
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    process.once(signal, () => {
      release();
      process.exit(signal === "SIGINT" ? 130 : 143);
    });
  }
  return { release };
}

function readLock(lockPath) {
  if (!existsSync(lockPath)) return null;
  try {
    return JSON.parse(readFileSync(lockPath, "utf8"));
  } catch {
    return null;
  }
}

function isRightReleaseProcess(pid) {
  if (!Number.isInteger(Number(pid)) || Number(pid) <= 0) return false;
  if (!isProcessAlive(Number(pid))) return false;
  const commandLine = processCommandLine(Number(pid));
  return /(?:right-release|release\.mjs)/i.test(commandLine);
}

function isProcessAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function processCommandLine(pid) {
  if (process.platform === "win32") {
    const result = spawnSync("powershell", [
      "-NoProfile",
      "-Command",
      `$p = Get-CimInstance Win32_Process -Filter "ProcessId = ${Number(pid)}"; if ($p) { $p.CommandLine }`,
    ], { encoding: "utf8" });
    return result.stdout ?? "";
  }
  const result = spawnSync("ps", ["-p", String(pid), "-o", "command="], { encoding: "utf8" });
  return result.stdout ?? "";
}

function killProcessTree(pid) {
  terminateProcessTree(pid);
}
