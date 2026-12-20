#!/usr/bin/env node
import { readFile } from "node:fs/promises";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { recordPublishedVersion } from "./artifact-storage.mjs";
import { retainAfterPublish } from "./publish-retention.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";
import { verifyPublicationRelease, PublicationError, assertArtifactUnchanged, digestBytes } from "./publication-artifacts.mjs";
import { verifyPlatformTrust } from "./github-release.mjs";
import { gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { admitInstalledQa, sealedL18Problem } from "./release-qa-audit.mjs";
import { assertAssetName, assertGitHubRepository, assertUpdaterKeyId, assertUpdaterPlatform, assertUpdaterSignature, buildLatestJson, githubAssetUrl, githubTag, publishGitHubUpdaterRelease, resolveUpdaterTrust } from "./github-updater-release.mjs";
import { QA_RECEIPT_RETIRED } from "./step1c.mjs";

import { desktopPublicationSource } from "./github-upload-gate.mjs";
import { desktopRoutes, planR2Publication } from "./desktop-routes.mjs";
import { openPublicationStore } from "./r2-publication-store.mjs";
import { publishR2 } from "./r2-publication.mjs";

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
const PIPELINE_VERSION = JSON.parse(await readFile(path.join(TOOL_ROOT, "package.json"), "utf8")).version;

async function main(args) {
  let tier = "";
  let configName = defaultReleaseConfigFile();
  let platform = "";
  let dryRun = false;
  let releaseId = "";

  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === "--config") configName = args[++i];
    else if (arg === "--platform") platform = args[++i];
    else if (arg === "--tier") tier = args[++i];
    else if (arg.startsWith("--tier=")) tier = arg.slice("--tier=".length);
    else if (arg === "--release") releaseId = args[++i];
    else if (arg === "--qa-receipt" || arg.startsWith("--qa-receipt=")) fail(QA_RECEIPT_RETIRED);
    else if (arg === "--dry-run") dryRun = true;
    else fail(`unknown argument: ${arg}`);
  }

  const source = await desktopPublicationSource({ configName, releaseId, platform, tier });
  await publishUpdate(source, { tier, dryRun });
}

export async function publishUpdate(source, { tier, dryRun = false }) {
  const { config, configPath, root, repoRoot, commit, platform, platformDir, releaseId, sealedDir } = source;
  const target = config.targets?.[platform];
  const githubLane = config.distribution.provider === "github-releases";
  const githubRepo = githubLane ? assertGitHubRepository(config.distribution.repository) : null;
  const sealed = verifyPublicationRelease({ sealedDir, repoRoot, appRoot: root, commit, app: config.app, version: config.version, platform, configPath, releaseId, target });
  if (digestBytes(JSON.stringify(sealed.manifest)) !== source.manifestSha256) throw new Error("sealed manifest changed during publication admission");
  const { artifacts, routes } = desktopRoutes({ config, platform, tier, manifest: sealed.manifest });
  const installers = sealed.manifest.files.filter((item) => item.role.split("+").includes("installer"));
  if (!installers.length && !githubLane) throw new PublicationError("PUBLICATION_SIGNATURE_MISSING", "sealed installer required for platform trust verification");
  for (const installer of installers) verifyPlatformTrust({ sealed, installer: path.join(sealed.sealedDir, installer.name) });
  for (const artifact of sealed.artifacts.values()) assertArtifactUnchanged(artifact);

  const admissionRefusal = gateAdmissionRefusal({
    gateAdmission: sealed.manifest.gateAdmission,
    commit,
    readStored: ({ commit: c, to, requireOutputs }) => readGateStored({ commit: c, repo: repoRoot, ...(to ? { to } : {}), ...(requireOutputs !== undefined ? { requireOutputs } : {}) }),
    files: sealed.manifest.files,
    manifest: sealed.manifest,
  });
  if (admissionRefusal) fail(`gate admission refused: ${admissionRefusal}`);
  const sealedDigests = [digestBytes(readFileSync(sealed.manifestPath)), ...(sealed.manifest.files ?? []).map((item) => item.sha256)];
  const admitted = admitInstalledQa({ repoRoot, manifest: sealed.manifest, platform, configName: configPath, releaseConfigSha256: digestBytes(readFileSync(configPath)) }, { provider: githubLane ? "github-releases" : "r2", recordResult: !dryRun });
  const receiptProblem = sealedL18Problem({ verifiedReceipt: admitted.verifiedReceipt, platform, sealedPackageSha256: sealedDigests });
  if (receiptProblem) fail(`${receiptProblem}; publish of ${releaseId} refused`);

  const artifactFile = (declared) => {
    const artifact = sealed.artifacts.get(path.basename(declared));
    if (!artifact) throw new PublicationError("PUBLICATION_ARTIFACT_MISSING", `artifact is not sealed: ${declared}`);
    return artifact.file;
  };
  const verifiedArtifact = (file) => sealed.artifacts.get(path.basename(file));
  const appInstallerKind = target?.updater?.kind === "appinstaller";
  const signatureFor = (artifact) => appInstallerKind
    ? `msix-authenticode-sha256:${assertArtifactUnchanged(verifiedArtifact(artifact.file)) && verifiedArtifact(artifact.file).sha256}`
    : signatureText(artifactFile(artifact.signature));
  const signatureText = (file) => {
    const signature = assertArtifactUnchanged(verifiedArtifact(file)).toString("utf8").trim();
    if (!signature) throw new PublicationError("PUBLICATION_SIGNATURE_MISSING", `sealed updater signature is empty: ${file}`);
    return signature;
  };

  const updaterPublicKey = config.distribution?.updaterPublicKey ?? config.distribution?.updaterPubkey ?? target?.updater?.pubkey ?? target?.updater?.publicKey;
  const trust = artifacts.length && !appInstallerKind
    ? resolveUpdaterTrust({ app: config.app, configuredPublicKey: updaterPublicKey, configuredKeyId: config.distribution.updaterKeyId })
    : null;
  for (const artifact of artifacts) {
    const signature = signatureFor(artifact);
    if (trust) {
      const label = `signature of ${path.basename(artifact.file)}`;
      assertUpdaterKeyId(signature, trust.keyId, label, { app: config.app });
      assertUpdaterSignature(assertArtifactUnchanged(verifiedArtifact(artifact.file)), signature, trust.publicKey, label);
    }
  }

  if (githubLane) {
    const version = config.version || target.updater.version;
    if (!version) fail(`${config.app} config must expose version or targets.${platform}.updater.version`);
    const tag = githubTag(version);
    const notes = process.env.RIGHT_RELEASE_NOTES || `${config.app} ${version}`;
    const platforms = {};
    const assets = new Map();
    for (const artifact of artifacts) {
      assertUpdaterPlatform(artifact.platform);
      const file = artifactFile(artifact.file);
      const name = assertAssetName(path.basename(file));
      const signature = signatureFor(artifact);
      if (!appInstallerKind) assertUpdaterKeyId(signature, trust.keyId, `signature of ${name}`, { app: config.app });
      platforms[artifact.platform] = { signature, url: githubAssetUrl(githubRepo, tag, name) };
      assets.set(file, { file, evidence: verifiedArtifact(file) });
      if (!appInstallerKind) {
        const sigFile = artifactFile(artifact.signature);
        assets.set(sigFile, { file: sigFile, evidence: verifiedArtifact(artifact.signature) });
      }
    }
    for (const asset of assets.values()) if (asset.evidence) assertArtifactUnchanged(asset.evidence);
    const latest = buildLatestJson({ version, notes, pubDate: new Date().toISOString(), platforms });
    for (const asset of assets.values()) console.log(`${dryRun ? "[dry-run] " : ""}UPLOAD ${githubRepo}@${tag}/${path.basename(asset.file)}`);
    console.log(`${dryRun ? "[dry-run] " : ""}UPLOAD ${githubRepo}@${tag}/latest.json`);
    console.log(JSON.stringify(latest));
    const stateDir = path.join(repoRoot, ".right-release", "state", releaseId, platformDir, "github-updater");
    const result = publishGitHubUpdaterRelease({
      repo: githubRepo,
      tag,
      title: `${config.app} ${version}`,
      notes,
      assets: [...assets.values()].map((asset) => ({ file: asset.file, evidence: asset.evidence })),
      latest,
      stateDir,
      dryRun,
    });
    console.log(`publish-update: github-releases ${result.status} ${tag}${result.latestJsonUrl ? ` ${result.latestJsonUrl}` : ""}`);
  } else {
    const plan = planR2Publication({ config, platform, tier, sealed, routes, signatureFor, pipelineVersion: PIPELINE_VERSION });
    const store = await openPublicationStore(plan, { dryRun });
    const result = await publishR2(plan, {
      store, dryRun, releaseId, sealSha256: sealedDigests[0],
      stateDir: path.join(repoRoot, ".right-release", "state", releaseId, platformDir),
      lockDir: path.join(repoRoot, ".right-release", "publication"),
    });
    console.log(JSON.stringify(result));
  }
  if (!dryRun) {
    recordPublishedVersion({ app: config.app, version: config.version, platform, configPath, releaseId });
    try { retainAfterPublish({ root: repoRoot, keep: { releaseId }, log: (line) => console.log(line) }); }
    catch (error) { throw new Error(`published, but ${error.message}`); }
  }
}

function fail(message) { throw new Error(message); }

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try { await main(process.argv.slice(2)); }
  catch (error) { console.error("publish-update: " + error.message); process.exitCode = 1; }
}
