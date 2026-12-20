import { verifyLockfileDigestForSeal } from "./sealed-file-binding.mjs";
import { readFileSync } from "node:fs";
import { verifySealedRelease } from "./release-state.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { gateAdmissionRefusal, readGateStored } from "./gate-release-admission.mjs";
import { assertDesktopSeal, desktopPublicationCheckout, desktopPublisher } from "./desktop-publication.mjs";
import { digestBytes, verifyPublicationRelease } from "./publication-artifacts.mjs";

export function assertUploadTier(tier) {
  if (tier !== "patch" && tier !== "update") throw new Error("tier is required (patch|update)");
  return tier;
}

export function resolveGitHubDistribution(releaseConfig, requestedRepo = "") {
  if (releaseConfig?.distribution?.provider !== "github-releases") {
    throw new Error("release config distribution.provider must be github-releases");
  }
  const configuredRepo = releaseConfig?.distribution?.repository ?? "";
  if (!configuredRepo) throw new Error("release config distribution.repository is required for github-releases");
  if (requestedRepo && requestedRepo !== configuredRepo) throw new Error(`--repo must match configured distribution.repository (${configuredRepo})`);
  return configuredRepo;
}

// Both publication commands must admit the sealed producer before executing
// the app's release config. Only a committed, hash-bound config chooses a provider.
export async function desktopPublicationSource({
  tier, releaseId, platform, cwd = process.cwd(), configName = defaultReleaseConfigFile(cwd), readStored = readGateStored,
}) {
  assertUploadTier(tier);
  const checkout = desktopPublicationCheckout({ cwd, configName, releaseId, platform, tier });
  const { configPath, repoRoot, commit: candidateCommit, sealedDir } = checkout;
  const sealed = verifySealedRelease(sealedDir);
  if (sealed.manifest.commit !== candidateCommit) throw new Error("sealed release was built from a different commit than the current checkout");
  if (sealed.manifest.releaseId !== releaseId || sealed.manifest.platform !== platform || sealed.manifest.gateAdmission?.binding !== "producer") {
    throw new Error("the selected desktop seal requires a matching platform, release and producer");
  }
  const admissionRefusal = gateAdmissionRefusal({ gateAdmission: sealed.manifest.gateAdmission, commit: candidateCommit, repoRoot, readStored: ({ commit, to, requireOutputs }) => readStored({ commit, repo: repoRoot, ...(to ? { to } : {}), ...(requireOutputs !== undefined ? { requireOutputs } : {}) }), files: sealed.manifest.files, manifest: sealed.manifest });
  if (admissionRefusal) throw new Error(`gate admission refused: ${admissionRefusal}`);
  const proof = { repoRoot, commit: candidateCommit, lockfiles: sealed.manifest.producer?.lockfiles };

  if (digestBytes(readFileSync(configPath)) !== sealed.manifest.signing?.configSha256) throw new Error("release config differs from the sealed signing policy");
  const config = await importReleaseConfig(configPath, { query: "upload=" + candidateCommit });
  verifyLockfileDigestForSeal(proof);
  const after = desktopPublicationCheckout({ cwd, configName, releaseId, platform, tier });
  if (after.commit !== candidateCommit || after.repoRoot !== repoRoot || after.configPath !== configPath) throw new Error("release source changed during publication admission");
  if (!config.app || !config.version || releaseId !== `${config.app}-${config.version}-${candidateCommit.slice(0, 8)}`) throw new Error("--release must identify the configured app, version and current commit");
  assertDesktopSeal({ ...checkout, config, manifest: sealed.manifest });
  return { ...checkout, config, publisher: desktopPublisher(config, sealed.manifest), manifestSha256: digestBytes(JSON.stringify(sealed.manifest)) };
}

export async function authorizeGitHubUpload({ source, repo = "", ...options }) {
  source ??= await desktopPublicationSource(options);
  const { repoRoot, root, configPath, config: releaseConfig, platformDir, platform } = source;
  const configuredRepo = resolveGitHubDistribution(releaseConfig, repo);
  const sealed = verifyPublicationRelease({ ...source, appRoot: root, app: releaseConfig.app, version: releaseConfig.version, target: releaseConfig.targets?.[platform] });
  if (digestBytes(JSON.stringify(sealed.manifest)) !== source.manifestSha256) throw new Error("sealed manifest changed during publication admission");
  return { repoRoot, platformDir, sealed, configPath, releaseConfig, repo: configuredRepo };
}
