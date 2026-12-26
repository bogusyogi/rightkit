#!/usr/bin/env node
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { prepareGitHubRelease, publishGitHubRelease } from "./github-release.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";
import { authorizeGitHubUpload, desktopPublicationSource } from "./github-upload-gate.mjs";
import { recordPublishedVersion } from "./artifact-storage.mjs";
import { reportInstalledQa } from "./release-qa-audit.mjs";
import { retainAfterPublish } from "./publish-retention.mjs";
import { QA_RECEIPT_RETIRED } from "./step1c.mjs";
import { needsMacDesktopSession, relayUpload } from "./mac-upload-session.mjs";

const args = process.argv.slice(2);
let platform = process.platform === "win32" ? "win" : process.platform === "darwin" ? "mac" : process.platform;
let releaseId = "";
let tier = "";
let repo = "";
let configName = defaultReleaseConfigFile();
let dryRun = false;
let apply = false;
const iosBuild = {};

for (let index = 0; index < args.length; index += 1) {
  const arg = args[index];
  if (arg === "--platform") platform = args[++index];
  else if (arg === "--release") releaseId = args[++index];
  else if (arg === "--tier") tier = args[++index];
  else if (arg.startsWith("--tier=")) tier = arg.slice("--tier=".length);
  else if (arg === "--repo") repo = args[++index];
  else if (arg === "--config") configName = args[++index];
  else if (arg === "--dry-run") dryRun = true;
  else if (arg === "--qa-receipt" || arg.startsWith("--qa-receipt=")) fail(QA_RECEIPT_RETIRED);
  else if (arg === "--apply") apply = true;
  else if (arg === "--marketing-version") iosBuild.marketingVersion = args[++index] ?? "";
  else if (arg === "--build-number") iosBuild.buildNumber = args[++index] ?? "";
  else if (arg === "--internal-only") iosBuild.internalOnly = true;
  else if (arg === "--make-internal-only") iosBuild.makeInternalOnly = true;
  else if (arg === "-h" || arg === "--help") usage(0);
  else fail(`unknown argument: ${arg}`);
}

if (platform !== "ios" && Object.keys(iosBuild).length) fail("--marketing-version, --build-number and the internal-only modes are iOS only");
if (platform === "android") {
  const { main } = await import("./android-play-upload.mjs");
  process.exit(await main({ releaseId, configName, apply, dryRun }));
}
if (platform === "ios") {
  const { main } = await import("./ios-upload.mjs");
  process.exit(await main({ releaseId, configName, apply, dryRun, ...iosBuild }));
}
if (apply) fail("--apply is Android and iOS only; win and mac preview with --dry-run");
if (needsMacDesktopSession()) process.exit(relayUpload({ script: process.argv[1], args }));

let authority;
try {
  const source = await desktopPublicationSource({ configName, releaseId, platform, tier });
  if (source.publisher === "publish-update") {
    if (repo) fail("--repo is only valid for github-releases");
    const { publishUpdate } = await import("./publish-update.mjs");
    await publishUpdate(source, { tier, dryRun });
    process.exit(process.exitCode ?? 0);
  }
  authority = await authorizeGitHubUpload({ source, tier, releaseId, platform, configName, repo });
} catch (error) {
  fail(error.message);
}
const { repoRoot, platformDir, sealed, configPath } = authority;
repo = authority.repo;

{
  const sealedDigests = [createHash("sha256").update(readFileSync(sealed.manifestPath)).digest("hex"), ...(sealed.manifest.files ?? []).map((item) => item.sha256)];
  reportInstalledQa({ repoRoot, manifest: sealed.manifest, platform, configName: path.relative(process.cwd(), configPath) || configName, releaseConfigSha256: createHash("sha256").update(readFileSync(configPath)).digest("hex"), sealedPackageSha256: sealedDigests }, { provider: "github-releases", recordResult: !dryRun });
}
const stateRoot = path.join(repoRoot, ".right-release", "state", releaseId, platformDir);
const verifiedMarker = path.join(stateRoot, `verified-${tier}-github-releases.json`);
const plan = prepareGitHubRelease({ repoRoot, releaseId, platform, repo, dryRun, verifiedSeal: sealed });
const result = publishGitHubRelease(plan, { repo, dryRun });
if (!dryRun) writeJson(verifiedMarker, {
  schema: 1,
  releaseId,
  platform,
  tier,
  provider: "github-releases",
  repository: repo,
  tag: result.tag,
  verifiedAt: new Date().toISOString(),
});
if (!dryRun) recordPublishedVersion({ app: sealed.manifest.app, version: sealed.manifest.version, platform });
console.log(`right-release upload: ${dryRun ? "dry-run " : ""}${result.status} ${releaseId} tier=${tier} repo=${repo}`);
if (!dryRun) {
  try { retainAfterPublish({ root: repoRoot, keep: { releaseId }, log: (line) => console.log(line) }); }
  catch (error) { console.error(`right-release upload: published, but ${error.message}`); process.exitCode = 1; }
}

function writeJson(file, value) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

function usage(code) {
  console.log("usage: right-release upload --release <sealed-id> --platform win|mac --tier patch|update [--config right-release.config.json] [--repo owner/repo] [--dry-run]\n       right-release upload --platform android --release <sealed-id> [--config right-release.config.json] [--apply]   (Play internal track; dry run unless --apply)\n       right-release upload --platform ios --release <sealed-id> [--config right-release.config.json] [--apply]   (TestFlight; dry run unless --apply)\n       right-release upload --platform ios --marketing-version <x.y.z> --build-number <n> [--internal-only|--make-internal-only] [--apply]   (a build already in App Store Connect)");
  process.exit(code);
}

function fail(message) {
  console.error(`right-release upload: ${message}`);
  process.exit(1);
}
