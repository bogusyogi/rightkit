import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { assertGuiSigningSession, assertIosHost, IosHostError } from "./ios-host.mjs";
import { acquireFileLock } from "./ios-lock.mjs";
import {
  IosCredentialsError, readAscCredentials, refuseIosAscEnv, resolveAscCredentialSource,
} from "./ios-asc-credentials.mjs";
import { buildUploadPlan, fileSource, uploadIpaToAppStoreConnect } from "./ios-build-upload.mjs";
import { IOS_SIGNING_CONTRACT } from "./ios-package-recipe.mjs";
import { ASC_API, createAscClient, createTokenProvider, distributeToTestFlight, makeTestFlightInternalOnly, normalizeGroupSelection, TestFlightError, testflightPlan, verifyTestFlightInternalOnly } from "./ios-testflight.mjs";
import { iosOwnershipScope } from "./ownership-scope.mjs";
import { assertArtifactUnchanged, digestBytes, verifyPublicationRelease } from "./publication-artifacts.mjs";
import { assertBindsSource, assertInsideSource, assertReleaseSource, gitRootOf, isSnapshotSource, resolveReleaseSource } from "./release-source-identity.mjs";
import { verifyOwnershipEvidence } from "./ownership-evidence.mjs";
import { IOS_DISTRIBUTION_KEYS as DISTRIBUTION_KEYS, targetDistribution } from "./target-distribution.mjs";

export const IOS_PROVIDER = "app-store-connect";
export const IOS_TRACK = "testflight";
export const IOS_UPLOADED_MARKER = "verified-ios-upload.json";
export const IOS_DISTRIBUTED_MARKER = "verified-ios-testflight.json";
export const IOS_EVIDENCE_NAME = "ios-testflight.json";

const RELEASE_ID = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,159}$/;
const TEST_SEGMENT = /^(?:dev|qa|test|debug)$/i;
const CREDENTIAL_LIKE = /key|issuer|p8|pem|secret|token|password|file|path|env/i;

export class IosUploadError extends Error {
  constructor(code, message) { super(`[${code}] ${message}`); this.name = "IosUploadError"; this.code = code; }
}
const refuse = (code, message) => { throw new IosUploadError(code, message); };

export function validateIosDistribution(distribution) {
  if (!distribution || typeof distribution !== "object" || Array.isArray(distribution)) refuse("IOS_UPLOAD_CONFIG_INVALID", "release config distribution is required");
  if (distribution.provider !== IOS_PROVIDER) refuse("IOS_UPLOAD_CONFIG_INVALID", `release config distribution.provider must be ${IOS_PROVIDER} for an iOS upload`);
  for (const key of Object.keys(distribution)) {
    if (DISTRIBUTION_KEYS.includes(key)) continue;
    if (CREDENTIAL_LIKE.test(key)) refuse("IOS_ASC_CREDENTIAL_SOURCE_REFUSED", `distribution.${key} is refused: App Store Connect credentials are read only from the macOS login Keychain (distribution.credentials names the Keychain services), never from the config, a file or the environment`);
    refuse("IOS_UPLOAD_CONFIG_INVALID", `distribution has unsupported key ${key} (allowed: ${DISTRIBUTION_KEYS.join(", ")})`);
  }
  const appId = distribution.appId === undefined ? null : String(distribution.appId);
  if (appId !== null && !/^\d{5,20}$/.test(appId)) refuse("IOS_UPLOAD_CONFIG_INVALID", "distribution.appId must be the numeric App Store Connect app id (or omit it to resolve it from bundleId)");
  const bundleId = String(distribution.bundleId ?? "");
  if (!/^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/.test(bundleId)) refuse("IOS_UPLOAD_CONFIG_INVALID", "distribution.bundleId must be the reverse-DNS app bundle id");
  if (TEST_SEGMENT.test(bundleId.split(".").at(-1))) refuse("IOS_UPLOAD_TEST_BUNDLE", `distribution.bundleId ${bundleId} is a dev/qa/test/debug id; those never go to TestFlight`);
  const track = distribution.track ?? IOS_TRACK;
  if (track !== IOS_TRACK) refuse("IOS_UPLOAD_TRACK_REFUSED", `distribution.track must be ${IOS_TRACK}; this command never submits to the App Store`);
  let groups;
  if (distribution.groups === undefined) refuse("IOS_UPLOAD_CONFIG_INVALID", 'distribution.groups is required: "all" or a non-empty list of beta group names (there is no implicit default)');
  try { groups = normalizeGroupSelection(distribution.groups); } catch (error) { refuse("IOS_UPLOAD_CONFIG_INVALID", `distribution.${error.message}`); }
  if (distribution.submitExternalBetaReview !== undefined && typeof distribution.submitExternalBetaReview !== "boolean") refuse("IOS_UPLOAD_CONFIG_INVALID", "distribution.submitExternalBetaReview must be a boolean");
  const int = (value, label, min, max, fallback) => {
    if (value === undefined) return fallback;
    if (!Number.isInteger(value) || value < min || value > max) refuse("IOS_UPLOAD_CONFIG_INVALID", `distribution.${label} must be an integer ${min}..${max}`);
    return value;
  };
  const refusedEnv = distribution.refusedEnv ?? [];
  if (!Array.isArray(refusedEnv) || refusedEnv.some((name) => typeof name !== "string" || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(name))) refuse("IOS_UPLOAD_CONFIG_INVALID", "distribution.refusedEnv must be a list of environment variable names");
  let credentials;
  try { credentials = resolveAscCredentialSource(distribution.credentials, { label: "distribution.credentials" }); } catch (error) {
    if (error instanceof IosCredentialsError) refuse(error.code, error.message);
    throw error;
  }
  return {
    appId, bundleId, track, groups,
    submitExternalBetaReview: distribution.submitExternalBetaReview ?? false,
    waitTimeoutSeconds: int(distribution.waitTimeoutSeconds, "waitTimeoutSeconds", 60, 7200, 1800),
    pollIntervalSeconds: int(distribution.pollIntervalSeconds, "pollIntervalSeconds", 5, 300, 20),
    refusedEnv,
    credentials: distribution.credentials,
    credentialServices: credentials,
  };
}

const APP_ID_PENDING = "{appId from bundleId}";

export async function resolveAscAppId({ client, bundleId }) {
  const apps = await client.getAll(`/v1/apps?${new URLSearchParams({ "filter[bundleId]": bundleId, limit: "200" })}`);
  const exact = apps.filter((app) => String(app?.attributes?.bundleId ?? "") === bundleId);
  if (exact.length !== 1) refuse("IOS_ASC_APP_NOT_FOUND", exact.length ? `${exact.length} App Store Connect apps have bundle id ${bundleId}; set distribution.appId` : `no App Store Connect app has bundle id ${bundleId}; create the app record in App Store Connect first`);
  const id = String(exact[0].id ?? "");
  if (!/^\d{5,20}$/.test(id)) refuse("IOS_ASC_APP_NOT_FOUND", `App Store Connect returned a non-numeric app id for ${bundleId}`);
  return id;
}

export function iosUploadPlan({ distribution, ipa, receipt }) {
  const appId = distribution.appId ?? APP_ID_PENDING;
  return {
    appId,
    ...(distribution.appId ? {} : { appIdSource: `resolved at --apply: GET ${ASC_API}/v1/apps?filter[bundleId]=${distribution.bundleId} (exactly one exact match)` }),
    bundleId: distribution.bundleId,
    track: distribution.track,
    ipa: { name: ipa.name, sha256: ipa.sha256, sizeBytes: ipa.sizeBytes },
    marketingVersion: receipt.marketingVersion,
    buildNumber: receipt.buildNumber,
    credentials: { source: "macOS login Keychain", services: [distribution.credentialServices.keyService, distribution.credentialServices.keyIdService, distribution.credentialServices.issuerService], account: distribution.credentialServices.account },
    steps: [
      ...buildUploadPlan({ appId, marketingVersion: receipt.marketingVersion, buildNumber: receipt.buildNumber, ipa }),
      ...testflightPlan({ appId, marketingVersion: receipt.marketingVersion, buildNumber: receipt.buildNumber, groups: distribution.groups, submitExternalBetaReview: distribution.submitExternalBetaReview }),
    ],
  };
}

export async function loadIosDistribution({ cwd = process.cwd(), configName = defaultReleaseConfigFile(cwd), env = process.env } = {}) {
  const release = resolveReleaseSource({ cwd, env });
  assertReleaseSource(release, { commandId: "right-release upload", env });
  const split = isSnapshotSource(release);
  const repoRoot = gitRootOf(release);
  const commit = release.commit;
  const configPath = path.resolve(cwd, configName);
  assertInsideSource(release, configPath, "the release config");
  if (!existsSync(configPath)) refuse("IOS_UPLOAD_CONFIG_INVALID", `release config is required: ${configName}`);
  const config = await importReleaseConfig(configPath, { query: `upload=${Date.now()}` });
  const distribution = validateIosDistribution(targetDistribution(config, "ios"));
  return { release, split, repoRoot, commit, configPath, config, distribution };
}

export async function authorizeIosUpload({ releaseId, cwd = process.cwd(), configName = defaultReleaseConfigFile(cwd), env = process.env }) {
  if (!RELEASE_ID.test(releaseId ?? "")) refuse("IOS_UPLOAD_RELEASE_REQUIRED", "--release <sealed-id> is required");
  const { release, split, repoRoot, commit, configPath, config, distribution } = await loadIosDistribution({ cwd, configName, env });
  const sealedDir = path.join(repoRoot, ".right-release", "sealed", releaseId, "ios");
  const appRoot = split ? release.checkoutAppRoot : path.dirname(configPath);
  const scopeRepoRoot = split ? release.snapshot : repoRoot;
  const scopeAppRoot = path.dirname(configPath);
  const sealed = verifyPublicationRelease({ sealedDir, repoRoot, appRoot, commit, app: config.app, version: config.version, platform: "ios", configPath, releaseId, streamRoles: ["ipa"], ownershipScope: iosOwnershipScope({ repoRoot: scopeRepoRoot, appRoot: scopeAppRoot, target: config.targets?.ios, nativeAssembly: config.nativeAssembly }) },
    split ? { verifyOwnership: (expected, root, scanRoot, scope) => verifyOwnershipEvidence(expected, root, scanRoot, scope, release) } : {});
  if (split) assertBindsSource(release, sealed.manifest, "the sealed release");
  const entries = sealed.manifest.files.filter((entry) => entry.role === "ipa");
  if (entries.length !== 1) refuse("IOS_IPA_MISSING", "the sealed release must hold exactly one ipa entry");
  const ipa = sealed.artifacts.get(entries[0].name);
  const receiptEntry = (sealed.manifest.signing?.receipts ?? []).map((item) => ({ item, value: tryParse(path.resolve(appRoot, item.file), item.sha256) })).find((candidate) => candidate.value?.contract === IOS_SIGNING_CONTRACT);
  if (!receiptEntry) refuse("IOS_RECEIPT_MISSING", "the sealed release has no iOS build receipt");
  const receipt = receiptEntry.value;
  if (receipt.file?.sha256 !== entries[0].sha256) refuse("IOS_RECEIPT_MISMATCH", "the iOS build receipt describes a different IPA than the sealed ipa entry");
  if (receipt.bundleId !== distribution.bundleId) refuse("IOS_RECEIPT_MISMATCH", `distribution.bundleId ${distribution.bundleId} is not the IPA's bundle id ${receipt.bundleId}`);
  if (receipt.teamId !== sealed.manifest.signing?.teamId) refuse("IOS_RECEIPT_MISMATCH", "the iOS build receipt team id is not the team pinned in the sealed signing policy");
  return { repoRoot, commit, sealed, sealedDir, configPath, config, distribution, ipa, entry: entries[0], receipt };
}

function tryParse(file, expectedSha256) {
  try {
    const bytes = readFileSync(file);
    if (digestBytes(bytes) !== expectedSha256) return undefined;
    return JSON.parse(bytes.toString("utf8"));
  } catch { return undefined; }
}

const writeJsonAtomic = (file, value) => {
  mkdirSync(path.dirname(file), { recursive: true });
  const temporary = `${file}.tmp-${process.pid}`;
  writeFileSync(temporary, `${JSON.stringify(value, null, 2)}\n`);
  renameSync(temporary, file);
};

export function buildUploadJournal(dir, appId) {
  const file = path.join(dir, `ios-build-uploads.${appId}.json`);
  const read = () => {
    let raw;
    try { raw = readFileSync(file, "utf8"); } catch (error) {
      if (error?.code === "ENOENT") return [];
      refuse("IOS_UPLOAD_JOURNAL_INVALID", `the build-upload journal ${file} is unreadable (${error?.code ?? "error"}); fix or remove it only after checking App Store Connect`);
    }
    let parsed;
    try { parsed = JSON.parse(raw); } catch { parsed = undefined; }
    if (!parsed || !Array.isArray(parsed.entries) || parsed.entries.some((entry) => !entry || typeof entry.buildUploadId !== "string" || !/^[a-f0-9]{64}$/.test(String(entry.ipaSha256)))) refuse("IOS_UPLOAD_JOURNAL_INVALID", `the build-upload journal ${file} is malformed; fix or remove it only after checking App Store Connect`);
    return parsed.entries;
  };
  const record = (entry) => {
    const entries = read().filter((item) => item.buildUploadId !== entry.buildUploadId);
    writeJsonAtomic(file, { schema: 1, entries: [...entries, entry] });
  };
  return { file, read, record };
}

function readMarker(file, expected, label) {
  let marker;
  try { marker = JSON.parse(readFileSync(file, "utf8")); } catch { refuse("IOS_UPLOAD_MARKER_INVALID", `${label} marker ${file} is unreadable; inspect App Store Connect and remove it only if the build was not uploaded`); }
  for (const [key, value] of Object.entries(expected)) {
    if (marker?.[key] !== value) refuse("IOS_UPLOAD_MARKER_MISMATCH", `${label} marker ${file} was written for a different ${key} (${String(marker?.[key])}, now ${String(value)}); refusing to skip the upload on it`);
  }
  return marker;
}

// The one credentials route: GUI session, then the login Keychain.
function openAscClient({ distribution, env, platform, run, detectSession, readCredentials, fetchImpl, sleep }) {
  try { assertGuiSigningSession({ operation: "right-release upload --apply (login Keychain)", env, run, detect: detectSession }); } catch (error) {
    if (error instanceof IosHostError) refuse(error.code, error.message);
    throw error;
  }
  const { keyId, issuer, privateKey } = readCredentials({ credentials: distribution.credentials, env, platform });
  return createAscClient({ tokenProvider: createTokenProvider({ privateKey, keyId, issuer }), fetchImpl, ...(sleep ? { sleep } : {}) });
}

export const IOS_EXISTING_MODES = Object.freeze({ distribute: distributeToTestFlight, "internal-only": verifyTestFlightInternalOnly, "make-internal-only": makeTestFlightInternalOnly });
const VERSION_NUMBER = /^\d+(?:\.\d+){0,3}$/;

// A build App Store Connect already holds, named by version and build number. No IPA and no sealed release.
export async function runIosExistingBuild({
  marketingVersion, buildNumber, mode = "distribute", configName, cwd = process.cwd(), apply = false, env = process.env, platform = process.platform, log = console.log,
  fetchImpl = globalThis.fetch, loadDistribution = loadIosDistribution, readCredentials = readAscCredentials, run = spawnSync, detectSession,
  acquireLock = acquireFileLock, sleep, monotonic, now = () => new Date(),
}) {
  refuseIosAscEnv(env);
  if (!Object.hasOwn(IOS_EXISTING_MODES, mode)) refuse("IOS_UPLOAD_CONFIG_INVALID", `unknown mode ${mode}`);
  if (!VERSION_NUMBER.test(marketingVersion ?? "") || !VERSION_NUMBER.test(buildNumber ?? "")) refuse("IOS_UPLOAD_BUILD_REQUIRED", "--marketing-version <x.y.z> and --build-number <n> are both required");
  const { repoRoot, distribution } = await loadDistribution({ cwd, configName, env });
  refuseIosAscEnv(env, distribution.refusedEnv);
  const plan = { mode, appId: distribution.appId ?? APP_ID_PENDING, bundleId: distribution.bundleId, marketingVersion, buildNumber, ...(mode === "distribute" ? { groups: distribution.groups, submitExternalBetaReview: distribution.submitExternalBetaReview } : {}) };
  if (!apply) {
    log(`right-release upload: dry-run (default; pass --apply) ${mode} ${marketingVersion} (${buildNumber}) of ${distribution.bundleId}`);
    log(JSON.stringify(plan, null, 2));
    return { applied: false, plan };
  }
  try { assertIosHost({ operation: "right-release upload --apply", platform }); } catch (error) {
    if (error instanceof IosHostError) refuse(error.code, error.message);
    throw error;
  }
  const lock = acquireLock(path.join(repoRoot, ".right-release", "locks", `ios-testflight-${marketingVersion}-${buildNumber}.lock.json`), `right-release upload --platform ios ${marketingVersion} (${buildNumber})`);
  try {
    const client = openAscClient({ distribution, env, platform, run, detectSession, readCredentials, fetchImpl, sleep });
    if (!distribution.appId) plan.appId = await resolveAscAppId({ client, bundleId: distribution.bundleId });
    const testflight = await IOS_EXISTING_MODES[mode]({
      client, appId: plan.appId, marketingVersion, buildNumber,
      ...(mode === "distribute" ? { groups: distribution.groups, submitExternalBetaReview: distribution.submitExternalBetaReview } : {}),
      pollIntervalMs: distribution.pollIntervalSeconds * 1000, timeoutMs: distribution.waitTimeoutSeconds * 1000,
      ...(sleep ? { sleep } : {}), ...(monotonic ? { monotonic } : {}),
      log: (line) => log(`right-release upload: ${line}`),
    });
    const evidence = { schema: 1, releaseId: null, platform: "ios", provider: IOS_PROVIDER, api: ASC_API, mode, completedAt: now().toISOString(), testflight };
    writeJsonAtomic(path.join(repoRoot, ".right-release", "receipts", IOS_EVIDENCE_NAME), evidence);
    log(JSON.stringify(testflight, null, 2));
    return { applied: true, plan, evidence };
  } finally { lock.release(); }
}

export async function runIosUpload({
  releaseId, configName, cwd = process.cwd(), apply = false, env = process.env, platform = process.platform, log = console.log,
  fetchImpl = globalThis.fetch, authorize = authorizeIosUpload, readCredentials = readAscCredentials, run = spawnSync, detectSession,
  acquireLock = acquireFileLock, journalDir, sleep, monotonic, now = () => new Date(),
}) {
  refuseIosAscEnv(env);
  const auth = await authorize({ releaseId, configName, cwd, env });
  refuseIosAscEnv(env, auth.distribution.refusedEnv);
  const ipaEvidence = { name: auth.entry.name, sha256: auth.entry.sha256, sizeBytes: auth.entry.sizeBytes };
  const plan = iosUploadPlan({ distribution: auth.distribution, ipa: ipaEvidence, receipt: auth.receipt });
  const stateRoot = path.join(auth.repoRoot, ".right-release", "state", releaseId, "ios");
  const uploadedMarker = path.join(stateRoot, IOS_UPLOADED_MARKER);
  const distributedMarker = path.join(stateRoot, IOS_DISTRIBUTED_MARKER);
  if (!apply) {
    log(`right-release upload: dry-run (default; pass --apply to upload) ${releaseId} -> TestFlight of app ${plan.appId} (${plan.bundleId})`);
    log(JSON.stringify(plan, null, 2));
    return { applied: false, plan };
  }
  try { assertIosHost({ operation: "right-release upload --apply", platform }); } catch (error) {
    if (error instanceof IosHostError) refuse(error.code, error.message);
    throw error;
  }
  const lock = acquireLock(path.join(auth.repoRoot, ".right-release", "locks", `ios-upload-${releaseId}.lock.json`), `right-release upload --platform ios ${releaseId}`);
  try {
    let ascClient;
    const client = () => (ascClient ??= openAscClient({ distribution: auth.distribution, env, platform, run, detectSession, readCredentials, fetchImpl, sleep }));
    if (!auth.distribution.appId) {
      plan.appId = await resolveAscAppId({ client: client(), bundleId: plan.bundleId });
      log(`right-release upload: App Store Connect app ${plan.appId} resolved from bundle id ${plan.bundleId}`);
    }
    const identity = { appId: plan.appId, bundleId: plan.bundleId, marketingVersion: plan.marketingVersion, buildNumber: plan.buildNumber, ipaSha256: ipaEvidence.sha256 };
    if (existsSync(distributedMarker)) {
      readMarker(distributedMarker, identity, "distribution");
      log(`right-release upload: already distributed ${releaseId} to TestFlight`);
      return { applied: false, alreadyDistributed: true, plan };
    }

    const waits = { ...(sleep ? { sleep } : {}), ...(monotonic ? { monotonic } : {}) };
    if (!existsSync(uploadedMarker)) {
      const source = fileSource(auth.ipa.file, auth.entry);
      log(`right-release upload: uploading ${ipaEvidence.name} through the App Store Connect API (in process, no key file)`);
      const uploaded = await uploadIpaToAppStoreConnect({
        client: client(), appId: plan.appId, marketingVersion: plan.marketingVersion, buildNumber: plan.buildNumber, source, fileName: ipaEvidence.name, fetchImpl,
        exportWindow: auth.receipt?.exportStartedAt && auth.receipt?.builtAt ? { notBefore: new Date(Date.parse(auth.receipt.exportStartedAt) - 30_000).toISOString(), notAfter: auth.receipt.builtAt } : undefined,
        journal: buildUploadJournal(journalDir ?? (env.RIGHT_RELEASE_VAULT_STATE_ROOT ? path.join(path.resolve(env.RIGHT_RELEASE_VAULT_STATE_ROOT), "ios-build-uploads") : path.join(auth.repoRoot, ".right-release", "state", "ios-build-uploads")), plan.appId),
        pollIntervalMs: auth.distribution.pollIntervalSeconds * 1000, timeoutMs: auth.distribution.waitTimeoutSeconds * 1000, ...waits,
        log: (line) => log(`right-release upload: ${line}`),
      });
      writeJsonAtomic(uploadedMarker, { schema: 1, releaseId, platform: "ios", provider: IOS_PROVIDER, ...identity, buildUploadId: uploaded.buildUploadId, uploadedAt: now().toISOString() });
      log(`right-release upload: uploaded ${releaseId} ${plan.marketingVersion} (${plan.buildNumber})`);
    } else {
      readMarker(uploadedMarker, identity, "upload");
      log(`right-release upload: ${releaseId} was already uploaded; continuing with TestFlight`);
    }

    const distributed = await distributeToTestFlight({
      client: client(), appId: plan.appId, marketingVersion: plan.marketingVersion, buildNumber: plan.buildNumber, groups: auth.distribution.groups,
      submitExternalBetaReview: auth.distribution.submitExternalBetaReview,
      pollIntervalMs: auth.distribution.pollIntervalSeconds * 1000, timeoutMs: auth.distribution.waitTimeoutSeconds * 1000,
      ...waits,
      log: (line) => log(`right-release upload: ${line}`),
    });
    const evidence = { schema: 1, releaseId, platform: "ios", provider: IOS_PROVIDER, api: ASC_API, ipa: ipaEvidence, completedAt: now().toISOString(), testflight: distributed };
    writeJsonAtomic(path.join(auth.repoRoot, ".right-release", "receipts", IOS_EVIDENCE_NAME), evidence);
    writeJsonAtomic(distributedMarker, { schema: 1, releaseId, platform: "ios", ...identity, buildId: distributed.buildId, completedAt: evidence.completedAt });
    log(`right-release upload: ${releaseId} is in TestFlight for ${distributed.groups.length} beta group(s)`);
    return { applied: true, plan, evidence };
  } finally { lock.release(); }
}

export async function main({ releaseId, configName, apply, dryRun, marketingVersion, buildNumber, internalOnly, makeInternalOnly }) {
  if (apply && dryRun) { console.error("right-release upload: --apply and --dry-run are mutually exclusive"); return 2; }
  const existing = marketingVersion !== undefined || buildNumber !== undefined || internalOnly || makeInternalOnly;
  if (existing && releaseId) { console.error("right-release upload: --release uploads a sealed IPA; it cannot be combined with --marketing-version, --build-number or an internal-only mode"); return 2; }
  if (internalOnly && makeInternalOnly) { console.error("right-release upload: --internal-only and --make-internal-only are mutually exclusive"); return 2; }
  try {
    if (existing) await runIosExistingBuild({ marketingVersion, buildNumber, mode: makeInternalOnly ? "make-internal-only" : internalOnly ? "internal-only" : "distribute", configName, apply: apply === true });
    else await runIosUpload({ releaseId, configName, apply: apply === true });
    return 0;
  } catch (error) {
    console.error(`right-release upload: ${error instanceof TestFlightError ? `[${error.code}] ` : ""}${error.message}`);
    return 1;
  }
}
